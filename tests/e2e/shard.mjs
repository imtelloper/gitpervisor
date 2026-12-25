// e2e 병렬 실행 드라이버 — 앱 인스턴스 N개를 띄우고 스위트를 N등분해 동시에 돌린다.
//
//   사용법:  node tests/e2e/shard.mjs           (기본 3샤드)
//            node tests/e2e/shard.mjs 4         (4샤드)
//            GPV_E2E_KEEP=1 node tests/e2e/shard.mjs   (끝나고 앱·데이터를 남긴다 — 디버깅용)
//
// ## 갈라야 하는 것 넷 (셋이 아니다 — 네 번째에서 한 번 막혔다)
//
// 1. **데이터 디렉터리** — `GPV_DATA_DIR`(`state::data_root`). Tauri 는 데이터 경로를
//    `identifier` 하나에서 파생시키므로 원래는 identifier 마다 따로 빌드해야 했다.
//    Windows 에선 `%APPDATA%` 로도 못 가른다(`dirs-sys` 가 `SHGetKnownFolderPath`).
// 2. **CDP 포트** — `GPV_E2E_CDP_PORT`(`lib.rs::browser_args`). 러너는 `GPV_E2E_PORT` 로 본다.
// 3. **픽스처** — 러너가 각자 `mkdtemp` 로 만들고 **소유자 PID** 를 남긴다. 그게 없으면
//    나중에 시작한 샤드의 `purgeStaleFixtures` 가 앞 샤드의 살아 있는 픽스처를 지운다.
// 4. **WebView2 유저데이터 폴더** — `GPV_WEBVIEW_DIR`(`lib.rs::webview_data_dir`).
//    이걸 빼먹어 2샤드에서 `HRESULT(0x8007139F)`(ERROR_INVALID_STATE)로 막혔다 — 이 폴더도
//    identifier 파생이라(`tauri/src/manager/webview.rs:534`), 인스턴스마다 포트가 다르면
//    WebView2 가 "같은 폴더에 다른 환경 옵션"을 거부한다. CLAUDE.md 가 적어 둔 바로 그 함정이고,
//    **다른 워크트리의 `.dev` 앱이 떠 있어도 같은 이유로 막힌다.**
//
// 넷 다 **디버그 빌드 전용**이다. 릴리스에 남기면 환경변수 하나로 사용자의 프로젝트 목록·
// 설정·쿠키·로그인 세션을 빈 폴더로 갈아치울 수 있다.
//
// ## 설치본을 건드리지 않는다 (2026-09-17 사고)
//
// 사용자는 설치본을 켜 둔 채 **그 터미널 안에서** Claude Code 를 돌린다 — 이 드라이버도 대개 설치본의
// 자식 트리에서 돈다. 샤드 회차 중 설치본(v0.5.3)이 멈추자 세션·드라이버·샤드 앱이 통째로 죽었고,
// 조사해 보니 debug exe 가 plain `cargo build` 로 **설치본 identifier** 를 달고 있어 샤드 앱들이
// 설치본의 로그·session.json·썸네일 캐시·인앱 브라우저 프로필에 쓰고 있었다. 그래서:
// - 드라이버가 **`.dev` identifier 로 직접 빌드**하고 exe 에 그 문자열이 있는지 확인한다.
//   앱도 설치본 identifier + e2e 환경변수면 뜨자마자 exit 3 (`lib.rs` e2e_env_on_installed_identifier).
// - 샤드 앱은 set_focus 로 전경을 뺏지 않고(tao 는 SendInput 으로 Alt 를 주입해 뺏는다) 전역 단축키를
//   잡지 않는다(`lib.rs` is_e2e_shard_instance). 인앱 브라우저 프로필도 자기 폴더에 둔다. 단 창 생성 시
//   활성화는 막지 못한다 — 막으면 WebView2 포커스가 죽어 스위트가 무더기로 깨진다(`lib.rs` 메인 창 주석).
// - 설치본 메인 창에 2초마다 WM_NULL 을 보내 **연속 무응답이거나 여유 메모리 8% 미만이면 회차를
//   끊는다.** 멈춘 호출은 특정하지 못했다(덤프 없음) — 원인 대신 증상으로 막는다. 끝에 감시 요약이 나온다.
// - 앱은 **트리째** 거두고(taskkill /T), 시그널(콘솔 닫힘 포함)에도 정리하며, 죽은 드라이버가 남긴
//   폴더·앱은 다음 실행이 소유자 표식으로 **자기 것만** 거둔다.
// - 설치본 health 는 터미널에서 띄운 다른 Gitpervisor 트리를 자기 것으로 세지 않는다(`health/probe.rs`
//   tree_pids) — 전에는 샤드 앱 WebView2 가 잡혀 danger → PTY 출력 128KB/s 로 조였다. **설치본에는
//   다음 릴리스부터 반영된다.**
//
// 전역 단축키는 프로세스 간 공유라 `HotKey already registered` 가 뜨지만 치명적이진 않다.
//
// ## 공유하는 것 / 가르는 것
//
// vite(39090)는 **하나를 공유한다** — 정적 서빙이라 인스턴스가 늘어도 상관없다.
// `app_local_data_dir`(LSP 캐시 270MB 등)도 **일부러 공유한다** — 샤드마다 받으면 그게 더 느리다.
// 갈라야 하는 것은 위의 넷뿐이다.
//
// ## 샤드 배치 — 가를 수 없는 것 (`run.mjs` 의 `GLOBAL_RESOURCE`·`CHAINS`)
//
// - **머신 전역 자원**(클립보드·전역 단축키)을 쓰는 스위트는 전부 1번 샤드로 간다.
// - **앞 스위트가 만든 픽스처 상태**를 이어 쓰는 스위트(02→03→04→17)는 덩어리째 한 샤드로.
// - 순차 실행에선 앞 스위트가 뷰어를 열어 둔 덕에 통과하던 스위트가 있었다(20·21·25).
//   샤드에선 그 스위트가 **그 앱의 첫 뷰어 마운트**일 수 있다 — lazy 청크·테마·provider 가
//   아직 없다. 샤딩에서만 깨지는 실패가 나오면 먼저 "앞 스위트가 해 둔 무엇에 기대는가"를 본다.
//
// ## 출력
//
// 샤드 출력을 섞어 흘리면 읽을 수 없다. 각자 로그 파일로 받고 끝나면 샤드별 요약만 모은다.
// 실패 줄은 함께 낸다 — "어느 샤드의 어느 스위트"가 곧 재현 명령이다.
//
// ## prod 모드 — `node tests/e2e/shard.mjs prod` (릴리스 전 필수 · `.claude/skills/release/SKILL.md`)
//
// 위의 회차는 전부 **dev 창**에서 돈다: vite 가 내주는 풀어 놓은 모듈, 그리고 **CSP 없음**(dev 창은 devUrl 을
// 직접 로드하고, Tauri 는 자기가 내주는 html 응답에만 security.csp 를 붙인다). 그래서 "릴리스에서만 깨지는 것"은
// 이 회차가 원리상 못 본다 — 2026-11-25 에 그 구멍으로 사고가 드러났다: AVIF 변환이 v0.3.1~v0.16.8 내내 설치본에서
// 전부 실패하고 있었다(코덱 WASM 을 메인 스레드에서 컴파일 → CSP 가 거절). 전체 e2e 는 그동안 계속 초록이었다.
//
// prod 모드는 **프로덕션 번들을 품고 CSP 가 걸린 실제 Tauri 창**을 띄워, 훅 없이 도는 단언(PROD_SUITES)을 돌린다.
// 릴리스와 같은 것: `vite build` 번들 · tauri 자산 서빙(http://tauri.localhost) · security.csp. 다른 것: Rust 최적화
// 프로필뿐이다 — 디버그라야 CDP 포트와 위의 격리 환경변수 넷이 열린다(둘 다 debug_assertions 전용).
// 빌드가 `dist/` 와 `public/pdfjs/` 를 새로 쓴다(beforeBuildCommand) — 다른 회차가 도는 중엔 돌리지 마라.
// 처음엔 의존성 전체를 디버그로 다시 굽느라 10분 넘게 걸리고, 그 뒤로는 번들+앱 크레이트만이라 몇 분이다.
// **릴리스에서만 깨질 수 있는 것**(CSP·WASM·Worker·번들 경로·자산 MIME)을 고치거나 새로 넣으면 그 동선을
// 훅 없이(DOM·디스크로) 재는 단언을 prod 블록으로 붙이고 번호를 PROD_SUITES 에 넣어라.
import { spawn, spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync, mkdtempSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = fileURLToPath(new URL("../..", import.meta.url));
const RUNNER = fileURLToPath(new URL("./run.mjs", import.meta.url));
const PROD = process.argv[2] === "prod";
const DEV_EXE = join(REPO, "src-tauri", "target", "debug", "gitpervisor.exe");
/** prod 모드 빌드는 target 을 가른다 — 같은 곳에 구우면 dev exe 가 custom-protocol 판으로 덮여 다음 dev:app 이
 *  통째로 재빌드되고, dev 앱이 떠 있으면 exe 가 잠겨 빌드가 실패한다. `/target/` 아래라 gitignore 에 걸린다. */
const PROD_TARGET = join(REPO, "src-tauri", "target", "e2e-prod");
const PROD_EXE = join(PROD_TARGET, "debug", "gitpervisor.exe");
const APP_EXE = PROD ? PROD_EXE : DEV_EXE;
/** prod 모드에서 도는 스위트 — **훅 없이 도는 단언**(prod 블록)이 있는 것만. 나머지는 훅이 없어 통째로 skip 한다. */
const PROD_SUITES = "61,72,74,75,76,78,83,84";
/** 원격 데스크톱 스위트(74)가 이 회차에 도는가 — 그럴 때만 원격 실행 파일 둘을 빌드한다(iroh 트리가 딸려 와 몇 분이고,
 *  원격 크레이트가 컴파일되지 않는 순간에도 다른 스위트의 좁힌 회차는 돌아야 한다). */
const RUNS_REMOTE_SUITE = ((list) => !list.length || list.includes("74"))(
  (process.env.GPV_E2E_ONLY || (PROD ? PROD_SUITES : "")).split(",").map((s) => s.trim()).filter(Boolean),
);
const CARGO = ((p) => (existsSync(p) ? p : "cargo"))(
  join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo"),
);
const VITE_JS = join(REPO, "node_modules", "vite", "bin", "vite.js");
/** vite 포트 — 기본 39090(tauri.conf.json 의 devUrl). 다른 워크트리의 vite 가 39090 을 쥐고 있으면 그것을 "이미 실행 중"으로 집어
 *  **남의 프런트엔드로** 회차가 돈다. 그때는 `GPV_E2E_VITE_PORT` 로 비켜 간다 — 이 포트로 vite 를 띄우고 exe 의 devUrl 도 바꿔 굽는다. */
const VITE_PORT = Number(process.env.GPV_E2E_VITE_PORT || 39090);
const VITE_URL = `http://localhost:${VITE_PORT}/`;
/** 샤드별 CDP 포트. 29222(기본 dev 앱)·29223(다른 세션 관례)을 피해서 시작한다. */
const PORT_BASE = 29230;
const DEV_CONF = join(REPO, "src-tauri", "tauri.dev.conf.json");
const DEV_IDENTIFIER = JSON.parse(readFileSync(DEV_CONF, "utf8")).identifier;
/** 데이터 디렉터리 안의 소유자 표식 — 드라이버가 죽어도 다음 실행이 **자기 것만** 거둔다. */
const OWNER_FILE = ".gpv-shard-owner.json";
/** 설치본 감시: 이만큼 연속으로 응답이 없거나 여유 메모리가 바닥이면 회차를 멈춘다. */
const WATCH_STRIKES = 2;
const MIN_AVAIL_PCT = Number(process.env.GPV_E2E_MIN_AVAIL_PCT || 8);

// 기본 3 — 벽시계의 바닥은 1번 샤드에 묶인 전역 자원 스위트 묶음(클립보드·캡처, 실측 ≈229s)이라
// 4샤드로 늘려도 안 빨라지고 앱만 하나 더 떠 설치본을 누른다(2026-09-17 suite-times 기준 예상:
// 3샤드 229/135/135s · 4샤드 229/90/90/90s). 더 줄이려면 그 묶음을 쪼개야 한다(클립보드 구간 교차 잠금).
const shards = PROD ? 1 : Number(process.argv[2] || 3);
const keep = process.env.GPV_E2E_KEEP === "1";
if (!Number.isInteger(shards) || shards < 1 || shards > 12) {
  console.error(`샤드 수가 이상합니다: ${process.argv[2]} (1~12 또는 prod)`);
  process.exit(2);
}
/** 인스턴스 번호 — prod 는 9 하나(포트 29239 · 로그 이름이 같은 때 도는 dev 샤드 1~3 과 겹치지 않게). */
const INSTANCES = PROD ? [9] : Array.from({ length: shards }, (_, k) => k + 1);
const shardName = (i) => (PROD ? "prod" : `샤드 ${i}/${shards}`);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const strip = (s) => s.replace(/\x1b\[[0-9;]*m/g, "");

async function alive(url) {
  const c = new AbortController();
  const t = setTimeout(() => c.abort(), 1500);
  try {
    await fetch(url, { signal: c.signal });
    return true;
  } catch {
    return false;
  } finally {
    clearTimeout(t);
  }
}

/** 앱이 **정말 준비됐는가.** CDP 포트(`/json/version`)는 웹뷰가 뜨자마자 열리는데, 그때 페이지는
 *  아직 `about:blank` 다 — 그 상태로 러너를 붙이면 "디버그 창을 찾지 못했습니다"로 즉사한다
 *  (실측: 러너 4개가 1초 만에 전부 exit 1). 프론트가 실제로 로드됐는지까지 본다. */
async function appReady(port) {
  const c = new AbortController();
  const t = setTimeout(() => c.abort(), 1500);
  try {
    const res = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: c.signal });
    const list = await res.json();
    return list.some((x) => x.type === "page" && x.title && x.title !== "about:blank");
  } catch {
    return false;
  } finally {
    clearTimeout(t);
  }
}

