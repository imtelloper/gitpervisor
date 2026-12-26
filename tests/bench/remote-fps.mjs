// 원격 초당 장 수 벤치 — **실제 파이프라인**(캡쳐 자식 → 도우미 → net → 뷰어 창의 Worker 디코드 → 그리기)의 장 수 · 지연 · CPU 를
// 이 PC 하나에서 잰다. 사용자의 화면은 잡지 않는다: e2e 74 와 같은 가짜 도우미(`GPV_REMOTE_E2E=1`)가 시험 무늬 대신 장면 파일을 띄운다
// (remote/agent/src/capture_corpus.rs). 입력은 넣지 않는다(보기 전용 세션).
//
// e2e 스위트가 아니다 — 판정(초록/빨강) 없이 표 한 줄을 찍고 JSON 한 줄을 결과 파일에 덧붙인다. 한 칸 약 1분 20초(단계 둘).
//
//   준비(Rust · 프런트를 고쳤으면 다시):
//     node tests/bench/remote-fps.mjs --build           # 뷰어 = prod 모드 앱(프로덕션 번들 + CSP · .dev identifier, target/e2e-prod — shard.mjs prod 와
//                                                       # 같은 빌드)과 net · 도우미(릴리스 프로필 + dev-tools, target/fps-bench)를 굽는다
//   한 칸:
//     node tests/bench/remote-fps.mjs --scene video_full --host p4 --link kbps:2000,rtt:40 --profile textFirst,videoSmooth,h264
//   틀 검증(알려진 속도의 장면 — 아래 "틀 검증"):
//     node tests/bench/remote-fps.mjs --check
//   이 PC 로 일하는 중이면(칸마다 뷰어 앱 창 둘이 뜨고 포커스를 가져간다) 화면 밖 데스크톱에서 — 잰 값은 같다(그 파일의 머리 주석):
//     powershell -NoProfile -ExecutionPolicy Bypass -File scripts/run-on-hidden-desktop.ps1 -CommandLine "node tests/bench/remote-fps.mjs …"
//
// 인자:
//   --scene <이름|경로>   장면 묶음(GPV_BENCH_CORPUS 폴더)의 <이름>.bgr, 또는 BGR24 파일 경로. 없으면 시험 무늬.
//   --size 1920x1080      파일 한 장의 크기.     --tile 1|2   2 = 2×2 로 붙여 4K.     --scene-fps 30   장면의 장 속도.
//   --host all|p4|e4|p8|p8e8|<16진 마스크>   호스트 프로세스(net · 도우미 · 캡쳐 자식)를 묶을 논리 프로세서.
//   --logical <n>         호스트가 "자기 논리 프로세서 수"로 볼 값. 기본 = 마스크의 코어 수.
//   --physical <n>        호스트가 "자기 물리 코어 수"로 볼 값. 기본 = min(마스크의 코어 수, --logical). 둘로 gsc 부호화 스레드 몫을 정한다
//                         (remote/agent/src/screen_codec_capture.rs screen_codec_threads — SMT 가 없으면 물리 − 1). 8코어 16스레드 PC = --host p8 --logical 16.
//   --link fast|kbps:<n>,rtt:<ms>   회선 흉내(호스트 net 안 — dev_link_emulation.rs).
//   --viewer p4|e4|p8|<16진 마스크>   뷰어 프로세스(앱 · WebView2 · 뷰어 net)를 묶을 논리 프로세서. 기본 = 호스트가 안 쓰는 코어 여덟.
//   --host-load <코어>    호스트 코어에 묶인 바쁜 스레드(호스트가 동영상을 트는 부하 흉내). 1.5 = 스레드 둘이 75%씩.
//   --profile textFirst|videoSharp|videoSmooth|slowLink|h264   잴 [화면] 단계(쉼표로 여럿, 차례로). 단계는 툴바의 [화면] 고르기로 고른다.
//                         h264 = 화면 코덱 실패의 안전망(remote_viewer_screen_profile 에 h264Fallback) — Windows 에 든 소프트웨어 H.264 MFT. 장면이면
//                         Windows 소프트웨어 후보와 같은 크기 · fps · 상한 · 단, 시험 무늬면 단 없이 — 하드웨어 MFT 는 못 잰다(가짜 원본은 GPU 텍스처가
//                         아니다). H.264 길은 H.264 를 걷어낼 때(M7)까지 남는다.
//   --mode gsc|h264|both  옛 이름: gsc = textFirst, h264 = h264, both = textFirst,h264(기본). --profile 을 주면 무시한다.
//   --codec-profile screen|video|large-block  주 화면 gsc 실행의 프로필 강제 — 가짜 도우미의 측정용 스위치(GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE,
//                         remote/agent/src/capture_corpus.rs). 안 주면 [화면] 단계가 정한 그대로(capture_args.rs screen_codec_profile_for_step), screen = 모든
//                         단계를 gsc1, video · large-block = 글자 우선이 아닌 단계(videoSharp · videoSmooth · slowLink)를 gsc2 · gsc3 으로 — 얼리지 않은 단계를
//                         다시 재려고. 표 · 결과 줄의 codec 이 실제로 그린 실행의 이름이다.
//   --slow-link 1280x720:4:1   느린 회선 단계의 크기 : 기둥 하한 : 요청 창 보정을 바꿔 잰다(가짜 도우미의 측정용 스위치 — capture_corpus.rs).
//   --coarsest 48         화질 눈금 제어의 가장 거친 값을 바꿔 잰다(〃).
//   --shot <파일.png>     잰 뒤의 뷰어 창을 그림으로 남긴다(눈으로 볼 때).
//   --seconds 20 --warmup 5
//
// 요청 창 열: win = 호스트 캡쳐 자식이 장을 낼 때 본 창(up_to − drawn, 장 기록의 win — 자식이 더한 [화면] 단계의 보정 포함)의 값별 장 수와 중앙값,
// viewer = 뷰어가 왕복으로 정해 청한 창(canvas 의 data-screen-window — 보정 없음, 부드럽게면 win 보다 1 작다),
// floor = 뷰어가 창을 정한 왕복 바닥(canvas 의 data-rtt-floor — 1초 묶음을 5초마다 본 값). link = 낸 장의 kbps ÷ 회선 상한(--link kbps 일 때만).
//
// 열: lat = 장면 원본이 그 그림으로 바뀐 때(장 기록의 chg — 눈금 시작) → 뷰어 canvas 에 그린 때 + 회선 편도. 바뀐 때를 모르는 시험 무늬는
// 긁기 시작부터 잰다(표에 "긁기 기준 N"). 결과 줄의 chgWaitP50 = 원본이 바뀐 뒤 캡쳐가 긁기 시작할 때까지(lat 에 든다) — 장면과 캡쳐 상한이 같은
// 속도면 두 시계의 어긋남이 실행 내내 고정이라 회차마다 0 ~ 한 장 간격 사이의 한 값에 붙는다(코덱과 무관). grab = 긁기 비용 — 원본이 바뀌기를 기다린 시간은 뺀다(ts 가 정수 ms 라 ±1ms).
// 장면 원본은 BGR→BGRA 변환 · 파일 읽기(1080p 6MB · 4K 24MB/장) · (캡쳐 크기가 그림보다 작으면) 박스 축소를 캡쳐 스레드의 CPU 로 한다.
// 실제 Windows DXGI 는 축소를 GPU 비디오 프로세서로 한다 — 4K(--tile 2) · 하위 단 H.264 칸의 grab · 장 수 · 호스트 CPU 는 비관 쪽이다.
//
// p4 · e4 는 "4코어 노트북"의 괄호지만 둘 다 낙관 쪽이다 — 이 PC 의 코어는 E 코어까지 최근 세대다. 흔한 4코어 노트북은 이 PC 코어의
// ×1.6 ~ 2.0 느리다고 보고 읽는다(실제 노트북 한 대로 맞추기 전까지는 추정).
//
// 이 PC(Core Ultra 9 275HX, 2026-12-20 GetSystemCpuSetInformation): P 코어 = 논리 0 1 10 11 12 13 22 23, E 코어 = 2~9 14~21.
// 뷰어(앱 · WebView2 · 뷰어 net)는 호스트와 겹치지 않는 코어에 묶는다 — 같은 PC 라 서로의 CPU 를 빼앗지 않게.

