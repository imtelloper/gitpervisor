// 화면 코덱(gsc1 · gsc2 · gsc3) 뷰어 Worker 가 WebKit 에서 설치본 CSP 아래 WASM 을 올리고 네이티브와 같은 화소를 내는지 잰다.
//
//   node tests/remote/check-screen-codec-webkit.mjs                          (macOS: safaridriver 를 띄워 Safari 로)
//   node tests/remote/check-screen-codec-webkit.mjs --driver-url http://…    (이미 떠 있는 W3C WebDriver 로 — Linux 의 WebKitWebDriver 등)
//
// 설치본의 문서 CSP(tauri.conf.json 의 app.security.csp)에는 'wasm-unsafe-eval' 이 없다. Worker(src/lib/screen-codec.worker.ts)는 같은 출처
// 파일로 만든 전용 Worker 가 문서 CSP 를 물려받지 않는다는 데 기대어 WASM 을 올린다 — WebView2(Chromium)에서는 e2e 74 prod 로 확인했지만
// macOS 의 WKWebView(WebKit)에서는 잰 적이 없다. H.264 안전망을 걷기 전에 이것을 확인하려는 검사다. 결과를 미리 정하지 않는다:
// 막히면 브라우저가 준 문구(Worker error · 실패 답 · securitypolicyviolation)를 그대로 찍는 것이 이 검사의 산출물이다.
//
// 세 조건을 따로 연 페이지로 잰다. CSP 는 HTML 응답에만 붙인다(Tauri 와 같게 — Worker · WASM · JSON 응답에는 어느 조건에서도 없다).
//   prod-csp              tauri.conf.json 의 CSP 그대로(실행 중에 읽는다)            — 전부 통과해야 한다
//   no-csp                CSP 없음(대조군: WASM · SIMD · 모듈 Worker 자체가 되는지)  — 전부 통과해야 한다
//   csp-wasm-unsafe-eval  prod-csp 의 script-src 에 'wasm-unsafe-eval' 을 더한 것      — 판정에 넣지 않고 찍기만(막힐 때 그 한 낱말로 풀리는지)
//   csp-worker-none       prod-csp 의 worker-src 를 'none' 으로 바꾼 것                  — 전부 막혀야 한다(브라우저가 이 서버의 CSP 헤더를
//                         실제로 따르고 이 검사가 막힌 것을 빨갛게 내는지 — 이것이 통과하면 위 세 줄의 "ok" 는 아무것도 말하지 않는다)
// 조건마다 SIMD 판(Worker 가 고른 것 — relaxed SIMD 를 아는 웹뷰면 그 판) · 스칼라 판으로 고정 벡터(gsc1 · gsc2 · gsc3 세 경우씩)를 진짜 Worker 메시지로
// 열고 풀어, 장마다 화면 전체의 화소 해시를 코덱 크레이트 표(bitstream_fixed_vectors.rs 의 FIXED_VECTOR_EXPECTED · VIDEO_… · LARGE_BLOCK_…)와 견준다.
//
// 못 재는 것:
//   · Safari 는 WKWebView 와 같은 WebKit 이지만 Tauri 의 tauri://localhost 사용자 정의 스킴이 아니라 http://127.0.0.1 로 연다 — 스킴 처리기가
//     응답 헤더 · 출처를 다르게 다루면 그 차이는 여기서 안 보인다.
//   · 러너의 macOS · Safari 판 하나만 잰다(지원하는 옛 macOS 판은 아니다).
//   · Worker 는 번들러 없이 TS 만 벗겨 싣는다 — vite 가 WASM URL 을 해시 붙은 자산 경로로 바꾸는 것은 재지 않는다(상대 경로는 같다).
// macOS 가 아니고 --driver-url 도 없으면 브라우저 단계를 건너뛰고, 사이트 · 서버가 세 조건에서 200 을 내고 CSP 를 HTML 에만 붙이는지만 본다.
//
// 기존 검사 check-screen-codec-native-wasm.mjs 의 표 읽기 · 장 내보내기 · 해시를 import 하지 않고 필요한 만큼만 다시 쓴다: 그 파일은 모듈
// 최상위에서 바로 대조를 돌려 import 하면 검사 전체가 실행된다.