/** 조건이 참이 될 때까지 기다린다. 실패는 **명시적으로** 돌려준다 — 조용히 넘어가면 다음 단계가
 *  "앱이 없다"가 아니라 "스위트가 깨졌다"로 보인다. */
async function waitFor(label, fn, tries, ms) {
  for (let i = 0; i < tries; i++) {
    if (await fn()) return true;
    await sleep(ms);
  }
  console.error(`  ✗ ${label}: ${((tries * ms) / 1000).toFixed(0)}초 안에 준비되지 않음`);
  return false;
}

/** 우리가 띄운 것만 담는다 — **남의 프로세스는 건드리지 않는다**(오늘 남의 앱에 붙는 사고가 있었다). */
const spawned = [];
/** 우리가 만든 데이터 디렉터리 — 정리 대상. */
const dataDirs = [];

/** 자식을 띄우고 **출력을 파일로 남긴다.**
 *
 *  `stdio: "ignore"` 로 두면 안 된다 — 앱이 안 뜰 때 "90초 안에 준비되지 않음" 말고는 아무
 *  단서가 없어서 진단이 불가능하다(처음에 그렇게 썼다가 그대로 막혔다). 실패한 회차의 첫
 *  질문은 언제나 "그 프로세스가 뭐라고 했나" 다. */