import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { connect, connectLabel } from "../e2e/lib/cdp.mjs";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const TAURI = join(REPO, "src-tauri");
const APP_EXE = join(TAURI, "target", "e2e-prod", "debug", "gitpervisor.exe");
const BENCH_TARGET = join(TAURI, "target", "fps-bench");
const BIN_DIR = join(BENCH_TARGET, "release");
const RESULTS = join(TAURI, "target", "fps-bench", "results.jsonl");
const PORT = 29250; // 샤드(29230~29239) · dev 앱(29222) · 격리 앱(29231)과 겹치지 않게
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const J = JSON.stringify;

const P_CORES = [0, 1, 10, 11, 12, 13, 22, 23];
const E_CORES = [2, 3, 4, 5, 6, 7, 8, 9, 14, 15, 16, 17, 18, 19, 20, 21];
const maskOf = (cpus) => cpus.reduce((m, c) => m | (1n << BigInt(c)), 0n);
const cpusOf = (mask) => [...Array(64).keys()].filter((c) => (mask >> BigInt(c)) & 1n);
const HOST_PRESETS = {
  all: [...P_CORES, ...E_CORES],
  p4: P_CORES.slice(0, 4),
  e4: E_CORES.slice(0, 4),
  p8: P_CORES,
  p8e8: [...P_CORES, ...E_CORES.slice(0, 8)],
};

/** `--codec-profile` 의 값 → 그 강제로 뷰어가 그리는 코덱 이름. */
const FORCED_CODECS = { screen: "gsc1", video: "gsc2", "large-block": "gsc3" };

function parseArgs(argv) {
  const a = { scene: null, size: "1920x1080", tile: 1, sceneFps: 30, host: "p8", logical: null, physical: null, viewer: null, hostLoad: 0, link: "fast", mode: "both", profile: null, codecProfile: null, slowLink: null, coarsest: null, shot: null, seconds: 20, warmup: 5, build: false, check: false };
  for (let i = 0; i < argv.length; i++) {
    const k = argv[i];
    const v = () => argv[++i];
    if (k === "--scene") a.scene = v();
    else if (k === "--size") a.size = v();
    else if (k === "--tile") a.tile = Number(v());
    else if (k === "--scene-fps") a.sceneFps = Number(v());
    else if (k === "--host") a.host = v();
    else if (k === "--logical") a.logical = Number(v());
    else if (k === "--physical") a.physical = Number(v());
    else if (k === "--viewer") a.viewer = v();
    else if (k === "--host-load") a.hostLoad = Number(v());
    else if (k === "--link") a.link = v();
    else if (k === "--mode") a.mode = v();
    else if (k === "--profile") a.profile = v();
    else if (k === "--codec-profile") a.codecProfile = v();
    else if (k === "--slow-link") a.slowLink = v();
    else if (k === "--coarsest") a.coarsest = v();
    else if (k === "--shot") a.shot = v();
    else if (k === "--seconds") a.seconds = Number(v());
    else if (k === "--warmup") a.warmup = Number(v());
    else if (k === "--build") a.build = true;
    else if (k === "--check") a.check = true;
    else throw new Error(`모르는 인자 ${k}`);
  }
  if (a.codecProfile !== null && !(a.codecProfile in FORCED_CODECS)) throw new Error(`모르는 --codec-profile ${a.codecProfile}`);
  return a;
}

// [화면] 단계마다 캡쳐 자식의 장 수 상한(remote/agent/src/capture_args.rs `screen_profile_capture`) — 단계를 바꾼 뒤 새 실행을 기록의 머리(fps)로
// 가린다(글자 우선 · 부드럽게는 둘 다 60 이라 못 가린다). 표의 상한은 머리에서 읽고, 머리에 fps 가 없는 옛 도우미일 때만 이 값으로 물러난다.
const PROFILE_FPS = { textFirst: 60, videoSharp: 30, videoSmooth: 60, slowLink: 20 };
const MODE_PROFILES = { gsc: ["textFirst"], h264: ["h264"], both: ["textFirst", "h264"] };

function profilesOf(a) {
  const profiles = a.profile ? a.profile.split(",") : MODE_PROFILES[a.mode];
  if (!profiles) throw new Error(`모르는 --mode ${a.mode}`);
  for (const p of profiles) if (p !== "h264" && !(p in PROFILE_FPS)) throw new Error(`모르는 --profile ${p}`);
  // H.264 는 커맨드로 켜 고르기(React 상태)가 옛 값에 남는다 — 그 뒤에 그 값을 다시 고르면 change 가 나지 않아 아무것도 가지 않는다
  if (profiles.includes("h264") && profiles.at(-1) !== "h264") throw new Error(`--profile 의 h264 는 맨 끝에만 둔다: ${profiles.join(",")}`);
  return profiles;
}

// ── 준비 ──────────────────────────────────────────────────────────────────────

function buildBenchBinaries() {
  const path = `${join(homedir(), ".cargo", "bin")}${delimiter}${process.env.PATH}`;
  console.log("뷰어 앱 prod 모드 빌드(tests/e2e/shard.mjs prod 와 같은 명령) → src-tauri/target/e2e-prod …");
  const app = spawnSync(
    process.execPath,
    [join(REPO, "node_modules", "@tauri-apps", "cli", "tauri.js"), "build", "--debug", "--no-bundle", "--config", join(TAURI, "tauri.dev.conf.json"), "--features", "remote-dev-tools"],
    { cwd: REPO, env: { ...process.env, CARGO_TARGET_DIR: join(TAURI, "target", "e2e-prod"), PATH: path }, stdio: "inherit" },
  );
  if (app.status !== 0) process.exit(2);
  console.log("net · 도우미 릴리스 빌드(dev-tools) → src-tauri/target/fps-bench …");
  const bins = spawnSync("cargo", ["build", "--release", "-p", "gpv-remote-bins", "--features", "dev-tools"], {
    cwd: TAURI,
    env: { ...process.env, CARGO_TARGET_DIR: BENCH_TARGET, PATH: path },
    stdio: "inherit",
  });
  if (bins.status !== 0) process.exit(2);
}