import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createNetServer } from "node:net";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { transform } from "esbuild";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const TAURI = join(ROOT, "src-tauri");
const VECTORS_SOURCE = join(TAURI, "remote", "screen-codec", "src", "bitstream_fixed_vectors.rs");
// 기존 검사(vectors.json)와 이름을 달리한다 — 두 검사가 같이 돌아도 서로의 파일을 덮지 않게
const EXPORT_FILE = join(TAURI, "target", "gsc-fixed-vectors", "webkit-vectors.json");
const WASM_DIR = join(ROOT, "src", "lib", "screen-codec-wasm");
const WORKER_SOURCE = join(ROOT, "src", "lib", "screen-codec.worker.ts");
const PAGE_TIMEOUT_MS = 60_000;

const { values: options } = parseArgs({ options: { "driver-url": { type: "string" } } });
const driverUrlOption = options["driver-url"]?.replace(/\/+$/, "");

// ── 기대값 ──────────────────────────────────────────────────────────────────
/** bitstream_fixed_vectors.rs 의 `name` 표 — 경우마다 장들의 (길이, 비트열 해시, 복원 화소 해시). 소스를 읽는다(값을 옮겨 두면 어긋난다). */
function readExpectedTable(name) {
  const source = readFileSync(VECTORS_SOURCE, "utf8");
  const start = source.indexOf(`const ${name}:`);
  if (start < 0) throw new Error(`${VECTORS_SOURCE}: no ${name} — update this check`);
  const block = source.slice(start, source.indexOf("];\n", start));
  // 타입 `[&[(usize, u64, u64)]; 3]` 에도 `&[` 가 있다 — 값은 `= [` 뒤부터
  return block
    .slice(block.indexOf("= ["))
    .split("&[")
    .slice(1)
    .map((part) => [...part.matchAll(/\((\d+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)/g)].map(([, len, bits, pixels]) => ({ len: Number(len), bits: BigInt(bits), pixels: BigInt(pixels) })));
}

/** FNV-1a 64 — 크레이트 시험 · 기존 검사의 `fnv1a64` 와 같다. 페이지에도 이 함수 그대로(toString) 싣는다. */
function fnv1a64(bytes) {
  let hash = 0xcbf29ce484222325n;
  for (const byte of bytes) hash = ((hash ^ BigInt(byte)) * 0x100000001b3n) & 0xffffffffffffffffn;
  return hash;
}

// ── 장 내보내기 · WASM 굽기 ─────────────────────────────────────────────────
const cargo = (() => {
  const local = join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  return existsSync(local) ? local : "cargo";
})();

/** 도우미 크레이트의 ignored 시험이 고정 벡터 장을 낸다(코덱 크레이트에는 비트열을 내보내는 길이 없다). 화면 · 동영상 프로필의 같은 세 경우. */
function exportFixedVectors() {
  mkdirSync(dirname(EXPORT_FILE), { recursive: true });
  execFileSync(cargo, ["test", "--manifest-path", join(TAURI, "Cargo.toml"), "-p", "gpv-remote-agent", "--lib", "export_screen_codec_fixed_vectors", "--", "--ignored"], {
    stdio: ["ignore", "ignore", "inherit"],
    env: { ...process.env, GSC_VECTOR_EXPORT_FILE: EXPORT_FILE },
  });
  const exported = JSON.parse(readFileSync(EXPORT_FILE, "utf8"));
  const sets = [
    { set: "gsc1", cases: exported.cases, expected: readExpectedTable("FIXED_VECTOR_EXPECTED") },
    { set: "gsc2", cases: exported.videoCases ?? [], expected: readExpectedTable("VIDEO_FIXED_VECTOR_EXPECTED") },
    { set: "gsc3", cases: exported.largeBlockCases ?? [], expected: readExpectedTable("LARGE_BLOCK_FIXED_VECTOR_EXPECTED") },
  ];
  // 내보낸 장이 표의 장과 다르면 브라우저 탓으로 보이는 어긋남이 난다 — 브라우저 전에 막는다
  for (const { set, cases, expected } of sets) {
    const actual = cases.map((c) => c.frames.map((f) => `${f.hex.length / 2}:${fnv1a64(Buffer.from(f.hex, "hex")).toString(16)}`).join(" "));
    const want = expected.map((frames) => frames.map((f) => `${f.len}:${f.bits.toString(16)}`).join(" "));
    if (JSON.stringify(actual) !== JSON.stringify(want)) {
      throw new Error(`${set}: exported frames differ from ${VECTORS_SOURCE} (run check-screen-codec-native-wasm.mjs)\n  exported ${JSON.stringify(actual)}\n  table    ${JSON.stringify(want)}`);
    }
  }
  return sets;
}

// ── 조건 ────────────────────────────────────────────────────────────────────
function readProdCsp() {
  const csp = JSON.parse(readFileSync(join(TAURI, "tauri.conf.json"), "utf8")).app?.security?.csp;
  if (typeof csp !== "string") throw new Error(`src-tauri/tauri.conf.json: app.security.csp is not a string (${JSON.stringify(csp)}) — update this check`);
  return csp;
}

/** CSP 의 지시어 하나를 고친 사본. 그 지시어가 없으면 멈춘다 — 없는 지시어를 더하면 다른 것을 재게 된다. */
function withDirective(csp, name, change) {
  const directives = csp.split(";").map((d) => d.trim()).filter(Boolean);
  const at = directives.findIndex((d) => d.split(/\s+/)[0] === name);
  if (at < 0) throw new Error(`app.security.csp has no ${name} — update this check: ${csp}`);
  directives[at] = change(directives[at]);
  return directives.join("; ");
}

const prodCsp = readProdCsp();
const CONDITIONS = [
  { name: "prod-csp", csp: prodCsp, judged: true },
  { name: "no-csp", csp: null, judged: true },
  { name: "csp-wasm-unsafe-eval", csp: withDirective(prodCsp, "script-src", (d) => `${d} 'wasm-unsafe-eval'`), judged: false },
  { name: "csp-worker-none", csp: withDirective(prodCsp, "worker-src", () => "worker-src 'none'"), judged: true, mustFail: true },
];

// ── 정적 사이트 ─────────────────────────────────────────────────────────────
const PAGE_HTML = `<!doctype html>
<meta charset="utf-8">
<title>gsc webkit check</title>
<script type="module" src="./page.js"></script>
`;

// 이 Worker 전역에서 난 CSP 위반을 페이지로 넘긴다 — Worker 가 문서 CSP 를 물려받았다면 위반은 문서가 아니라 여기서 난다. 뒤의 Worker 코드는 그대로다.
const WORKER_PRELUDE = `self.addEventListener("securitypolicyviolation", (e) => self.postMessage({ kind: "__cspViolation", violatedDirective: e.violatedDirective, effectiveDirective: e.effectiveDirective, blockedURI: e.blockedURI, sourceFile: e.sourceFile, lineNumber: e.lineNumber, sample: e.sample }));\n`;

// 페이지: 뷰어(screen-codec-client.ts)와 같은 꼴로 모듈 Worker 를 만들고, 기둥마다 Worker 하나로 장을 풀어 화면 전체(0x00RRGGBB)를 다시 짠다 —
// 기존 검사의 workerScreenHashes 와 같은 짜기다(pixelOrder "rgba").
const PAGE_JS = `
const REPLY_TIMEOUT_MS = 5000;
const result = { status: "running", userAgent: navigator.userAgent, runs: [], workerEvents: [], violations: [], pageError: null };
const violationOf = (where, e) => ({ where, violatedDirective: e.violatedDirective, effectiveDirective: e.effectiveDirective, blockedURI: e.blockedURI, sourceFile: e.sourceFile, lineNumber: e.lineNumber, sample: e.sample });
document.addEventListener("securitypolicyviolation", (e) => result.violations.push(violationOf("document", e)));
const finish = (status) => {
  if (result.status !== "running") return;
  result.status = status;
  window.__gscWebkitResult = result;
};
setTimeout(() => finish("timeout"), ${PAGE_TIMEOUT_MS});

${fnv1a64.toString()}

const hexBytes = (hex) => Uint8Array.from(hex.match(/../g) ?? [], (h) => parseInt(h, 16));

function startWorker(label) {
  const worker = new Worker(new URL("./screen-codec.worker.js", import.meta.url), { type: "module" });
  const replies = [];
  let waiter = null;
  const fail = (text) => {
    result.workerEvents.push(\`\${label}: \${text}\`);
    waiter?.reject(new Error(text));
    waiter = null;
  };
  worker.onmessage = (e) => {
    if (e.data?.kind === "__cspViolation") {
      const { kind, ...violation } = e.data;
      result.violations.push({ where: \`worker \${label}\`, ...violation });
    } else if (waiter) {
      waiter.resolve(e.data);
      waiter = null;
    } else replies.push(e.data);
  };
  worker.onerror = (e) => fail(\`worker error event: message=\${JSON.stringify(e.message)} filename=\${e.filename} line=\${e.lineno}:\${e.colno}\`);
  worker.onmessageerror = (e) => fail(\`worker messageerror event: \${String(e.data)}\`);
  const ask = (data, transfer, what) => {
    worker.postMessage(data, transfer);
    if (replies.length > 0) return Promise.resolve(replies.shift());
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        waiter = null;
        reject(new Error(\`no reply within \${REPLY_TIMEOUT_MS} ms to \${what}\`));
      }, REPLY_TIMEOUT_MS);
      waiter = {
        resolve: (value) => (clearTimeout(timer), resolve(value)),
        reject: (error) => (clearTimeout(timer), reject(error)),
      };
    });
  };
  return { worker, ask };
}

async function decodeCase(vector, scalar, label) {
  const header = hexBytes(vector.streamHeader);
  // 큰 블록 프로필(GSC3)의 머리는 크기까지뿐이고 늘 기둥 하나다
  const columns = header[8] ?? 1;
  const out = { width: vector.width, height: vector.height, columns, simd: null, hashes: [], error: null };
  const picture = new Uint32Array(vector.width * vector.height);
  const workers = [];
  try {
    for (let column = 0; column < columns; column++) {
      const w = startWorker(\`\${label} column \${column}\`);
      workers.push(w);
      const opened = await w.ask({ kind: "open", runId: 1, streamHeader: header.slice().buffer, scalar, column, pixelOrder: "rgba" }, [], \`open column \${column}\`);
      if (opened.kind !== "opened") throw new Error(\`open column \${column}: \${opened.kind}\${opened.stage ? \` (stage \${opened.stage})\` : ""}: \${opened.error}\`);
      out.simd = opened.simd;
    }
    let seq = 0;
    for (const frame of vector.frames) {
      if (!frame.unchanged) {
        for (const [column, w] of workers.entries()) {
          const bytes = hexBytes(frame.hex).buffer;
          const reply = await w.ask({ kind: "frame", runId: 1, seq, tsMs: seq, bytes }, [bytes], \`frame \${seq} column \${column}\`);
          if (reply.kind !== "decoded") throw new Error(\`frame \${seq} column \${column}: \${reply.kind}\${reply.stage ? \` (stage \${reply.stage})\` : ""}: \${reply.error}\`);
          const pixels = new Uint8Array(reply.rgba);
          let at = 0;
          for (let r = 0; r < reply.rects.length; r += 4) {
            const [x, y, rw, rh] = reply.rects.subarray(r, r + 4);
            for (let row = y; row < y + rh; row++) {
              for (let col = x; col < x + rw; col++, at += 4) picture[row * vector.width + col] = (pixels[at] << 16) | (pixels[at + 1] << 8) | pixels[at + 2];
            }
          }
          if (at !== pixels.length) throw new Error(\`frame \${seq} column \${column}: rects cover \${at} bytes, pixels hold \${pixels.length}\`);
          // 뷰어처럼 다 쓴 버퍼를 돌려준다 — 다음 장이 거기에 쓴다(옛 화소가 남으면 해시가 어긋난다)
          w.worker.postMessage({ kind: "recycle", rgba: reply.rgba }, [reply.rgba]);
        }
        seq++;
      }
      out.hashes.push(fnv1a64(new Uint8Array(picture.buffer)).toString(16));
    }
  } catch (error) {
    out.error = error instanceof Error ? error.message : String(error);
  } finally {
    for (const w of workers) w.worker.terminate();
  }
  return out;
}

try {
  const vectors = await (await fetch("./vectors.json")).json();
  for (const scalar of [false, true]) {
    for (const { set, cases } of vectors.sets) {
      const run = { variant: scalar ? "scalar" : "simd", set, cases: [] };
      result.runs.push(run);
      for (const vector of cases) run.cases.push(await decodeCase(vector, scalar, \`\${run.variant}/\${set} \${vector.width}x\${vector.height}\`));
    }
  }
  finish("done");
} catch (error) {
  result.pageError = error instanceof Error ? \`\${error.name}: \${error.message}\` : String(error);
  finish("error");
}
`;

async function buildSite(sets) {
  const site = mkdtempSync(join(tmpdir(), "gsc-webkit-"));
  const { code: workerJs } = await transform(readFileSync(WORKER_SOURCE, "utf8"), { loader: "ts", format: "esm", sourcefile: "screen-codec.worker.ts" });
  writeFileSync(join(site, "index.html"), PAGE_HTML);
  writeFileSync(join(site, "page.js"), PAGE_JS);
  writeFileSync(join(site, "screen-codec.worker.js"), WORKER_PRELUDE + workerJs);
  // Worker 가 `new URL("./screen-codec-wasm/gsc-*.wasm", import.meta.url)` 로 받는다 — 소스(src/lib)에서와 같은 상대 경로
  mkdirSync(join(site, "screen-codec-wasm"));
  for (const file of ["gsc-relaxed.wasm", "gsc-simd.wasm", "gsc-scalar.wasm"]) writeFileSync(join(site, "screen-codec-wasm", file), readFileSync(join(WASM_DIR, file)));
  writeFileSync(join(site, "vectors.json"), JSON.stringify({ sets: sets.map(({ set, cases }) => ({ set, cases })) }));
  return site;
}

// 조건 이름이 경로의 첫 마디다(/prod-csp/ …) — 파일은 조건과 무관하게 같고, HTML 응답 헤더만 조건을 따른다.
const SITE_FILES = new Map([
  ["", { file: "index.html", type: "text/html; charset=utf-8" }],
  ["index.html", { file: "index.html", type: "text/html; charset=utf-8" }],
  ["page.js", { file: "page.js", type: "text/javascript; charset=utf-8" }],
  ["screen-codec.worker.js", { file: "screen-codec.worker.js", type: "text/javascript; charset=utf-8" }],
  ["screen-codec-wasm/gsc-relaxed.wasm", { file: join("screen-codec-wasm", "gsc-relaxed.wasm"), type: "application/wasm" }],
  ["screen-codec-wasm/gsc-simd.wasm", { file: join("screen-codec-wasm", "gsc-simd.wasm"), type: "application/wasm" }],
  ["screen-codec-wasm/gsc-scalar.wasm", { file: join("screen-codec-wasm", "gsc-scalar.wasm"), type: "application/wasm" }],
  ["vectors.json", { file: "vectors.json", type: "application/json" }],
]);

function serveSite(site) {
  const server = createServer((request, response) => {
    const path = new URL(request.url, "http://127.0.0.1").pathname;
    const [, conditionName, ...rest] = path.split("/");
    const condition = CONDITIONS.find((c) => c.name === conditionName);
    const entry = SITE_FILES.get(rest.join("/"));
    if (!condition || !entry) {
      response.writeHead(404).end();
      return;
    }
    const headers = { "content-type": entry.type, "cache-control": "no-store" };
    if (entry.type.startsWith("text/html") && condition.csp) headers["content-security-policy"] = condition.csp;
    response.writeHead(200, headers).end(readFileSync(join(site, entry.file)));
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

// ── 브라우저 없이: 서버가 내는 것만 ──────────────────────────────────────────
async function checkServedSite(origin) {
  let failed = 0;
  for (const condition of CONDITIONS) {
    for (const [path, entry] of SITE_FILES) {
      if (path === "index.html") continue;
      const url = `${origin}/${condition.name}/${path}`;
      const response = await fetch(url);
      await response.arrayBuffer();
      const csp = response.headers.get("content-security-policy");
      const wantCsp = entry.type.startsWith("text/html") ? condition.csp : null;
      const ok = response.status === 200 && csp === wantCsp;
      if (!ok) failed++;
      console.log(`  ${ok ? "ok  " : "FAIL"} ${condition.name}/${path} — HTTP ${response.status}, CSP ${csp === null ? "none" : JSON.stringify(csp)}${ok ? "" : `, want ${wantCsp === null ? "none" : JSON.stringify(wantCsp)}`}`);
    }
  }
  return failed;
}

// ── WebDriver(W3C) ──────────────────────────────────────────────────────────
async function webdriver(driverUrl, method, path, body) {
  const response = await fetch(`${driverUrl}${path}`, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`WebDriver ${method} ${path}: HTTP ${response.status} ${text}`);
  return JSON.parse(text).value;
}

function freePort() {
  return new Promise((resolve, reject) => {
    const probe = createNetServer().once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => resolve(port));
    });
  });
}

async function startSafariDriver() {
  const port = await freePort();
  const child = spawn("safaridriver", ["--port", String(port)], { stdio: ["ignore", "inherit", "inherit"] });
  const exited = new Promise((resolve) => child.once("exit", (code, signal) => resolve(`safaridriver exited (code ${code}, signal ${signal})`)));
  child.once("error", (error) => console.error(`safaridriver did not start: ${error.message}`));
  const driverUrl = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + 20_000;
  while (Date.now() < deadline) {
    const early = await Promise.race([exited, new Promise((resolve) => setTimeout(() => resolve(null), 250))]);
    if (early) throw new Error(early);
    try {
      if ((await webdriver(driverUrl, "GET", "/status")).ready) return { child, driverUrl };
    } catch {
      // 아직 포트를 열지 않았다 — 마감까지 다시 묻는다
    }
  }
  child.kill();
  throw new Error(`safaridriver on port ${port} was not ready within 20 s`);
}

/** 조건마다 페이지를 열고 `window.__gscWebkitResult` 가 생길 때까지 기다린다. */
async function runInBrowser(driverUrl, spawned, origin) {
  const session = await webdriver(driverUrl, "POST", "/session", { capabilities: { alwaysMatch: spawned ? { browserName: "safari" } : {} } });
  const browser = { name: session.capabilities?.browserName, version: session.capabilities?.browserVersion };
  const results = new Map();
  try {
    for (const condition of CONDITIONS) {
      const url = `${origin}/${condition.name}/`;
      console.log(`  opening ${url}`);
      await webdriver(driverUrl, "POST", `/session/${session.sessionId}/url`, { url });
      const deadline = Date.now() + PAGE_TIMEOUT_MS + 30_000;
      let result = null;
      while (result === null && Date.now() < deadline) {
        const value = await webdriver(driverUrl, "POST", `/session/${session.sessionId}/execute/sync`, { script: "return JSON.stringify(window.__gscWebkitResult ?? null);", args: [] });
        result = JSON.parse(value);
        if (result === null) await new Promise((resolve) => setTimeout(resolve, 500));
      }
      results.set(condition.name, result ?? { status: "no result (page never set window.__gscWebkitResult)", runs: [], workerEvents: [], violations: [] });
    }
  } finally {
    await webdriver(driverUrl, "DELETE", `/session/${session.sessionId}`).catch((error) => console.error(`  could not delete the WebDriver session: ${error.message}`));
  }
  return { browser, results };
}

// ── 판정 · 표 ───────────────────────────────────────────────────────────────
const CELLS = [
  ["simd", "gsc1"],
  ["simd", "gsc2"],
  ["simd", "gsc3"],
  ["scalar", "gsc1"],
  ["scalar", "gsc2"],
  ["scalar", "gsc3"],
];

/** 한 칸(판 · 프로필)의 판정과 어긋난 사유들. */
function judgeCell(result, sets, variant, set) {
  const run = result.runs.find((r) => r.variant === variant && r.set === set);
  if (!run) return { text: "not reached", ok: false, problems: [`${variant}/${set}: not reached (page status ${result.status})`] };
  const { expected } = sets.find((s) => s.set === set);
  const problems = [];
  for (const [index, frames] of expected.entries()) {
    const got = run.cases[index];
    const label = `${variant}/${set} case ${index}`;
    if (!got) problems.push(`${label}: not reached`);
    else if (got.error) problems.push(`${label} ${got.width}x${got.height}: ${got.error}`);
    else if (got.hashes.length !== frames.length || got.hashes.some((h, i) => BigInt(`0x${h}`) !== frames[i].pixels)) {
      problems.push(`${label} ${got.width}x${got.height}: browser ${got.hashes.join(" ")} / native ${frames.map((f) => f.pixels.toString(16)).join(" ")}`);
    }
  }
  const fellBack = variant === "simd" && run.cases.some((c) => c.simd === false);
  return { text: problems.length === 0 ? (fellBack ? "ok (worker fell back to scalar)" : "ok") : "FAIL", ok: problems.length === 0, problems };
}

function printReport(browser, results, sets) {
  const width = 22;
  console.log(`\n${"condition".padEnd(width)}${CELLS.map(([v, s]) => `${v}/${s}`.padEnd(14)).join("")}`);
  const verdicts = [];
  for (const condition of CONDITIONS) {
    const result = results.get(condition.name);
    const cells = CELLS.map(([variant, set]) => judgeCell(result, sets, variant, set));
    console.log(`${condition.name.padEnd(width)}${cells.map((c) => c.text.padEnd(14)).join("")}`);
    verdicts.push({ condition, result, cells });
  }
  console.log(`\nbrowser: ${browser.name ?? "?"} ${browser.version ?? "?"}`);
  console.log(`userAgent: ${[...results.values()][0]?.userAgent ?? "?"}`);
  for (const { condition, result, cells } of verdicts) {
    if (!condition.mustFail && cells.every((c) => c.ok) && result.status === "done") continue;
    console.log(`\n── ${condition.name} (page status: ${result.status}) — CSP: ${condition.csp ?? "none"}`);
    if (result.pageError) console.log(`  page error: ${result.pageError}`);
    const problems = cells.flatMap((c) => c.problems);
    const violations = (result.violations ?? []).map(
      (v) => `securitypolicyviolation (${v.where}): violatedDirective=${v.violatedDirective} effectiveDirective=${v.effectiveDirective} blockedURI=${v.blockedURI} source=${v.sourceFile}:${v.lineNumber}${v.sample ? ` sample=${JSON.stringify(v.sample)}` : ""}`,
    );
    // 막혀야 하는 조건이 예상대로 다 막혔으면 같은 줄이 경우 수만큼 되풀이된다 — 종류마다 한 줄만
    const asExpected = condition.mustFail && cells.every((c) => !c.ok);
    const lines = asExpected ? [problems[0], violations[0]].filter(Boolean) : [...problems, ...(result.workerEvents ?? []), ...violations];
    for (const line of lines) console.log(`  ${line}`);
    if (asExpected) console.log(`  (blocked as expected — ${problems.length} case(s), ${violations.length} violation report(s))`);
  }
  // 막혀야 하는 조건은 한 칸이라도 풀리면 실패다 — 브라우저가 이 서버의 CSP 를 따르지 않았거나 검사가 막힌 것을 못 본 것이다
  const failedConditions = verdicts
    .filter(({ condition, cells }) => condition.judged && (condition.mustFail ? cells.some((c) => c.ok) : !cells.every((c) => c.ok)))
    .map(({ condition }) => (condition.mustFail ? `${condition.name} (was not blocked)` : condition.name));
  console.log(failedConditions.length === 0 ? "\nPASS: prod-csp and no-csp decoded every fixed vector like the native decoder, and csp-worker-none was blocked" : `\nFAIL: ${failedConditions.join(", ")}`);
  return failedConditions.length === 0;
}

// ── 돌리기 ──────────────────────────────────────────────────────────────────
console.log(`prod CSP (src-tauri/tauri.conf.json): ${prodCsp}`);
const sets = exportFixedVectors();
execFileSync(process.execPath, [join(ROOT, "scripts", "build-screen-codec-wasm.mjs")], { stdio: "inherit" });
const site = await buildSite(sets);
const server = await serveSite(site);
const origin = `http://127.0.0.1:${server.address().port}`;
let exitCode = 1;
try {
  if (!driverUrlOption && process.platform !== "darwin") {
    console.log(`browser stage skipped (not macOS and no --driver-url) — checking what ${origin} serves`);
    const failed = await checkServedSite(origin);
    console.log(failed === 0 ? "\nsite ok (browser stage skipped)" : `\n${failed} served file(s) wrong`);
    exitCode = failed === 0 ? 0 : 1;
  } else {
    const driver = driverUrlOption ? { child: null, driverUrl: driverUrlOption } : await startSafariDriver();
    try {
      const { browser, results } = await runInBrowser(driver.driverUrl, driver.child !== null, origin);
      exitCode = printReport(browser, results, sets) ? 0 : 1;
    } finally {
      driver.child?.kill();
    }
  }
} finally {
  server.close();
  rmSync(site, { recursive: true, force: true });
}
process.exit(exitCode);