function launch(cmd, args, env, tag) {
  const log = join(tmpdir(), `gpv-shard-${tag}.log`);
  rmSync(log, { force: true });
  const chunks = [];
  const p = spawn(cmd, args, {
    cwd: REPO,
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  const keepTail = () => {
    // 앱 로그는 길다 — 꼬리만 남긴다(뜨지 못한 이유는 언제나 끝에 있다).
    const text = Buffer.concat(chunks).toString("utf8");
    try {
      writeFileSync(log, text.length > 200_000 ? text.slice(-200_000) : text);
    } catch {
      /* noop */
    }
  };
  p.stdout.on("data", (d) => {
    chunks.push(d);
    keepTail();
  });
  p.stderr.on("data", (d) => {
    chunks.push(d);
    keepTail();
  });
  spawned.push({ p, tag, log });
  return p;
}

/** 자식 하나를 끝까지 돌리고 stdout+stderr 를 문자열로 모은다. */
function runCollect(cmd, args, env) {
  return new Promise((resolve) => {
    const chunks = [];
    const p = spawn(cmd, args, { cwd: REPO, env: { ...process.env, ...env }, stdio: ["ignore", "pipe", "pipe"] });
    runners.push(p);
    p.stdout.on("data", (d) => chunks.push(d));
    p.stderr.on("data", (d) => chunks.push(d));
    p.on("exit", (code) => resolve({ code, text: Buffer.concat(chunks).toString("utf8") }));
  });
}

/** 러너(`run.mjs`) 자식들 — 중단할 때 같이 거둔다. */
const runners = [];
/** 설치본 감시 프로세스(PowerShell). */
let watcher = null;

/** 프로세스를 **트리째** 끝낸다. `p.kill()` 은 그 PID 하나만 죽여 WebView2·PTY 셸·LSP·git 자식이
 *  고아로 남는다. */
function killTree(pid) {
  if (!pid) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/PID", String(pid), "/T", "/F"], { stdio: "ignore" });
  } else {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      /* 이미 죽음 */
    }
  }
}

function pidAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return e.code === "EPERM";
  }
}

let cleaned = false;
/** 우리가 띄운 것만 정리한다. **여기를 건너뛰면 고아 앱·고아 vite 가 남아** 다음 실행이
 *  포트에서 막힌다(39090 을 죽은 세션의 vite 가 쥐고 있었다).
 *
 *  **동기**다 — 시그널 핸들러에서도 끝까지 돌아야 한다. 2026-09-17 에 설치본이 멈춰 그 터미널이
 *  닫히자 드라이버가 정리 없이 죽어 데이터 디렉터리 4개(270MB)가 남았다. */
function cleanup() {
  if (cleaned) return;
  cleaned = true;
  if (watcher) killTree(watcher.pid);
  if (keep) {
    console.log(`\nGPV_E2E_KEEP=1 — 앱 ${spawned.length}개와 데이터 디렉터리를 남깁니다`);
    for (const d of dataDirs) console.log(`  ${d}`);
    return;
  }
  for (const r of runners) killTree(r.pid);
  for (const { p } of spawned) killTree(p.pid);
  // taskkill /F 는 종료를 요청만 하고 돌아온다 — WebView2 자식이 파일을 늦게 놓아 5초 재시도로도 EPERM 이
  // 났고, 그 예외가 드라이버를 exit 2 로 죽였다(간헐, 2026-09-17). 정리 실패는 회차 결과가 아니다:
  // 경고만 남기고, 남은 폴더는 소유자 표식(죽은 드라이버)으로 다음 실행의 sweepStale 이 거둔다.
  for (const d of dataDirs) {
    try {
      removeShardDir(d);
    } catch (e) {
      console.error(`  ⚠ 데이터 디렉터리를 아직 못 지웠습니다(다음 실행이 정리): ${d} — ${e.code || e.message}`);
    }
  }
}

// Ctrl+C·콘솔 닫힘(설치본 터미널이 죽을 때가 이것이다)에도 정리한다. Windows 의 콘솔 닫힘은
// SIGHUP 으로 오고 약 10초 유예가 있다.
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP", "SIGBREAK"]) {
  process.on(sig, () => {
    console.error(`\n${sig} — 띄운 앱·러너를 거두고 끝냅니다`);
    cleanup();
    process.exit(130);
  });
}