function corpusFile(scene) {
  if (!scene) return null;
  if (existsSync(scene)) return resolve(scene);
  // 장면 묶음은 저장소에 싣지 않는다(장면마다 746MB) — 폴더를 환경 변수로 받는다
  const root = process.env.GPV_BENCH_CORPUS;
  if (!root) throw new Error(`장면 이름(${scene})을 쓰려면 GPV_BENCH_CORPUS=<…/corpus/seq> 를 준다`);
  const file = join(root, `${scene}.bgr`);
  if (!existsSync(file)) throw new Error(`장면 ${file} 이 없다 — GPV_BENCH_CORPUS 로 폴더를 주거나 경로를 넘겨라`);
  return file;
}

// ── Windows 프로세스 ──────────────────────────────────────────────────────────

/** PowerShell 한 번 — 결과는 JSON. */
function ps(script) {
  const r = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`powershell 실패: ${r.stderr}`);
  return r.stdout.trim() ? JSON.parse(r.stdout) : null;
}

/** 앱 PID 아래 모든 자손(앱 자신 포함): pid · ppid · 이름 · 명령줄 · CPU ms(커널+사용자) · 선호도. `others` = 그 밖의 프로세스마다 CPU ms
 *  (Idle 제외) — 같은 PC 의 다른 일이 측정 창에 쓴 코어를 적으려고. */
function processTree(appPid) {
  const rows = ps(`$all = Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,CommandLine,KernelModeTime,UserModeTime
    $keep = @{ ${appPid} = $true }; do { $n = $keep.Count; foreach ($p in $all) { if ($keep[[int]$p.ParentProcessId]) { $keep[[int]$p.ProcessId] = $true } } } while ($keep.Count -ne $n)
    $others = @{}; foreach ($p in $all) { if (-not $keep[[int]$p.ProcessId] -and $p.ProcessId -ne 0) { $others["$($p.ProcessId)"] = [double]($p.KernelModeTime + $p.UserModeTime) / 10000 } }
    $tree = @($all | Where-Object { $keep[[int]$_.ProcessId] } | ForEach-Object {
      $aff = try { [int64](Get-Process -Id $_.ProcessId -ErrorAction Stop).ProcessorAffinity } catch { $null }
      [pscustomobject]@{ pid = $_.ProcessId; ppid = $_.ParentProcessId; name = $_.Name; host = [bool]($_.CommandLine -match '--host|--child|--capture'); cpuMs = [double]($_.KernelModeTime + $_.UserModeTime) / 10000; affinity = $aff } })
    [pscustomobject]@{ tree = $tree; others = $others } | ConvertTo-Json -Compress -Depth 4`);
  return { tree: Array.isArray(rows.tree) ? rows.tree : rows.tree ? [rows.tree] : [], others: rows.others ?? {} };
}

/** 호스트 쪽 = net(--host) · 도우미(--child) · 캡쳐 자식(--capture). 나머지(앱 · WebView2 · 뷰어 net)는 뷰어 쪽. */
const isHostProcess = (p) => p.host && /gitpervisor-remote-(net|agent)/i.test(p.name);

function setAffinity(pid, mask) {
  ps(`(Get-Process -Id ${pid}).ProcessorAffinity = [IntPtr]${mask}; @{ ok = 1 } | ConvertTo-Json`);
}

/** `start /affinity` 로 띄워 앱과 그 자손(WebView2 · 뷰어 net · 호스트 net)이 태어날 때부터 그 마스크다 — 선호도는 자식에게 물려간다
 *  (2026-12-20 이 PC: cmd 에서 /affinity 3 으로 띄운 cmd → powershell 손자가 3 을 읽었다). 호스트 net 은 뒤에 따로 옮긴다. */
async function launchApp(env, viewerMask) {
  // `start "" …` 의 빈 제목은 node 의 인자 따옴표 처리를 거치면 깨진다 — 명령줄을 통째로 넘긴다.
  // /b: 앱(디버그 빌드 = 콘솔 프로그램)에 새 콘솔 창을 만들어 주지 않는다 — 그 창은 측정을 숨은 데스크톱에서 돌려도 사용자 화면에 떴다
  const line = `/d /c start "" /b /wait /affinity ${viewerMask.toString(16)} "${APP_EXE}"`;
  const cmd = spawn("cmd.exe", [line], { env: { ...process.env, ...env }, stdio: "ignore", windowsVerbatimArguments: true });
  for (let i = 0; i < 40; i++) {
    await sleep(250);
    const kids = ps(`@(Get-CimInstance Win32_Process -Filter "ParentProcessId=${cmd.pid}" | Select-Object ProcessId) | ConvertTo-Json -Compress`);
    const app = (Array.isArray(kids) ? kids : kids ? [kids] : [])[0];
    if (app) return { cmd, appPid: app.ProcessId };
  }
  throw new Error("앱이 뜨지 않았다");
}

/** 호스트가 동영상을 트는 부하 흉내 — 바쁜 스레드 ceil(cores)개가 10ms 마다 cores/ceil(cores) 만큼 돈다. 선호도는 띄운 뒤 호스트 마스크로
 *  옮긴다(프로세스 선호도는 이미 도는 스레드에도 걸린다). 재생의 실제 모양(디코드 몰림 · 메모리 대역)은 아니다 — 코어를 나눠 쓰는 몫만. */
function startHostLoad(cores, hostMask) {
  if (!(cores > 0)) return null;
  const threads = Math.ceil(cores);
  const duty = cores / threads;
  const body = `const duty = require("node:worker_threads").workerData; const nap = new Int32Array(new SharedArrayBuffer(4));
    for (;;) { const t = performance.now(); while (performance.now() - t < 10 * duty); if (duty < 1) Atomics.wait(nap, 0, 0, 10 * (1 - duty)); }`;
  const script = `const { Worker } = require("node:worker_threads"); for (let i = 0; i < ${threads}; i++) new Worker(${J(body)}, { eval: true, workerData: ${duty} });`;
  const load = spawn(process.execPath, ["-e", script], { stdio: "ignore" });
  setAffinity(load.pid, hostMask);
  return { load, threads, duty };
}

// ── 뷰어 창 계측(CDP 로 심는다 — 제품 코드는 건드리지 않는다) ─────────────────

// 장 수를 셋이 따로 센다: (1) Worker 가 낸 decoded(기둥마다 하나 — 기둥이 다 오면 한 장), (2) WebCodecs 의 출력, (3) 뷰어 canvas 에
// 실제로 그린 횟수(WebGL drawArrays · 2D drawImage 를 같은 동기 구간에서 한 번으로). 제품의 통계 줄(fps)과 대조한다.
const PROBE = `(() => {
  if (window.__gpvFps) return "already";
  const now = () => performance.now();
  const P = (window.__gpvFps = { decoded: [], h264In: [], h264Out: [], paints: [], timeOrigin: performance.timeOrigin, clock: [[performance.timeOrigin + now(), Date.now()]] });
  const W = window.Worker;
  window.Worker = function (url, options) {
    const worker = new W(url, options);
    worker.addEventListener("message", (e) => { const d = e.data; if (d && d.kind === "decoded") P.decoded.push([now(), d.runId, d.column, d.seq, d.tsMs, d.decodeMs]); });
    return worker;
  };
  window.Worker.prototype = W.prototype;
  const VD = window.VideoDecoder;
  if (VD) {
    window.VideoDecoder = function (init) {
      const decoder = new VD({ ...init, output: (frame) => { P.h264Out.push([now(), frame.timestamp / 1000]); init.output(frame); } });
      const decode = decoder.decode.bind(decoder);
      decoder.decode = (chunk) => { P.h264In.push([now(), chunk.timestamp / 1000, chunk.byteLength]); return decode(chunk); };
      return decoder;
    };
    window.VideoDecoder.prototype = VD.prototype;
    window.VideoDecoder.isConfigSupported = VD.isConfigSupported.bind(VD);
  }
  let open = false;
  const mark = (canvas) => {
    if (open || canvas?.dataset?.gpv !== "remote-viewer-canvas") return;
    open = true; P.paints.push(now()); queueMicrotask(() => { open = false; });
  };
  for (const C of [window.WebGL2RenderingContext, window.WebGLRenderingContext]) {
    if (!C) continue;
    const draw = C.prototype.drawArrays;
    C.prototype.drawArrays = function (...a) { mark(this.canvas); return draw.apply(this, a); };
  }
  const image = CanvasRenderingContext2D.prototype.drawImage;
  CanvasRenderingContext2D.prototype.drawImage = function (...a) { mark(this.canvas); return image.apply(this, a); };
  return "ok";
})()`;
const DRAIN = `(() => { const P = window.__gpvFps; P.clock.push([performance.timeOrigin + performance.now(), Date.now()]);
  return { timeOrigin: P.timeOrigin, clock: P.clock.slice(-2), decoded: P.decoded.splice(0), h264In: P.h264In.splice(0), h264Out: P.h264Out.splice(0), paints: P.paints.splice(0),
    canvas: (() => { const c = document.querySelector('[data-gpv="remote-viewer-canvas"]'); return c ? { codec: c.dataset.codec, w: c.width, h: c.height, cssW: c.clientWidth, dpr: devicePixelRatio,
      screenWindow: c.dataset.screenWindow ?? "", rttFloor: c.dataset.rttFloor ?? "" } : null; })() }; })()`;

// ── 계산 ──────────────────────────────────────────────────────────────────────

const pct = (xs, p) => {
  if (!xs.length) return null;
  const s = [...xs].sort((a, b) => a - b);
  return s[Math.min(s.length - 1, Math.floor((p / 100) * s.length))];
};
const r1 = (x) => (x == null ? "-" : Math.round(x * 10) / 10);

/** 캡쳐 자식마다의 기록(`capture-<pid>.jsonl`): 첫 줄 = 인자 · 시각 기준, 그 뒤 장마다 한 줄. */
function readFrameLogs(dir) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir).map((name) => {
    const lines = readFileSync(join(dir, name), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
    return { name, head: lines[0], frames: lines.slice(1) };
  });
}

/** 긁기 시작(실행 기준 ms) — gsc 루프는 긁기 전에, H.264 루프는 긁은 뒤에 ts 를 찍는다. */
const grabStartMs = (f, encoder) => f.ts - (encoder === "gsc" ? 0 : f.grab);
/** 긁기 비용 — 장면 원본은 다음 눈금까지 잠들고 돌아오므로 그 대기(긁기 시작 → 바뀐 때)를 뺀다. */
const grabCostMs = (f, encoder) => (f.chg == null ? f.grab : Math.max(0, f.grab - Math.max(0, f.chg - grabStartMs(f, encoder))));