/** 샤드 디렉터리를 지운다 — **소유자 표식은 마지막에.** 통째로 지우면 표식이 먼저 사라진 뒤 `webview` 에서 EPERM 이
 *  나는데, 표식 없는 폴더는 sweepStale 이 남의 것으로 보고 영영 건너뛴다(2026-12-25 까지 %TEMP% 에 40여 개가 쌓였다). */
function removeShardDir(dir) {
  const opts = { recursive: true, force: true, maxRetries: 40, retryDelay: 250 };
  for (const name of readdirSync(dir)) if (name !== OWNER_FILE) rmSync(join(dir, name), opts);
  rmSync(dir, opts);
}

/** 죽은 드라이버가 남긴 샤드 디렉터리와 그 앱을 거둔다.
 *
 *  **소유자 표식이 있고 그 드라이버가 죽은 것만** 건드린다 — `gpv-shard*` 와일드카드로 지우면
 *  살아 있는 다른 세션의 회차를 깬다(2026-09-16 에 픽스처로 실제로 당했다). 앱 PID 는 재사용될 수
 *  있으므로 **실행 파일 경로가 우리 debug exe 일 때만** 죽인다 — 같은 이름의 설치본은 절대 안 건드린다. */
function sweepStale() {
  const tmp = tmpdir();
  for (const name of readdirSync(tmp)) {
    if (!/^gpv-shard\d+-/.test(name)) continue;
    const dir = join(tmp, name);
    let owner;
    try {
      owner = JSON.parse(readFileSync(join(dir, OWNER_FILE), "utf8"));
    } catch {
      continue; // 표식 없음(옛 드라이버·남의 것) — 손대지 않는다
    }
    if (pidAlive(owner.driver)) continue;
    if (owner.app && pidAlive(owner.app)) {
      const r = spawnSync(
        "powershell.exe",
        ["-NoProfile", "-Command", `(Get-Process -Id ${Number(owner.app)} -ErrorAction SilentlyContinue).Path`],
        { encoding: "utf8" },
      );
      // dev·prod 어느 모드가 남긴 것이든 우리 디버그 exe 다.
      const path = (r.stdout || "").trim().toLowerCase();
      if (path === DEV_EXE.toLowerCase() || path === PROD_EXE.toLowerCase()) killTree(owner.app);
    }
    try {
      removeShardDir(dir);
      console.log(`죽은 회차의 잔여물 정리: ${name}`);
    } catch (e) {
      console.error(`  ⚠ 죽은 회차의 잔여물을 못 지웠습니다(다음 실행이 다시 시도): ${dir} — ${e.code || e.message}`);
    }
  }
}

/** 실행 파일이 **dev identifier** 로 빌드됐는지 보장한다.
 *
 *  plain `cargo build` 는 `tauri.dev.conf.json` 을 안 읽어 **설치본 identifier** 를 굽는다 — 그 exe 로
 *  띄운 샤드 앱 4개가 설치본의 로그·session.json·썸네일 캐시·인앱 브라우저 프로필에 썼다
 *  (2026-09-17). 그래서 드라이버가 `TAURI_CONFIG` 를 주고 직접 빌드한다: tauri-build 가 이 환경변수를
 *  설정에 병합하고 바뀌면 다시 빌드한다(`tauri-build/src/lib.rs`). 최신이면 몇 초다.
 *  앱 쪽에도 같은 가드가 있다(`lib.rs` e2e_env_on_installed_identifier — 뜨자마자 exit 3). */
/** exe 에 굽는 설정 — 포트를 비켜 간 회차만 devUrl 을 덮는다(늘 덮으면 설정 문자열이 바뀌어 평소 회차도 앱 크레이트를 다시 굽는다). */
function devTauriConfig() {
  const text = readFileSync(DEV_CONF, "utf8");
  if (VITE_PORT === 39090) return text;
  return JSON.stringify({ ...JSON.parse(text), build: { devUrl: `http://localhost:${VITE_PORT}` } });
}