/** 창(window) 안의 장을 호스트 기록과 뷰어 기록으로 맞춘다. ts 는 같은 정수 ms 다(FLV 타임스탬프). */
function summarize({ logs, viewer, fromAbs, toAbs, encoder, oneWayMs, linkKbps, fallbackFps }) {
  const seconds = (toAbs - fromAbs) / 1000;
  // 캡쳐 실행(자식) 하나 = 기록 하나. 사다리 · 동영상 모드가 실행을 갈아 끼우면 ts 가 0 근처로 돌아가므로 장마다 "그 시각에 돌던 실행"에서 찾는다
  const runs = logs.filter((l) => l.head.encoder === encoder).sort((a, b) => a.head.startUnixMs - b.head.startUnixMs)
    .map((l) => ({ head: l.head, byTs: new Map(l.frames.map((f) => [f.ts, f])), frames: l.frames }));
  if (!runs.length) return null;
  const runAt = (absMs) => runs.filter((r) => r.head.startUnixMs <= absMs).at(-1);
  const hostFrames = runs.flatMap((r) => r.frames.filter((f) => r.head.startUnixMs + f.ts >= fromAbs && r.head.startUnixMs + f.ts < toAbs));
  // 뷰어의 performance 시계를 벽시계(Date.now — 도우미의 SystemTime 과 같은 시계)로: 비울 때마다 잰 차이의 평균
  const abs = (t) => viewer.timeOrigin + t + viewer.clockOffset;
  const paints = viewer.paints.map(abs).filter((t) => t >= fromAbs && t < toAbs);
  // 장마다: 디코드가 끝난 때(기둥이 다 모인 때) · 디코드 ms · 그 뒤 첫 그리기
  const done = [];
  // 기둥 수는 실행마다 다르다([화면] 단계가 기둥을 늘린다) — 실행 번호별로 센다
  const columnsOfRun = new Map();
  if (encoder === "gsc") {
    for (const d of viewer.decoded) columnsOfRun.set(d[1], Math.max(columnsOfRun.get(d[1]) ?? 1, d[2] + 1));
    const frames = new Map();
    for (const [t, runId, , seq, tsMs, decodeMs] of viewer.decoded) {
      const key = `${runId}:${seq}`;
      const f = frames.get(key) ?? { n: 0, t: 0, runId, tsMs, decodeMs: 0 };
      f.n += 1; f.t = Math.max(f.t, t); f.decodeMs = Math.max(f.decodeMs, decodeMs);
      frames.set(key, f);
    }
    for (const f of frames.values()) if (f.n === columnsOfRun.get(f.runId)) done.push({ at: abs(f.t), runId: f.runId, tsMs: f.tsMs, decodeMs: f.decodeMs });
  } else {
    const submitted = new Map(viewer.h264In.map(([t, tsMs]) => [tsMs, t]));
    for (const [t, tsMs] of viewer.h264Out) done.push({ at: abs(t), tsMs, decodeMs: submitted.has(tsMs) ? t - submitted.get(tsMs) : null });
  }
  const inWindow = done.filter((d) => d.at >= fromAbs && d.at < toAbs).sort((a, b) => a.at - b.at);
  const sortedPaints = [...paints].sort((a, b) => a - b);
  const latency = [];
  const chgWait = [];
  const enc = [];
  let latDropped = 0;
  let latFromGrab = 0;
  for (const d of inWindow) {
    const run = runAt(d.at);
    const host = run?.byTs.get(d.tsMs);
    if (!host) continue;
    enc.push(host.enc);
    // 소프트웨어 경로의 정지 보정 장 — 화면은 그대로다(지연이 없다)
    if (host.refine) continue;
    const painted = sortedPaints.find((p) => p >= d.at - 0.5);
    if (host.chg == null) latFromGrab += 1;
    else chgWait.push(Math.max(0, grabStartMs(host, encoder) - host.chg));
    const changedAt = run.head.startUnixMs + (host.chg ?? grabStartMs(host, encoder));
    // 디코드 뒤 100ms 안에 그리기가 없으면 다른 장의 그리기와 맞물린다 — 표본에서 빼되 몇 장인지 남긴다(뷰어가 밀리면 늘어난다)
    if (painted != null && painted - d.at < 100) latency.push(painted - changedAt + oneWayMs);
    else latDropped += 1;
  }
  const bytes = hostFrames.reduce((s, f) => s + f.bytes, 0);
  // 호스트가 장을 낼 때 본 요청 창 — 값별 장 수(장 기록에 win 이 없는 옛 도우미 · H.264 면 빈다)
  const windows = hostFrames.map((f) => f.win).filter((w) => w != null);
  const windowCounts = {};
  for (const w of windows) windowCounts[w] = (windowCounts[w] ?? 0) + 1;
  const viewerSamples = viewer.samples.filter((x) => x.at >= fromAbs && x.at <= toAbs);
  const numbers = (k) => viewerSamples.map((x) => x[k]).filter((x) => x !== "" && x != null).map(Number);
  const floors = numbers("rttFloor");
  const viewerWindows = numbers("screenWindow");
  return {
    encoder,
    runs: runs.filter((r) => r.frames.some((f) => r.head.startUnixMs + f.ts >= fromAbs && r.head.startUnixMs + f.ts < toAbs)).length,
    size: `${runs.at(-1).head.width}x${runs.at(-1).head.height}`,
    threads: runs.at(-1).head.threads,
    fpsCap: runs.at(-1).head.fps ?? fallbackFps ?? null,
    columns: encoder === "gsc" ? (columnsOfRun.get(inWindow.at(-1)?.runId) ?? null) : null,
    hostFps: hostFrames.length / seconds,
    decodedFps: inWindow.length / seconds,
    paintedFps: paints.length / seconds,
    encP50: pct(enc, 50), encP95: pct(enc, 95),
    grabP50: pct(hostFrames.filter((f) => !f.refine).map((f) => grabCostMs(f, encoder)), 50),
    decP50: pct(inWindow.map((d) => d.decodeMs).filter((x) => x != null), 50),
    decP95: pct(inWindow.map((d) => d.decodeMs).filter((x) => x != null), 95),
    latP50: pct(latency, 50), latP95: pct(latency, 95),
    chgWaitP50: pct(chgWait, 50),
    // 인과 검사: 그리기가 긁기보다 먼저면 시계 맞춤이 틀렸다
    latNegative: latency.filter((x) => x < 0).length,
    latDropped,
    latFromGrab,
    kbps: (bytes * 8) / seconds / 1000,
    linkUse: linkKbps ? (bytes * 8) / seconds / 1000 / linkKbps : null,
    windowCounts,
    windowP50: pct(windows, 50),
    viewerWindows: [...new Set(viewerWindows)].sort((x, y) => x - y),
    rttFloorMin: floors.length ? Math.min(...floors) : null,
    rttFloorMax: floors.length ? Math.max(...floors) : null,
    qP50: pct(hostFrames.map((f) => f.q).filter((q) => q != null), 50),
    qP10: pct(hostFrames.map((f) => f.q).filter((q) => q != null), 10),
    qP90: pct(hostFrames.map((f) => f.q).filter((q) => q != null), 90),
    // 마지막 실행의 처음(예열 포함)부터 창 끝까지 초마다 [초, 장 수, 눈금 중앙값, 창 중앙값] — 눈금이 오르는 데 걸린 시간 · 창이 바뀐 때를 본다
    perSecond: (() => {
      const last = runs.at(-1);
      const by = new Map();
      for (const f of last.frames) {
        if (last.head.startUnixMs + f.ts >= toAbs) continue;
        const s = Math.floor(f.ts / 1000);
        const b = by.get(s) ?? { n: 0, q: [], w: [] };
        b.n += 1;
        if (f.q != null) b.q.push(f.q);
        if (f.win != null) b.w.push(f.win);
        by.set(s, b);
      }
      return [...by].sort((x, y) => x[0] - y[0]).map(([s, b]) => [s, b.n, pct(b.q, 50) ?? null, pct(b.w, 50) ?? null]);
    })(),
    resets: hostFrames.filter((f) => f.reset).length,
  };
}

function cpuDelta(before, after, seconds, loadPid) {
  const first = new Map(before.tree.map((p) => [p.pid, p.cpuMs]));
  const sum = (pred) => after.tree.filter(pred).reduce((s, p) => s + (p.cpuMs - (first.get(p.pid) ?? 0)), 0) / 1000 / seconds;
  // 창 안에서 끝난 남의 프로세스 몫은 빠진다 — 낮게 나올 수는 있어도 높게 나오지는 않는다
  const delta = (pid) => Math.max(0, after.others[pid] - (before.others[pid] ?? 0)) / 1000 / seconds;
  const loadCores = loadPid != null && after.others[loadPid] != null ? delta(loadPid) : null;
  const bg = Object.keys(after.others).reduce((s, pid) => s + delta(pid), 0) - (loadCores ?? 0);
  // 창 안에서 끝난 호스트 프로세스(사다리 · 동영상 모드 · 오류로 바뀐 캡쳐 자식)는 after 에 없어 그 몫을 잴 수 없다 — 수만 남긴다(hostCores 가 낮게 나온다)
  const afterPids = new Set(after.tree.map((p) => p.pid));
  const hostExited = before.tree.filter((p) => isHostProcess(p) && !afterPids.has(p.pid)).length;
  return { hostCores: sum(isHostProcess), hostExited, viewerCores: sum((p) => !isHostProcess(p)), backgroundCores: bg, loadCores };
}

// ── 한 칸 ─────────────────────────────────────────────────────────────────────

async function poll(fn, ok, tries = 80, ms = 250) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn();
    if (ok(v)) return v;
    await sleep(ms);
  }
  throw new Error(`기다리다 지쳤다: ${J(v)?.slice(0, 300)}`);
}

const call = (c, cmd, args = {}) =>
  c.eval(`window.__TAURI_INTERNALS__.invoke(${J(cmd)}, ${J(args)}).then((r) => ({ ok: true, r }), (e) => ({ ok: false, e: String(e?.message ?? e) }))`);

async function runCell(a) {
  const hostCpus = HOST_PRESETS[a.host] ?? cpusOf(BigInt(a.host));
  const hostMask = maskOf(hostCpus);
  // 뷰어는 따로 주지 않으면 호스트가 안 쓰는 코어 여덟(P 코어부터) — 뷰어가 병목이 되어 호스트의 수를 가리지 않게. 호스트가 다 쓰면 나눠 쓴다(표에 남는다)
  const rest = [...P_CORES, ...E_CORES].filter((c) => !hostCpus.includes(c)).slice(0, 8);
  const viewerCpus = a.viewer ? (HOST_PRESETS[a.viewer] ?? cpusOf(BigInt(a.viewer))) : rest.length >= 4 ? rest : HOST_PRESETS.all;
  const viewerMask = maskOf(viewerCpus);
  if (a.viewer && viewerCpus.some((c) => hostCpus.includes(c))) console.warn(`주의: 뷰어 코어(${a.viewer})가 호스트 코어(${a.host})와 겹친다 — 서로의 CPU 를 빼앗는다`);
  const logical = a.logical ?? hostCpus.length;
  const physical = a.physical ?? Math.min(hostCpus.length, logical);
  const [w, h] = a.size.split("x").map(Number);
  const corpus = corpusFile(a.scene);
  const dataDir = mkdtempSync(join(tmpdir(), "gpv-fps-"));
  const frameLogDir = join(dataDir, "frames");
  mkdirSync(frameLogDir);
  writeFileSync(join(dataDir, "settings.json"), J({ settings: { uiLanguage: "ko" } }));
  const env = {
    GPV_DATA_DIR: dataDir,
    GPV_WEBVIEW_DIR: join(dataDir, "webview"),
    GPV_E2E_CDP_PORT: String(PORT),
    GPV_REMOTE_E2E: "1",
    GPV_REMOTE_BIN_DIR: BIN_DIR,
    GPV_REMOTE_FAKE_FRAME_LOG: frameLogDir,
    GPV_REMOTE_FAKE_LOGICAL_CPUS: String(logical),
    GPV_REMOTE_FAKE_PHYSICAL_CPUS: String(physical),
    ...(a.link !== "fast" ? { GPV_REMOTE_DEV_LINK: a.link } : {}),
    ...(a.codecProfile ? { GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE: a.codecProfile } : {}),
    ...(a.slowLink ? { GPV_REMOTE_FAKE_SLOW_LINK: a.slowLink } : {}),
    ...(a.coarsest ? { GPV_REMOTE_FAKE_COARSEST_QUALITY: a.coarsest } : {}),
    ...(corpus
      ? {
          GPV_REMOTE_FAKE_CORPUS: corpus,
          GPV_REMOTE_FAKE_CORPUS_SIZE: a.size,
          GPV_REMOTE_FAKE_CORPUS_FPS: String(a.sceneFps),
          GPV_REMOTE_FAKE_CORPUS_TILE: String(a.tile),
          GPV_REMOTE_FAKE_CAPTURE_SIZE: `${w * a.tile}x${h * a.tile}`,
        }
      : {}),
  };
  const { cmd, appPid } = await launchApp(env, viewerMask);
  let main = null;
  let viewer = null;
  let hostLoad = null;
  const rows = [];
  try {
    main = await poll(() => connect({ port: PORT }).catch(() => null), (c) => !!c, 120, 500);
    const on = await call(main, "remote_host_config_set", { patch: { enabled: true } });
    if (!on.ok) throw new Error(`수신 켜기 실패: ${on.e}`);
    await poll(() => call(main, "remote_host_status"), (s) => s.ok && s.r.listening === true, 120);
    // 호스트 net 을 호스트 코어로 옮긴다 — 세션의 도우미 · 캡쳐 자식이 여기서 태어나 같은 마스크를 물려받는다
    const net = processTree(appPid).tree.find((p) => /gitpervisor-remote-net/i.test(p.name) && p.host);
    if (!net) throw new Error("호스트 net 을 못 찾았다");
    setAffinity(net.pid, hostMask);
    hostLoad = startHostLoad(a.hostLoad, hostMask);
    const address = (await poll(() => call(main, "remote_host_address"), (x) => x.ok && !!x.r.address)).r.address;
    const viewerId = (await call(main, "remote_viewer_identity")).r;
    await call(main, "remote_host_peer_add", { viewerId, name: "fps-viewer", allowControl: false });
    const saved = await call(main, "remote_viewer_add_host", { address, name: "fps-host" });
    if (!saved.ok) throw new Error(`호스트 저장 실패: ${saved.e}`);
    const hostId = saved.r.hostId;
    const opened = await call(main, "open_remote_viewer_window", { origin: await main.eval("location.origin"), hostId, want: "view" });
    if (!opened.ok) throw new Error(`뷰어 창 실패: ${opened.e}`);
    viewer = await connectLabel("remote-viewer", { port: PORT, prefix: true });
    // 승인 전에 심는다 — Worker · VideoDecoder 는 실행의 머리가 와야 만들어진다
    await viewer.eval(PROBE);
    const pending = await poll(() => call(main, "remote_host_status"), (s) => s.ok && !!s.r.pendingApproval);
    await call(main, "remote_host_session_decide", { requestId: pending.r.pendingApproval.requestId, decision: "view", remember: false });

    const oneWayMs = a.link === "fast" ? 0 : Number(/rtt:(\d+)/.exec(a.link)?.[1] ?? 0) / 2;
    const linkKbps = Number(/kbps:(\d+)/.exec(a.link)?.[1] ?? 0) || null;
    const viewerLog = { timeOrigin: 0, clockOffset: 0, decoded: [], h264In: [], h264Out: [], paints: [], samples: [] };
    const offsets = [];
    const drain = async () => {
      const d = await viewer.eval(DRAIN);
      viewerLog.timeOrigin = d.timeOrigin;
      offsets.push(d.clock.at(-1)[1] - d.clock.at(-1)[0]);
      viewerLog.clockOffset = offsets.reduce((x, y) => x + y, 0) / offsets.length;
      for (const k of ["decoded", "h264In", "h264Out", "paints"]) viewerLog[k].push(...d[k]);
      if (d.canvas) viewerLog.samples.push({ at: Date.now(), screenWindow: d.canvas.screenWindow, rttFloor: d.canvas.rttFloor });
      return d;
    };
    // 새 탭은 글자 우선 · 안전망 꺼짐으로 붙는다(remote_viewer_link.rs 의 새 탭)
    let applied = "textFirst";
    for (const profile of profilesOf(a)) {
      const wantH264 = profile === "h264";
      // 툴바(와 [화면] 고르기)는 세션이 붙은 뒤에 생긴다
      const sessionId = Number(await poll(() => viewer.eval(`document.querySelector('[data-gpv="remote-viewer-tab-panel"][data-state="connected"]')?.dataset.sessionId ?? null`), (x) => x != null, 120));
      await poll(() => viewer.eval(`!!document.querySelector('[data-gpv="remote-viewer-screen-profile"]')`), (x) => x === true, 120);
      const switchedAt = Date.now();
      if (wantH264) {
        // 툴바에는 H.264 를 고르는 자리가 없다 — 화면 코덱이 거듭 실패했을 때 창이 보내는 것과 같은 커맨드를 부른다
        const sent = await call(viewer, "remote_viewer_screen_profile", { sessionId, profile: "textFirst", h264Fallback: true });
        if (!sent.ok) throw new Error(`H.264 안전망 요청 실패: ${sent.e}`);
      } else if (profile !== applied) {
        await viewer.eval(`(() => { const e = document.querySelector('[data-gpv="remote-viewer-screen-profile"]');
          Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(e, ${J(profile)});
          e.dispatchEvent(new Event("change", { bubbles: true })); })()`);
      }
      // 강제하면 그 이름을 기다린다(capture_corpus.rs forced_screen_codec_profile — 글자 우선에는 걸리지 않는다). 강제하지 않으면 어느 단계가
      // 어느 코덱인지는 도우미의 표라 여기서 되풀이하지 않는다 — 화면 코덱이면 기다림을 끝내고, 그린 이름은 결과 줄의 codec 이 말한다
      const videoStep = profile === "videoSharp" || profile === "videoSmooth" || profile === "slowLink";
      const codec = wantH264 ? "H.264" : a.codecProfile === null ? null : videoStep ? FORCED_CODECS[a.codecProfile] : "gsc1";
      await poll(() => drain().then((d) => d.canvas?.codec), (c) => (codec === null ? Object.values(FORCED_CODECS).includes(c) : c === codec), 120);
      // 단계를 바꿨으면 그 단계의 새 실행이 떠야 한다(호스트의 다시 띄우기 관문 1초) — 옛 실행을 재지 않게 기록의 머리(뜬 시각 · fps)로 기다린다.
      // 바꾼 뒤에 떴어도 옛 단계일 수 있다(단계 동기화가 BUSY 로 다시 보내는 사이 도우미가 스스로 다시 띄움). 머리에 fps 가 없는 옛 도우미만 시각으로 본다
      if (profile !== applied) {
        const encoderOf = wantH264 ? "mf-sw" : "gsc";
        await poll(
          () => readFrameLogs(frameLogDir).some((l) => l.head.encoder === encoderOf && l.head.startUnixMs >= switchedAt && (wantH264 || l.head.fps == null || l.head.fps === PROFILE_FPS[profile])),
          (x) => x,
          120,
        );
      }
      applied = profile;
      await sleep(a.warmup * 1000);
      await drain();
      const before = processTree(appPid);
      const fromAbs = Date.now();
      // 5초마다 비운다 — 창 안의 배열이 끝없이 크지 않게
      for (let t = 0; t < a.seconds; t += 5) {
        await sleep(Math.min(5, a.seconds - t) * 1000);
        await drain();
      }
      const toAbs = Date.now();
      const after = processTree(appPid);
      // 잰 동안 그린 실행의 코덱 — 끝에서 canvas 가 말하는 이름(CPU 를 잰 뒤에 묻는다)
      const drawnCodec = (await drain()).canvas?.codec ?? null;
      if (a.shot) writeFileSync(a.shot, Buffer.from((await viewer._send("Page.captureScreenshot", { format: "png" })).result.data, "base64"));
      // 가짜의 H.264 후보는 장면이든 시험 무늬든 소프트웨어 MFT 다(capture_args.rs `fake_capture_child_spec`)
      const encoder = wantH264 ? "mf-sw" : "gsc";
      const s = summarize({ logs: readFrameLogs(frameLogDir), viewer: viewerLog, fromAbs, toAbs, encoder, oneWayMs, linkKbps, fallbackFps: PROFILE_FPS[profile] });
      const hostAffinities = [...new Set(after.tree.filter(isHostProcess).map((p) => p.affinity))];
      // 부하가 정말 호스트 코어에 묶여 돌았는지 — 코어 몫(loadCores)과 선호도를 표에 남긴다
      const loadAffinity = hostLoad ? ps(`[int64](Get-Process -Id ${hostLoad.load.pid}).ProcessorAffinity | ConvertTo-Json`) : null;
      // mode 는 옛 결과 줄과 견주려고 남긴다(gsc · h264)
      rows.push({ ...s, ...cpuDelta(before, after, (toAbs - fromAbs) / 1000, hostLoad?.load.pid), hostAffinities, loadAffinity, profile, codec: drawnCodec, mode: wantH264 ? "h264" : "gsc" });
    }
  } finally {
    hostLoad?.load.kill();
    viewer?.close();
    main?.close();
    // 우리가 띄운 앱만 내린다 — 자손(WebView2 · net · 도우미)은 앱과 함께 끝난다
    spawnSync("taskkill", ["/PID", String(appPid), "/T", "/F"]);
    cmd.kill();
    await sleep(1000);
    // 방금 내린 앱이 폴더를 조금 더 쥐고 있으면 EPERM 이 난다 — 여기서 던지면 잰 값이 통째로 버려진다(2026-12-22 무효 회차 열에 아홉). 남은 폴더만 알린다
    try {
      rmSync(dataDir, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
    } catch (error) {
      console.warn(`  ※ 임시 폴더 ${dataDir} 를 못 지웠다(잰 값은 그대로 쓴다): ${error.message}`);
    }
  }
  return { cell: { scene: a.scene ?? "test-pattern", size: a.size, tile: a.tile, sceneFps: a.sceneFps, host: a.host, hostMask: `0x${hostMask.toString(16)}`, viewer: a.viewer ?? "rest", viewerMask: `0x${viewerMask.toString(16)}`, logical, physical, hostLoad: a.hostLoad, link: a.link, codecProfile: a.codecProfile, slowLink: a.slowLink, coarsest: a.coarsest }, rows };
}

function printCell({ cell, rows }) {
  for (const r of rows) {
    if (!r.encoder) {
      console.log(`${cell.scene} ${r.profile}: 기록 없음`);
      continue;
    }
    console.log(
      `${cell.scene}×${cell.tile} @${cell.sceneFps} | host ${cell.host}(${cell.logical}/${cell.physical})${cell.hostLoad ? ` +load ${cell.hostLoad}` : ""} · viewer ${cell.viewer} | ${cell.link} | ${r.profile} ${r.codec ?? "-"} ${r.size} cap ${r.fpsCap ?? "-"} col ${r.columns ?? "-"} thr ${r.threads ?? "-"} | ` +
        `painted ${r1(r.paintedFps)} fps (host ${r1(r.hostFps)} · decoded ${r1(r.decodedFps)}) | enc p50 ${r1(r.encP50)} p95 ${r1(r.encP95)} | ` +
        `dec p50 ${r1(r.decP50)} p95 ${r1(r.decP95)} | lat p50 ${r1(r.latP50)} p95 ${r1(r.latP95)}${r.latNegative ? ` (음수 ${r.latNegative}!)` : ""}` +
        `${r.latDropped ? ` (뺀 장 ${r.latDropped})` : ""}${r.latFromGrab ? ` (긁기 기준 ${r.latFromGrab})` : ""} | grab p50 ${r1(r.grabP50)} | ` +
        `cpu host ${r1(r.hostCores)}${r.hostExited || r.runs > 1 ? ` (실행 ${r.runs} · 끝난 호스트 프로세스 ${r.hostExited} — 그 몫 빠짐, 낮게 나옴)` : ""} viewer ${r1(r.viewerCores)} bg ${r1(r.backgroundCores)}${r.loadCores != null ? ` load ${r1(r.loadCores)}@0x${Number(r.loadAffinity).toString(16)}` : ""} | ${Math.round(r.kbps)} kbps${r.linkUse != null ? ` (link ${Math.round(r.linkUse * 100)}%)` : ""} | q ${r.qP50 ?? "-"} | ` +
        `win p50 ${r.windowP50 ?? "-"} ${J(r.windowCounts)} · viewer ${r.viewerWindows.join("/") || "-"} · floor ${r.rttFloorMin ?? "-"}~${r.rttFloorMax ?? "-"} ms | aff ${r.hostAffinities.join(",")}`,
    );
  }
  const [w, h] = cell.size.split("x").map(Number);
  const scaled = cell.scene === "test-pattern" ? [] : rows.filter((r) => r.size && r.size !== `${w * cell.tile}x${h * cell.tile}`).map((r) => r.profile);
  if (scaled.length) {
    console.log(`  ※ ${scaled.join(" · ")}: 캡쳐가 장면 그림보다 작아 장면 원본이 CPU 로 줄였다 — 실제 Windows DXGI 는 GPU 로 줄인다. 그 줄의 grab · 장 수 · 호스트 CPU 는 비관 쪽이다`);
  }
  if ([cell.host, cell.viewer].some((x) => x === "p4" || x === "e4")) {
    console.log("  ※ p4 · e4 는 둘 다 낙관 쪽이다(이 PC 의 코어는 E 코어까지 최근 세대) — 흔한 4코어 노트북은 ×1.6 ~ 2.0 느리다고 보고 읽는다 [추정]");
  }
  mkdirSync(dirname(RESULTS), { recursive: true });
  appendFileSync(RESULTS, J({ at: new Date().toISOString(), ...cell, rows }) + "\n");
}

// ── 틀 검증: 알려진 속도의 장면 ──────────────────────────────────────────────
// ① 시험 무늬 · H.264 안전망: 가짜 H.264 는 30fps 고정 · 가벼움 → 그린 장 30.0±0.5, 세 셈(host · decoded · painted)이 1% 안.
// ② 장면 10fps · 호스트 전체: 장면이 1초에 10번만 바뀐다 → gsc 도 10.0±0.3 를 넘지 못하고, 세 셈이 맞는다. 15fps 로 두면 1080p 동영상
//    장면의 gsc 인코드 p95(바쁜 PC 에서 80ms 안팎 — 2026-12-20)가 눈금 66.7ms 를 넘어 장면이 아니라 코덱이 상한이 된다 — 틀이 아니라 코덱을 잰다.
// ③ 회선 kbps:2000: 잰 kbps ≤ 2040 + 한 장(병목을 넘지 못한다). 잰 kbps 는 창 안에서 호스트가 낸 장의 바이트 합이라, 2fps 안팎인 이 칸은
//    창 끝에 걸린 한 장이 20초 평균의 2% 를 넘는다(같은 코드로 2038 · 2045 · 2067 — 2026-12-21).
// 어긋나면 틀이 틀린 것이다 — 그 칸의 수를 믿지 마라.
async function selfCheck() {
  const checks = [];
  const near = (x, want, tol) => x != null && Math.abs(x - want) <= tol;
  const agree = (r) => r && Math.max(r.hostFps, r.decodedFps, r.paintedFps) - Math.min(r.hostFps, r.decodedFps, r.paintedFps) <= Math.max(0.3, r.hostFps * 0.01);
  const one = await runCell(parseArgs(["--mode", "h264", "--host", "all", "--seconds", "20"]));
  printCell(one);
  checks.push(["① 시험 무늬 H.264 30fps", near(one.rows[0]?.paintedFps, 30, 0.5) && agree(one.rows[0])]);
  const scene = await runCell(parseArgs(["--scene", "video_full", "--scene-fps", "10", "--mode", "gsc", "--host", "all", "--seconds", "20"]));
  printCell(scene);
  checks.push(["② 장면 10fps → gsc 10fps", near(scene.rows[0]?.paintedFps, 10, 0.3) && agree(scene.rows[0]) && scene.rows[0].latNegative === 0]);
  const link = await runCell(parseArgs(["--scene", "video_full", "--mode", "gsc", "--host", "all", "--link", "kbps:2000,rtt:40", "--seconds", "20"]));
  printCell(link);
  const linkRow = link.rows[0];
  const oneFrameKbps = linkRow ? linkRow.kbps / Math.max(1, linkRow.hostFps * 20) : 0;
  checks.push(["③ 2000kbps 를 넘지 않는다", linkRow?.kbps <= 2040 + oneFrameKbps]);
  // ④ 코어 흉내: P 코어 넷(논리 0 1 10 11 = 0xc03)에 묶였고, SMT 없는 4코어 · 1080p 기둥 하나라 인코더 스레드 = 물리 4 − 1 = 3
  const p4 = await runCell(parseArgs(["--scene", "video_full", "--mode", "gsc", "--host", "p4", "--seconds", "10"]));
  printCell(p4);
  checks.push(["④ 호스트 프로세스가 0xc03 에 묶이고 스레드 3", J(p4.rows[0]?.hostAffinities) === J([0xc03]) && p4.rows[0]?.threads === 3 && p4.rows[0]?.hostCores <= 4.1]);
  for (const [name, ok] of checks) console.log(`${ok ? "통과" : "실패"}  ${name}`);
  process.exit(checks.every(([, ok]) => ok) ? 0 : 1);
}

const args = parseArgs(process.argv.slice(2));
if (args.build) {
  buildBenchBinaries();
  if (process.argv.length === 3) process.exit(0); // --build 하나만 줬으면 굽기만
}
if (!existsSync(APP_EXE)) {
  console.error(`${APP_EXE} 가 없다 — node tests/e2e/shard.mjs prod 로 한 번 굽는다`);
  process.exit(2);
}
if (!existsSync(join(BIN_DIR, "gitpervisor-remote-agent.exe"))) {
  console.error(`${BIN_DIR} 에 릴리스 도우미가 없다 — --build`);
  process.exit(2);
}
if (args.check) await selfCheck();
else printCell(await runCell(args));