function ensureDevBinary() {
  const t0 = Date.now();
  console.log(`디버그 바이너리 빌드(${DEV_IDENTIFIER})…`);
  // 피처는 회차와 무관하게 늘 켠다(dev:app 과 같다) — 회차마다 달라지면 그때마다 앱 크레이트를 다시 굽는다.
  const r = spawnSync(CARGO, ["build", "--features", "remote-dev-tools"], {
    cwd: join(REPO, "src-tauri"),
    env: { ...process.env, TAURI_CONFIG: devTauriConfig() },
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const built = r.status === 0;
  if (built) {
    console.log(`  완료 ${((Date.now() - t0) / 1000).toFixed(0)}s`);
  } else {
    const log = join(tmpdir(), "gpv-shard-build.log");
    writeFileSync(log, `${r.stdout || ""}${r.stderr || ""}${r.error ? String(r.error) : ""}`);
    const tail = (r.stderr || "").trim().split("\n").slice(-4).join("\n  ");
    console.error(`  빌드 실패(exit ${r.status}) — ${log}\n  ${tail}`);
  }
  if (!existsSync(APP_EXE) || !readFileSync(APP_EXE).includes(Buffer.from(DEV_IDENTIFIER))) {
    console.error(`디버그 바이너리에 ${DEV_IDENTIFIER} 가 없습니다 — 설치본 identifier 로는 띄우지 않습니다.`);
    process.exit(2);
  }
  // 빌드는 실패했지만 기존 exe 는 dev 다(dev 앱이 떠 있어 exe 가 잠긴 경우) — Rust 변경이 빠졌을 수 있다.
  if (!built) console.error("  기존 dev 바이너리로 진행합니다 — 최신 Rust 변경이 반영되지 않았을 수 있습니다.");
}

/** 원격 실행 파일 둘(net · 도우미)을 앱 exe 옆에 빌드한다 — 스위트 74 가 도는 회차에만.
 *
 *  **앱 빌드와 한 명령으로 묶지 마라**(`-p gitpervisor -p gpv-remote-bins`): 피처가 합쳐져 net exe 에 앱 쪽 TLS 백엔드가
 *  딸려 들어온다. 실패하면 멈춘다 — 옛 실행 파일로 넘어가면 74 가 지금 소스가 아닌 것을 재고 초록이 된다. */
function ensureRemoteBinaries(targetDir) {
  if (!RUNS_REMOTE_SUITE) return;
  const t0 = Date.now();
  console.log("원격 실행 파일 빌드(gpv-remote-bins · dev-tools)…");
  const r = spawnSync(CARGO, ["build", "-p", "gpv-remote-bins", "--features", "dev-tools"], {
    cwd: join(REPO, "src-tauri"),
    env: targetDir ? { ...process.env, CARGO_TARGET_DIR: targetDir } : process.env,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (r.status !== 0) {
    const log = join(tmpdir(), "gpv-shard-remote-bins-build.log");
    writeFileSync(log, `${r.stdout || ""}${r.stderr || ""}${r.error ? String(r.error) : ""}`);
    const tail = (r.stderr || "").trim().split("\n").slice(-6).join("\n  ");
    console.error(`  빌드 실패(exit ${r.status}) — ${log}\n  ${tail}\n  74 를 빼고 돌리려면 GPV_E2E_ONLY 로 좁혀라.`);
    process.exit(2);
  }
  console.log(`  완료 ${((Date.now() - t0) / 1000).toFixed(0)}s`);
}

/** prod 모드 바이너리 — `tauri build --debug --no-bundle`: 프런트를 `vite build` 로 굽고(beforeBuildCommand)
 *  custom-protocol 로 exe 에 심는다. 그래야 창이 http://tauri.localhost 에서 뜨고 security.csp 가 걸린다.
 *
 *  **빌드가 실패하면 멈춘다**(dev 모드처럼 기존 exe 로 넘어가지 않는다) — 여기서 재는 것은 "지금 트리의 번들"이라
 *  옛 번들을 품은 exe 로 초록을 내면 그게 바로 이 모드가 막으려는 가짜 초록이다. exe 가 이번에 새로 쓰였는지도 본다. */
function ensureProdBinary() {
  const t0 = Date.now();
  console.log(`prod 모드 바이너리 빌드(프로덕션 번들 + CSP · ${DEV_IDENTIFIER}) — 처음엔 10분 넘게 걸립니다…`);
  // npm·.cmd 심을 거치지 않고 CLI 진입 파일을 node 로 직접 부른다(Windows 에서 셸 없이 spawn 하려고).
  const r = spawnSync(
    process.execPath,
    [join(REPO, "node_modules", "@tauri-apps", "cli", "tauri.js"), "build", "--debug", "--no-bundle", "--config", DEV_CONF, "--features", "remote-dev-tools"],
    {
      cwd: REPO,
      // cargo 는 기본 PATH 에 없다(CLAUDE.md 「빌드」).
      env: { ...process.env, CARGO_TARGET_DIR: PROD_TARGET, PATH: `${join(homedir(), ".cargo", "bin")}${delimiter}${process.env.PATH}` },
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
    },
  );
  const log = join(tmpdir(), "gpv-shard-prod-build.log");
  writeFileSync(log, `${r.stdout || ""}${r.stderr || ""}${r.error ? String(r.error) : ""}`);
  const fresh = existsSync(PROD_EXE) && statSync(PROD_EXE).mtimeMs >= t0 - 1000;
  if (r.status !== 0 || !fresh) {
    const tail = strip(`${r.stdout || ""}${r.stderr || ""}`).trim().split("\n").slice(-8).join("\n  ");
    console.error(`  빌드 실패(exit ${r.status}${fresh ? "" : " · exe 가 새로 쓰이지 않음"}) — ${log}\n  ${tail}`);
    process.exit(2);
  }
  if (!readFileSync(PROD_EXE).includes(Buffer.from(DEV_IDENTIFIER))) {
    console.error(`prod 모드 바이너리에 ${DEV_IDENTIFIER} 가 없습니다 — 설치본 identifier 로는 띄우지 않습니다.`);
    process.exit(2);
  }
  console.log(`  완료 ${((Date.now() - t0) / 1000).toFixed(0)}s`);
}

/** pdf.js 정적 자산(`public/pdfjs/`)이 있는지 보장한다 — 없으면 `scripts/copy-pdfjs-assets.mjs` 를 돌린다.
 *
 *  그 폴더는 gitignore 대상이고 npm 의 `predev`/`prebuild` 훅이 채우는데, **이 드라이버는 vite 를
 *  `node node_modules/vite/bin/vite.js` 로 직접 띄워 훅을 건너뛴다.** 비어 있으면 vite 가 없는 자산에
 *  SPA 폴백(index.html, 735B, text/html)을 200 으로 돌려줘 PDF 스위트가 엉뚱한 얼굴로 깨진다
 *  (2026-09-18 다른 세션이 회차에서 실제로 맞았다 — 서명은 cmap·nowasm·일부러 없는 경로가 **셋 다**
 *  `{ok:true, type:"text/html", bytes:735}`). 매번 다시 복사하지는 않는다: 스크립트가 25MB 를 지우고
 *  다시 깔아서, 남의 vite 가 그 파일을 서빙하는 중이면 순간 404 를 만든다. */
function ensurePdfjsAssets() {
  const root = join(REPO, "public", "pdfjs");
  const ok = ["cmaps", "standard_fonts"].every((d) => {
    try {
      return readdirSync(join(root, d)).length > 0;
    } catch {
      return false;
    }
  }) && existsSync(join(root, "wasm", "openjpeg_nowasm_fallback.js"));
  if (ok) return;
  console.log("pdf.js 정적 자산이 비어 있습니다 — scripts/copy-pdfjs-assets.mjs 로 채웁니다…");
  const r = spawnSync(process.execPath, [join(REPO, "scripts", "copy-pdfjs-assets.mjs")], {
    cwd: REPO,
    encoding: "utf8",
  });
  if (r.status !== 0) {
    console.error(`  pdf.js 자산 복사 실패(exit ${r.status}) — PDF 스위트가 깨집니다: ${(r.stderr || "").trim()}`);
  }
}

/** 뷰어 창의 화면 코덱 WASM(`src/lib/screen-codec-wasm/`) — pdf.js 자산과 같은 이유로 predev 훅을 대신 부른다(vite 를 직접 띄우므로).
 *  스크립트가 크레이트 소스보다 새것이면 건너뛴다. 없으면 74 의 원격 화면이 gsc1 로 그려지지 않는다. prod 모드는 빌드의 prebuild 가 굽는다. */
function ensureScreenCodecWasm() {
  const r = spawnSync(process.execPath, [join(REPO, "scripts", "build-screen-codec-wasm.mjs")], {
    cwd: REPO,
    env: { ...process.env, PATH: `${join(homedir(), ".cargo", "bin")}${delimiter}${process.env.PATH}` },
    encoding: "utf8",
  });
  if (r.status !== 0) {
    console.error(`  화면 코덱 WASM 빌드 실패(exit ${r.status}) — 원격 스위트(74)가 깨집니다: ${`${r.stdout || ""}${r.stderr || ""}`.trim().split("\n").slice(-4).join(" / ")}`);
  }
}

/** **설치본(우리 debug exe 가 아닌 모든 Gitpervisor)이 응답하는지 2초마다 본다.**
 *
 *  테스트가 사용자의 설치본을 멈추게 하면 안 된다 — 사용자는 그 터미널 안에서 Claude Code 를 돌려서,
 *  설치본이 멈추면 이 회차를 돌리던 세션까지 같이 죽는다(2026-09-17 00:02 실제로 그랬다). 막힌 호출은
 *  끝내 특정하지 못했으므로(덤프 없음) **증상으로 막는다**: 메인 창에 WM_NULL 을
 *  SendMessageTimeout(1.5s, SMTO_ABORTIFHUNG)으로 보내 응답 시간을 재고, 연속으로 응답이 없거나 여유
 *  메모리가 바닥이면 샤드 앱을 전부 거두고 멈춘다. 측정은 PowerShell 한 프로세스가 계속 돈다.
 *
 *  **첫 무응답 순간 그 프로세스의 미니덤프를 뜬다**(`%TEMP%\gpv-hang-<pid>-<시각>.dmp`, 스레드 스택 포함).
 *  2026-09-17 사고는 덤프가 없어 막힌 호출을 끝내 못 찾았다 — WER LocalDumps 는 크래시만 뜨고 멈춤은
 *  안 뜬다. 두 번째 인자(프로세스 이름)는 검증용이다: 일부러 멈춘 창으로 이 경로를 실측할 때 쓴다.
 *
 *  **감시 스레드는 사용자 데스크톱(Default)에 붙인다.** 창 목록과 창 메시지는 자기 데스크톱 안에서만 통해서, 회차를
 *  `run-on-hidden-desktop.ps1` 로 감싸면 설치본 창이 하나도 안 보여 "감시 대상 0개"로 헛돌았다(2026-12-25).
 *  SetThreadDesktop 은 STA 에서 실패한다(COM 이 숨은 창을 만든다, 오류 170) — 그래서 `-MTA` 로 띄운다. */
const WATCH_PS1 = String.raw`
$ErrorActionPreference = 'SilentlyContinue'
Add-Type -AssemblyName Microsoft.VisualBasic
Add-Type -Namespace Gpv -Name W -MemberDefinition '[DllImport("user32.dll")] public static extern IntPtr SendMessageTimeout(IntPtr h, uint m, UIntPtr w, IntPtr l, uint f, uint t, out UIntPtr r);'
Add-Type -Namespace Gpv -Name D -MemberDefinition '[DllImport("dbghelp.dll", SetLastError=true)] public static extern bool MiniDumpWriteDump(IntPtr hProcess, uint pid, Microsoft.Win32.SafeHandles.SafeFileHandle hFile, uint type, IntPtr e, IntPtr u, IntPtr c);'
Add-Type -Namespace Gpv -Name K -MemberDefinition '[DllImport("user32.dll", SetLastError=true, CharSet=CharSet.Unicode)] public static extern IntPtr OpenDesktopW(string name, uint flags, bool inherit, uint access); [DllImport("user32.dll", SetLastError=true)] public static extern bool SetThreadDesktop(IntPtr desktop);'
if (-not [Gpv.K]::SetThreadDesktop([Gpv.K]::OpenDesktopW('Default', 0, $false, 0x1C7))) {
  [Console]::Out.WriteLine('desktop-error=' + [Runtime.InteropServices.Marshal]::GetLastWin32Error())
}
$ci = New-Object Microsoft.VisualBasic.Devices.ComputerInfo
$exclude = $args[0]
$name = if ($args[1]) { $args[1] } else { 'gitpervisor' }
$dumped = @{}
while ($true) {
  $avail = [math]::Round(100.0 * $ci.AvailablePhysicalMemory / $ci.TotalPhysicalMemory, 1)
  $apps = @()
  foreach ($p in (Get-Process -Name $name -ErrorAction SilentlyContinue)) {
    if ($p.Path -eq $exclude) { continue }
    $h = $p.MainWindowHandle
    if ($h -eq [IntPtr]::Zero) { continue }
    $r = [UIntPtr]::Zero
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $ok = [Gpv.W]::SendMessageTimeout($h, 0, [UIntPtr]::Zero, [IntPtr]::Zero, 2, 1500, [ref]$r)
    $ms = if ($ok -eq [IntPtr]::Zero) { -1 } else { $sw.ElapsedMilliseconds }
    $apps += "$($p.Id):$ms"
    if ($ms -eq -1 -and -not $dumped.ContainsKey($p.Id)) {
      $dumped[$p.Id] = $true
      $dmp = Join-Path $env:TEMP ('gpv-hang-{0}-{1}.dmp' -f $p.Id, (Get-Date -Format 'yyyyMMdd-HHmmss'))
      # 변수를 매번 초기화하고 try 로 감싼다 — SilentlyContinue 에서 .NET 예외는 그 문장만 건너뛰어 앞 반복의
      # 값($wrote=True)이 남는다(실측). 그러면 없는 덤프를 성공으로 보고한다.
      $fs = $null; $wrote = $false; $why = ''
      try {
        $fs = [IO.File]::Create($dmp)
        # ThreadInfo | ProcessThreadData | UnloadedModules | HandleData — 스택은 기본 포함, 힙은 뺀다(수 MB)
        $wrote = [Gpv.D]::MiniDumpWriteDump($p.Handle, [uint32]$p.Id, $fs.SafeFileHandle, 0x1124, [IntPtr]::Zero, [IntPtr]::Zero, [IntPtr]::Zero)
        if (-not $wrote) { $why = 'win32=' + [Runtime.InteropServices.Marshal]::GetLastWin32Error() }
      } catch { $why = $_.Exception.Message -replace '[\r\n|]', ' ' } finally { if ($fs) { $fs.Close() } }
      if (-not $wrote) { Remove-Item -LiteralPath $dmp -ErrorAction SilentlyContinue }
      [Console]::Out.WriteLine("dump=$($p.Id)|$wrote|$dmp|$why")
    }
  }
  [Console]::Out.WriteLine("avail=$avail apps=" + ($apps -join ','))
  [Console]::Out.Flush()
  Start-Sleep -Seconds 2
}
`;

const watchStats = { samples: 0, maxMs: 0, minAvail: 100, hung: 0, watched: new Set(), dumps: [] };

function startWatch(onAbort) {
  if (process.platform !== "win32") return;
  // 이름을 고정해 매번 덮어쓴다 — PID 를 붙이면 드라이버가 강제 종료될 때마다(exit 훅이 못 돈다) 쌓인다.
  const ps1 = join(tmpdir(), "gpv-shard-watch.ps1");
  writeFileSync(ps1, WATCH_PS1);
  watcher = spawn("powershell.exe", ["-MTA", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", ps1, APP_EXE], {
    stdio: ["ignore", "pipe", "ignore"],
    windowsHide: true,
  });
  let buf = "";
  let hungStreak = 0;
  let lowStreak = 0;
  watcher.stdout.on("data", (d) => {
    buf += d.toString("utf8");
    let nl;
    while ((nl = buf.indexOf("\n")) >= 0) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      const dump = /^dump=(\d+)\|(\w*)\|([^|]+)\|?(.*)$/.exec(line);
      if (dump) {
        if (dump[2] === "True") {
          watchStats.dumps.push(dump[3]);
          console.error(`  🧾 무응답 순간 덤프(pid ${dump[1]}): ${dump[3]}`);
        } else {
          console.error(`  ⚠ 무응답 순간 덤프 실패(pid ${dump[1]}): ${dump[4] || "사유 없음"}`);
        }
        continue;
      }
      const deskErr = /^desktop-error=(\d+)$/.exec(line);
      if (deskErr) console.error(`  ⚠ 설치본 감시가 사용자 데스크톱에 붙지 못했습니다(win32=${deskErr[1]}) — 설치본 멈춤을 못 볼 수 있습니다`);
      const m = /^avail=([\d.]+) apps=(.*)$/.exec(line);
      if (!m) continue;
      const avail = Number(m[1]);
      const apps = m[2] ? m[2].split(",").map((x) => x.split(":").map(Number)) : [];
      const hung = apps.filter(([, ms]) => ms < 0);
      watchStats.samples++;
      watchStats.minAvail = Math.min(watchStats.minAvail, avail);
      for (const [pid, ms] of apps) {
        watchStats.watched.add(pid);
        if (ms >= 0) watchStats.maxMs = Math.max(watchStats.maxMs, ms);
      }
      if (hung.length) watchStats.hung++;
      hungStreak = hung.length ? hungStreak + 1 : 0;
      lowStreak = avail < MIN_AVAIL_PCT ? lowStreak + 1 : 0;
      const pids = hung.map(([p]) => p).join(",");
      if (hungStreak === 1) console.error(`  ⚠ 설치본(pid ${pids})이 1.5초 안에 응답하지 않음`);
      if (hungStreak >= WATCH_STRIKES) onAbort(`설치본(pid ${pids})이 ${WATCH_STRIKES}회 연속 응답하지 않습니다`);
      else if (lowStreak >= WATCH_STRIKES) onAbort(`여유 메모리 ${avail}% < ${MIN_AVAIL_PCT}% 가 ${WATCH_STRIKES}회 연속입니다`);
    }
  });
}

async function main() {
  sweepStale();
  if (PROD) ensureProdBinary();
  else ensureDevBinary();
  ensureRemoteBinaries(PROD ? PROD_TARGET : null);
  startWatch((reason) => {
    console.error(`\n⛔ 회차 중단 — ${reason}. 샤드 앱·러너를 거둡니다.`);
    if (watchStats.dumps.length) console.error(`   덤프: ${watchStats.dumps.join(" ")}`);
    cleanup();
    process.exit(3);
  });

  // prod 모드는 번들을 exe 가 품고 있다 — vite 도, public/pdfjs(빌드의 prebuild 가 채웠다)도 필요 없다.
  if (!PROD) ensurePdfjsAssets();
  if (!PROD) ensureScreenCodecWasm();

  // ── vite: 이미 떠 있으면 그걸 쓰고, **우리가 안 띄웠으면 끝나도 안 끈다** ──
  if (PROD) {
    /* vite 없음 */
  } else if (await alive(VITE_URL)) {
    console.log("vite 이미 실행 중 — 그대로 씁니다(끝나도 안 끕니다)");
  } else {
    console.log("vite 기동 중…");
    // 설정 파일을 못 박는다 — 옛 vite.config.js(gitignore)가 남아 있으면 vite 가 그것을 먼저 읽어 옛 설정으로 돈다(CLAUDE.md 「빌드」).
    launch(process.execPath, [VITE_JS, "--config", "vite.config.ts", "--port", String(VITE_PORT)], {}, "vite");
    if (!(await waitFor(`vite(${VITE_PORT})`, () => alive(VITE_URL), 60, 1000))) {
      cleanup();
      process.exit(2);
    }
  }

  // ── 샤드별 앱 인스턴스 ──
  const remoteFaultFile = (dataDir) => join(dataDir, "remote-capture-fault.txt");
  const inst = [];
  for (const i of INSTANCES) {
    const port = PORT_BASE + i;
    const dataDir = mkdtempSync(join(tmpdir(), `gpv-shard${i}-`));
    dataDirs.push(dataDir);
    writeFileSync(join(dataDir, OWNER_FILE), JSON.stringify({ driver: process.pid })); // 앱 PID 는 띄운 뒤 채운다
    // UI 언어를 한국어로 못 박는다 — 한국어 문구를 기대하는 단언 249줄이 머신의 OS 언어와 무관해야 한다
    // (DOCS/i18n-design.md §5.4). 빠진 필드는 기본값으로 채워진다(Settings 는 serde(default)).
    writeFileSync(join(dataDir, "settings.json"), JSON.stringify({ settings: { uiLanguage: "ko" } }));
    console.log(`${shardName(i)}: CDP ${port} · 데이터 ${dataDir}`);
    const app = launch(
      APP_EXE,
      [],
      {
        GPV_DATA_DIR: dataDir,
        GPV_WEBVIEW_DIR: join(dataDir, "webview"),
        GPV_E2E_CDP_PORT: String(port),
        // 원격 데스크톱: 로컬 테스트 릴레이 + 가짜 도우미(화면을 잡지 않고 입력을 파일에 적는다). 수신을 켜기 전에는 아무것도 안 뜬다.
        GPV_REMOTE_E2E: "1",
        // 가짜 모니터 둘 — 74 가 둘째 모니터를 보조 화면 창(모니터 고르기 [새 창])으로 연다. 도우미가 물려받는다.
        GPV_REMOTE_FAKE_DISPLAY_COUNT: "2",
        // 화면 코덱 캡쳐 자식의 결함 주입(dev-tools 빌드의 도우미만 읽는다) — 자식이 뜰 때마다 이 파일을 읽는다. 74 가 실행마다 걸고 푼다.
        GPV_REMOTE_FAULT: `file:${remoteFaultFile(dataDir)}`,
      },
      `app${i}`,
    );
    writeFileSync(join(dataDir, OWNER_FILE), JSON.stringify({ driver: process.pid, app: app.pid }));
    inst.push({ i, port, dataDir });
  }

  for (const s of inst) {
    const ok = await waitFor(
      `${shardName(s.i)} 앱(CDP ${s.port}) 프론트 로드`,
      () => appReady(s.port),
      120,
      1000,
    );
    if (!ok) {
      // **왜 안 떴는지 그 자리에서 보여 준다** — 로그 경로만 주면 다음 사람이 또 찾아 헤맨다.
      const entry = spawned.find((x) => x.tag === `app${s.i}`);
      if (entry?.log && existsSync(entry.log)) {
        const tail = readFileSync(entry.log, "utf8").split("\n").slice(-12).join("\n");
        console.error(`  --- ${shardName(s.i)} 앱 로그 꼬리 (${entry.log}) ---\n${tail}`);
      } else {
        console.error(`  (${shardName(s.i)} 앱이 아무 출력도 남기지 않았다)`);
      }
      cleanup();
      process.exit(2);
    }
  }
  console.log(`\n앱 ${shards}개 준비 완료 — 러너 시작${PROD ? `(prod 모드 · 스위트 ${PROD_SUITES})` : ""}\n`);

  // ── 러너 N개 동시 실행 ──
  const t0 = Date.now();
  const results = await Promise.all(
    inst.map(async (s) => {
      // 스위트 74 가 디스크로 판정하는 것(가짜 도우미의 입력 기록 · host.pid)과 이 앱만의 로그(stdout — 파일 로그는 샤드·dev 앱이 같이 쓴다).
      const own = { GPV_E2E_DATA_DIR: s.dataDir, GPV_E2E_APP_LOG: join(tmpdir(), `gpv-shard-app${s.i}.log`), GPV_E2E_REMOTE_FAULT_FILE: remoteFaultFile(s.dataDir) };
      const r = await runCollect(
        process.execPath,
        [RUNNER],
        PROD
          ? // 하나만 다시 볼 때: GPV_E2E_ONLY=72 node tests/e2e/shard.mjs prod
            { ...own, GPV_E2E_ONLY: process.env.GPV_E2E_ONLY || PROD_SUITES, GPV_E2E_PORT: String(s.port) }
          : { ...own, GPV_E2E_SHARD: `${s.i}/${shards}`, GPV_E2E_PORT: String(s.port) },
      );
      const log = join(tmpdir(), `gpv-shard${s.i}-run.log`);
      writeFileSync(log, strip(r.text));
      const secs = (Date.now() - t0) / 1000;
      console.log(`  ${shardName(s.i)} 종료 (exit ${r.code}) — ${secs.toFixed(0)}s`);
      return { ...s, ...r, log, secs };
    }),
  );
  const wall = (Date.now() - t0) / 1000;

  // ── 요약 ──
  let pass = 0;
  let fail = 0;
  let skip = 0;
  let slowest = 0;
  console.log(`\n${"━".repeat(46)}`);
  for (const r of results.sort((a, b) => a.i - b.i)) {
    const t = strip(r.text);
    const m = /(\d+) pass \/ (\d+) fail \/ (\d+) skip/.exec(t);
    if (m) {
      pass += Number(m[1]);
      fail += Number(m[2]);
      skip += Number(m[3]);
      // 계획(suite-times 합)과 실제를 나란히 둔다 — 이 배수가 그 회차의 빨강을 읽는 첫 숫자다.
      const est = Number(/예상 (\d+)s/.exec(t)?.[1] || 0);
      const ratio = est && r.secs ? r.secs / est : 0;
      if (ratio > slowest) slowest = ratio;
      console.log(
        `  ${shardName(r.i)}  ${m[1]} pass / ${m[2]} fail / ${m[3]} skip` +
          (ratio ? `   계획 ${est}s → ${r.secs.toFixed(0)}s (${ratio.toFixed(1)}배)` : "") +
          `   → ${r.log}`,
      );
      // 요약은 0 fail 인데 러너가 실패로 끝났다 — 요약 밖에서 무언가 죽었다. 초록으로 세지 않는다.
      if (r.code !== 0 && Number(m[2]) === 0) {
        fail += 1;
        console.log(`      ✗ 요약은 0 fail 인데 러너 exit ${r.code} — 로그를 보라`);
      }
    } else {
      // **요약이 없으면 러너가 시작도 못 한 것이다.** 0으로 세면 "전부 통과"로 보인다.
      fail += 1;
      console.log(`  ${shardName(r.i)}  ✗ 요약 없음(exit ${r.code}) — ${r.log}`);
    }
    for (const line of t.split("\n").filter((l) => l.includes("FAIL")))
      console.log(`      ${line.trim().slice(0, 170)}`);
  }
  console.log(`${"━".repeat(46)}`);
  console.log(
    `  ${fail === 0 ? "ALL GREEN" : `${fail} FAILED`}   ${pass} pass / ${fail} fail / ${skip} skip` +
      `   벽시계 ${wall.toFixed(0)}s (${(wall / 60).toFixed(1)}분)`,
  );
  // 계획보다 크게 느린 회차의 빨강은 대개 **폴 예산이 짧아 생긴 가짜**다. 2026-09-18 회차가 그랬다:
  // 프로세스 생성이 유휴의 12배(cmd /c exit 166ms → 2071ms)로 느려져 git·LSP·프로세스를 띄우는
  // 스위트만 4~7배 늘어졌고 8개가 빨갛게 났는데, 같은 스위트를 혼자 돌리니 전부 초록이었다.
  if (fail > 0 && slowest >= 2)
    console.log(
      `  ⚠ 계획 대비 최대 ${slowest.toFixed(1)}배 느린 회차 — 실패는 먼저 ` +
        `\`GPV_E2E_ONLY=<번호> node tests/e2e/shard.mjs 1\` 로 혼자 돌려 진짜인지 가려라`,
    );
  // 이 회차가 사용자의 설치본을 얼마나 눌렀는지 — "통과했다"만큼 중요한 숫자다.
  console.log(
    watchStats.samples
      ? `  설치본 감시: 표본 ${watchStats.samples} · 감시 대상 ${watchStats.watched.size}개 · 최대 응답 ${watchStats.maxMs}ms` +
          ` · 무응답 ${watchStats.hung}회 · 최소 여유 메모리 ${watchStats.minAvail}%` +
          (watchStats.dumps.length ? `\n  무응답 덤프: ${watchStats.dumps.join(" ")}` : "") +
          "\n"
      : "  설치본 감시: 표본 없음(PowerShell 감시가 돌지 않았다)\n",
  );

  cleanup();
  process.exit(fail === 0 ? 0 : 1);
}

main().catch((e) => {
  console.error("드라이버 오류:", e);
  cleanup();
  process.exit(2);
});
