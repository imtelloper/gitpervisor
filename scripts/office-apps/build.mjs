// Sheetvisor · Wordvisor · Deckvisor 를 만든다: 오픈소스 GridCraft · WordCraft · DeckCraft 의 웹 판을 고정 커밋으로 받아 <도구>/patches 를
// 걸고 크기 우선으로 WASM 을 구워 src-tauri/office-apps/<도구>/ 에 놓는다. 배경 · 계약 · 규칙은 README.md.
//
//   node scripts/office-apps/build.mjs <sheetvisor|wordvisor|deckvisor|all> [--work <폴더>] [--src-only]
//   node scripts/office-apps/build.mjs --notices [--work <폴더>]
//
// 결과는 OS · 아키텍처와 상관없이 한 벌이다. 검사(코덱 크레이트 · 표장 문자열 · 크기 상한)에 걸리면 0 이 아닌 코드로 끝나고 아무것도
// 복사하지 않는다.
import { execFileSync, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";
import { cargoMetadata, licenceAllowed, licenceFiles, nativePackages, source } from "../figvisor-native/license-inventory.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..", "..");
const OUT_ROOT = path.join(ROOT, "src-tauri", "office-apps");
const NOTICES = path.join(HERE, "OFFICE-APPS-NOTICES.txt");
const TOOLS = ["sheetvisor", "wordvisor", "deckvisor"];
const WASM = "wasm32-unknown-unknown";

// 세 앱의 Cargo.lock 이 같은 판을 쓴다 — 명령줄 도구는 크레이트와 판이 같아야 한다(ensureBindgen 이 대조한다).
const BINDGEN_VERSION = "0.2.129";
// GitHub 릴리스 API 의 digest(2026-12-22).
const BINARYEN = {
  version: "version_134.a",
  files: {
    "win32-x64": ["x86_64-windows", "ef0abc38c2ff255e767709ee8796597bfb728f3eb5715eed9041b6398ac7ed16"],
    "linux-x64": ["x86_64-linux", "1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd"],
    "linux-arm64": ["aarch64-linux", "9dee1c7735f4aaff2a18bd62b6087147f49dff66e709de436ffa7560a208c4df"],
    "darwin-arm64": ["arm64-macos", "59b85a599916ea2956cf2cd83d7daf26911b3aa695c2102bb1daf39b818d732c"],
    "darwin-x64": ["x86_64-macos", "d79456af91d338282f04bce729445c84da569442b91fb1f0eab2c94175ed99ac"],
  },
};
// rustc 가 wasm32-unknown-unknown 에 기본으로 켜는 기능 — wasm-opt 에 알려 주지 않으면 입력을 거절한다.
const WASM_FEATURES = ["bulk-memory", "bulk-memory-opt", "call-indirect-overlong", "multivalue", "mutable-globals", "nontrapping-float-to-int", "reference-types", "sign-ext"];

const I18N_URL = "https://github.com/storytold/craft-i18n";
const CRAFT_LIBS_URL = "https://github.com/storytold/craft-libs";
const LOCALES = ["ko"]; // 영어는 원문이라 카탈로그가 없다

// CLAUDE.md 「라이선스」 — 특허가 걸린 코덱과, 하나씩 확인되지 않은 이미지 형식의 구현(figvisor-native/build.mjs 와 같은 기준).
const BANNED_CRATES = /^(craft-video|craft-audio|craft-media|craft-heif|heic-rs|rav1e|rav1d|av1-grain|dav1d.*|openh264.*|x264.*|x265.*|libde265.*|ffmpeg.*|vpx.*|libvpx.*|fdk-aac.*|symphonia.*|opus|audiopus.*|minimp3.*|craft-raw|craft-crw|craft-develop.*|craft-jxl|jxl-.*|zune-jpegxl|exr)$/;
const BANNED_FEATURES = { "craft-image-codecs": ["heif", "avif-decode", "craft-video", "exr", "jxl", "jxl-encode"], image: ["avif", "avif-native", "exr"] };
// 화면에 나오면 안 되는 업스트림 표장 · 링크. 도구마다 더할 것은 config 의 forbiddenText.
const FORBIDDEN_TEXT = ["discord.gg", "getartcraft.com", "ArtCraft Crafting Apps", "Made by the ArtCraft"];

let tag = "office-apps";
const log = (msg) => console.log(`[${tag}] ${msg}`);
const run = (cmd, args, opts = {}) => (execFileSync(cmd, args, { encoding: "utf8", maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"], ...opts }) ?? "").trim();
const git = (dir, ...args) => run("git", ["-C", dir, ...args]);
const mb = (n) => `${(n / 1048576).toFixed(2)}MB`;
const sha256 = (buf) => crypto.createHash("sha256").update(buf).digest("hex");
const readText = (f) => fs.readFileSync(f, "utf8").replace(/\r\n/g, "\n").trim();

function parseArgs(argv) {
  const opts = { tools: [], work: process.env.OFFICE_APPS_BUILD_DIR || path.resolve(ROOT, "..", "office-native-build"), srcOnly: false, notices: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--work") opts.work = path.resolve(argv[++i] ?? "");
    else if (a === "--src-only") opts.srcOnly = true;
    else if (a === "--notices") opts.notices = true;
    else if (a === "all") opts.tools = [...TOOLS];
    else if (TOOLS.includes(a)) opts.tools.push(a);
    else throw new Error(`unknown argument ${a} (usage: build.mjs <${TOOLS.join("|")}|all> [--work <dir>] [--src-only] | --notices)`);
  }
  if (!opts.tools.length && !opts.notices) throw new Error(`name a tool: ${TOOLS.join(", ")} or all`);
  return opts;
}

// rustup 이 ~/.cargo/bin 에 깔고 셸 프로필이 PATH 에 넣지 않는 개발기가 있다(CLAUDE.md 「빌드」).
function withCargoOnPath(env) {
  const bin = path.join(os.homedir(), ".cargo", "bin");
  const key = Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "PATH";
  if (fs.existsSync(bin) && !(env[key] ?? "").split(path.delimiter).includes(bin)) env[key] = `${bin}${path.delimiter}${env[key] ?? ""}`;
}

async function loadTool(name) {
  const dir = path.join(HERE, name);
  const cfg = (await import(new URL(`./${name}/config.mjs`, import.meta.url).href)).default;
  const patchesIn = (sub) => {
    const at = path.join(dir, sub);
    return fs.existsSync(at) ? fs.readdirSync(at).filter((f) => f.endsWith(".patch")).sort().map((f) => path.join(at, f)) : [];
  };
  return { ...cfg, name, dir, patches: patchesIn("patches"), libPatches: patchesIn("patches-craft-libs") };
}

// ---- 소스 ----

// git 이 쓸 트리를 버리는 인덱스로 계산한다 — 진짜 인덱스와 mtime 을 건드리지 않아야 cargo 가 재빌드하지 않는다.
function treeOf(dir, base, patches) {
  const index = path.join(os.tmpdir(), `office-apps-index-${process.pid}-${crypto.randomUUID()}`);
  const env = { ...process.env, GIT_INDEX_FILE: index };
  try {
    run("git", ["-C", dir, "read-tree", base], { env });
    if (!patches) run("git", ["-C", dir, "-c", "core.safecrlf=false", "add", "-A"], { env });
    for (const p of patches ?? []) run("git", ["-C", dir, "apply", "--cached", p], { env });
    return run("git", ["-C", dir, "write-tree"], { env });
  } finally {
    fs.rmSync(index, { force: true });
  }
}

function fetchCommit(dir, url, sha) {
  if (!fs.existsSync(path.join(dir, ".git"))) {
    log(`fetch ${url} @ ${sha} -> ${dir}`);
    fs.mkdirSync(dir, { recursive: true });
    git(dir, "init", "-q");
    git(dir, "remote", "add", "origin", url);
  }
  if (spawnSync("git", ["-C", dir, "cat-file", "-e", `${sha}^{commit}`]).status !== 0) {
    run("git", ["-C", dir, "fetch", "-q", "--depth", "1", "origin", sha], { stdio: "inherit" });
  }
}

function ensurePatched(dir, url, sha, patches) {
  fetchCommit(dir, url, sha);
  const want = treeOf(dir, sha, patches);
  // 트리로 비교한다: 패치를 로컬 커밋으로 쌓아 둔 작업 사본도 같은 내용이면 손대지 않는다.
  if (spawnSync("git", ["-C", dir, "rev-parse", "-q", "--verify", "HEAD"]).status === 0 && treeOf(dir, "HEAD", null) === want) {
    log(`${path.basename(dir)}: patches already applied (${patches.length}, tree ${want.slice(0, 12)})`);
    return dir;
  }
  if (git(dir, "status", "--porcelain")) {
    throw new Error(`${dir} has changes that are not exactly upstream + patches/; clean it by hand (git -C "${dir}" checkout -f ${sha} && git -C "${dir}" clean -fd)`);
  }
  git(dir, "checkout", "-q", "--detach", sha);
  for (const p of patches) run("git", ["-C", dir, "apply", p], { stdio: "inherit" });
  const got = treeOf(dir, "HEAD", null);
  if (got !== want) throw new Error(`${dir}: tree ${got} after applying patches, expected ${want}`);
  log(`${path.basename(dir)}: applied ${patches.length} patches (tree ${want.slice(0, 12)})`);
  return dir;
}

// 문서 읽기 · 쓰기는 craft-libs(git 의존성) 안에 있다. 거기를 고쳐야 하는 도구는 config 에 `craftLibs: "<Cargo.lock 의 커밋>"` 을 적고 패치를
// <도구>/patches-craft-libs/ 에 둔다 — 고친 사본이 <작업 폴더>/craft-libs-<도구> 에 놓이고, 앱의 패치가 Cargo.toml [patch] 로 그 폴더
// (`../craft-libs-<도구>/crates/…`)를 가리킨다.
function ensureSource(tool, work) {
  if (tool.craftLibs) ensurePatched(path.join(work, `craft-libs-${tool.name}`), CRAFT_LIBS_URL, tool.craftLibs, tool.libPatches);
  return ensurePatched(path.join(work, tool.package), tool.upstream.url, tool.upstream.sha, tool.patches);
}

// craft-i18n 사본에서 싣는 것만 추려 새 폴더에 놓는다: 한국어 카탈로그(공용 + 그 앱), config 가 허락한 사전. 표장이 든 번역 줄은 뺀다.
// <도구>/i18n/<언어>.tsv 가 있으면 앱 카탈로그 뒤에 붙인다(우리가 옮긴 문구 — 업스트림 줄이 있으면 그쪽을 지우고 우리 것을 쓴다).
function ensureI18n(tool, work) {
  if (!tool.i18nRev) return null;
  const checkout = path.join(work, "craft-i18n");
  fetchCommit(checkout, I18N_URL, tool.i18nRev);
  const out = path.join(work, `i18n-${tool.name}`);
  const show = (file) => {
    const r = spawnSync("git", ["-C", checkout, "show", `${tool.i18nRev}:${file}`], { maxBuffer: 1 << 28 });
    return r.status === 0 ? r.stdout : null;
  };
  const put = (file, bytes) => {
    const at = path.join(out, file);
    // 내용이 같으면 두고 간다 — mtime 이 바뀌면 build.rs 가 다시 돈다.
    if (fs.existsSync(at) && fs.readFileSync(at).equals(bytes)) return;
    fs.mkdirSync(path.dirname(at), { recursive: true });
    fs.writeFileSync(at, bytes);
  };
  const rowKey = (line) => line.split("\t").slice(0, 2).join("\t");
  for (const locale of LOCALES) {
    for (const file of ["common.tsv", `${tool.package}.tsv`]) {
      let text = (show(`locales/${locale}/${file}`) ?? Buffer.alloc(0)).toString("utf8").replace(/\r\n/g, "\n");
      const own = path.join(tool.dir, "i18n", `${locale}.tsv`);
      if (file !== "common.tsv" && fs.existsSync(own)) {
        const ours = readText(own);
        const mine = new Set(ours.split("\n").filter((l) => l.includes("\t")).map(rowKey));
        text = `${text.split("\n").filter((l) => !l.includes("\t") || !mine.has(rowKey(l))).join("\n").trim()}\n${ours}\n`;
      }
      put(`locales/${locale}/${file}`, Buffer.from(text.split("\n").filter((l) => !/artcraft|discord/i.test(l)).join("\n")));
    }
  }
  for (const file of tool.languageData ?? []) {
    const bytes = show(`language-data/${file}`);
    if (!bytes) throw new Error(`craft-i18n ${tool.i18nRev}: no language-data/${file}`);
    put(`language-data/${file}`, bytes);
  }
  return out;
}

// ---- 빌드 도구 ----

function ensureBindgen(work, src) {
  const lock = /name = "wasm-bindgen"\nversion = "([^"]+)"/.exec(readText(path.join(src, "Cargo.lock")))?.[1];
  if (lock !== BINDGEN_VERSION) throw new Error(`${src} uses wasm-bindgen ${lock}, this script installs ${BINDGEN_VERSION}`);
  const root = path.join(work, "tools", `wasm-bindgen-${BINDGEN_VERSION}`);
  const bin = path.join(root, "bin", `wasm-bindgen${process.platform === "win32" ? ".exe" : ""}`);
  if (!fs.existsSync(bin)) {
    log(`install wasm-bindgen-cli ${BINDGEN_VERSION}`);
    run("cargo", ["install", "wasm-bindgen-cli", "--version", BINDGEN_VERSION, "--locked", "--root", root], { stdio: "inherit" });
  }
  return bin;
}

async function ensureWasmOpt(work) {
  const entry = BINARYEN.files[`${process.platform}-${process.arch}`];
  if (!entry) throw new Error(`no pinned binaryen for ${process.platform}-${process.arch}`);
  const [asset, want] = entry;
  const root = path.join(work, "tools", `binaryen-${BINARYEN.version}`);
  const bin = path.join(root, `binaryen-${BINARYEN.version}`, "bin", `wasm-opt${process.platform === "win32" ? ".exe" : ""}`);
  if (fs.existsSync(bin)) return bin;
  const url = `https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN.version}/binaryen-${BINARYEN.version}-${asset}.tar.gz`;
  log(`download ${url}`);
  const res = await fetch(url);
  if (!res.ok) throw new Error(`${url}: HTTP ${res.status}`);
  const bytes = Buffer.from(await res.arrayBuffer());
  if (sha256(bytes) !== want) throw new Error(`${url}: sha256 ${sha256(bytes)}, expected ${want}`);
  fs.mkdirSync(root, { recursive: true });
  // 상대 경로로 푼다 — Git Bash 의 GNU tar 는 "E:\…" 를 원격 호스트로 읽는다.
  fs.writeFileSync(path.join(root, "binaryen.tar.gz"), bytes);
  run("tar", ["-xzf", "binaryen.tar.gz"], { cwd: root, stdio: "inherit" });
  fs.rmSync(path.join(root, "binaryen.tar.gz"));
  return bin;
}

// ---- 굽기 ----

function buildEnv(tool, work, i18n) {
  const env = { ...process.env };
  // 글꼴은 싣지 않는다. 변수가 없으면 형제 폴더 craft-fonts 를 찾는 빌드 스크립트가 있어 없는 경로로 덮는다.
  env.CRAFT_FONTS_DIR = path.join(work, "no-craft-fonts-here");
  delete env.CRAFT_FONTS_REQUIRED;
  delete env.CRAFT_I18N_DIR;
  delete env.CRAFT_I18N_REQUIRED;
  if (i18n) {
    env.CRAFT_I18N_DIR = i18n;
    if (tool.i18nRequired !== false) env.CRAFT_I18N_REQUIRED = "1";
  }
  Object.assign(env, {
    CARGO_PROFILE_RELEASE_OPT_LEVEL: tool.optLevel ?? "z",
    CARGO_PROFILE_RELEASE_LTO: "fat",
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "1",
    CARGO_PROFILE_RELEASE_DEBUG: "0",
    CARGO_PROFILE_RELEASE_PANIC: "abort",
    // 세 도구를 함께 구울 때 개발기를 다 차지하지 않게 한다.
    CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS || String(Math.max(2, Math.floor(os.cpus().length / 3))),
  });
  // 패닉 위치 문자열에 소스의 절대 경로(홈 폴더 = 사용자 이름)가 들어간다 — 떼어 낸다. 공백 있는 경로도 되게 구분자가 \x1f 인 변수로 넘긴다.
  const cargoHome = process.env.CARGO_HOME || path.join(os.homedir(), ".cargo");
  const remap = [[work, "/work"], [cargoHome, "/cargo"]].map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
  env.CARGO_ENCODED_RUSTFLAGS = [...remap, ...(tool.rustflags?.split(/\s+/) ?? [])].join("\x1f");
  for (const [k, v] of Object.entries(tool.env ?? {})) {
    if (v === null) delete env[k];
    else env[k] = v;
  }
  return env;
}

function checkGraph(tool, src) {
  const pkgs = nativePackages(cargoMetadata(src, WASM), `${tool.package}-web`);
  const bad = pkgs.filter((p) => BANNED_CRATES.test(p.name)).map((p) => `${p.name} ${p.version}`);
  for (const p of pkgs) for (const f of BANNED_FEATURES[p.name] ?? []) if (p.features.includes(f)) bad.push(`${p.name} feature "${f}"`);
  if (bad.length) throw new Error(`codecs or image formats we do not ship are in the graph: ${bad.join(", ")}`);
  log(`no banned codec or image format crates among ${pkgs.length} packages`);
  return pkgs;
}

// 크레이트의 inline_js(eframe 의 글자 입력 · 캔버스 크기)는 snippets/<크레이트>-<해시>/ 아래 따로 나온다. 주소에 폴더 · 해시가 들어가지 않게
// app.js 옆 snippet-<n>.js 로 펴고 import 를 고친다 — 스킴 처리기(office_app.rs)는 정해진 이름만 준다.
function flattenSnippets(stage) {
  const root = path.join(stage, "snippets");
  if (!fs.existsSync(root)) return [];
  const files = fs.readdirSync(root, { recursive: true }).map(String).filter((f) => f.endsWith(".js")).sort();
  const app = path.join(stage, "app.js");
  let js = fs.readFileSync(app, "utf8");
  // import 문만 고친다 — 같은 글자가 WASM 이 찾는 모듈 이름(imports 객체의 키)으로도 쓰인다.
  const importFrom = (from) => new RegExp(`(\\bfrom\\s*["'])${from.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(["'])`, "g");
  const flat = files.map((f, i) => {
    const from = `./snippets/${f.replace(/\\/g, "/")}`;
    const text = fs.readFileSync(path.join(root, f), "utf8");
    if (!importFrom(from).test(js) || /\bfrom\s*["']|\bimport\s*\(/.test(text)) throw new Error(`${from}: unexpected snippet shape`);
    js = js.replace(importFrom(from), `$1./snippet-${i}.js$2`);
    fs.writeFileSync(path.join(stage, `snippet-${i}.js`), text);
    return `snippet-${i}.js`;
  });
  if (/\bfrom\s*["']\.\/snippets\//.test(js)) throw new Error("app.js still imports from ./snippets/");
  fs.writeFileSync(app, js);
  return flat;
}

const count = (text, s) => text.split(s).length - 1;

function checkMarks(tool, src, files) {
  const known = tool.knownMarks ?? [];
  for (const file of files) {
    const text = fs.readFileSync(file).toString("latin1");
    for (const s of [...FORBIDDEN_TEXT, ...(tool.forbiddenText ?? [])]) if (count(text, s)) throw new Error(`${file}: "${s}" appears ${count(text, s)} time(s)`);
    const rest = known.reduce((t, re) => t.replace(re, ""), text);
    const leaks = [...new Set([...rest.matchAll(/[\s\S]{0,40}artcraft[\s\S]{0,40}/gi)].map((m) => JSON.stringify(m[0].replace(/[^\x20-\x7e]/g, "·"))))];
    if (leaks.length) throw new Error(`${file}: "artcraft" in a place config.knownMarks does not explain (${leaks.length} distinct):\n  ${leaks.slice(0, 60).join("\n  ")}`);
  }
  // 빌드한 PC 의 폴더 이름. JS · Rust 어느 쪽 표기로도 남지 않아야 한다.
  for (const file of files) {
    const text = fs.readFileSync(file).toString("latin1").toLowerCase();
    const home = os.homedir().toLowerCase();
    for (const p of [home, home.replace(/\\/g, "/"), home.replace(/\\/g, "\\\\")]) if (text.includes(p)) throw new Error(`${file}: the build machine's home folder path is in it`);
  }
  // 압축돼 들어가 위 검사가 못 보는 원본(번역 카탈로그 등).
  for (const file of tool.markSources?.(src) ?? []) {
    const line = fs.readFileSync(file, "utf8").split("\n").findIndex((l) => /artcraft/i.test(l));
    if (line >= 0) throw new Error(`${file}:${line + 1}: brand mark in an embedded source`);
  }
  log("brand check passed");
}

async function build(tool, work) {
  const src = ensureSource(tool, work);
  const i18n = ensureI18n(tool, work);
  if (tool.srcOnly) return;
  const pkgs = checkGraph(tool, src);
  const bindgen = ensureBindgen(work, src);
  const wasmOpt = await ensureWasmOpt(work);
  const bin = `${tool.package}-web`;
  const started = Date.now();
  const r = spawnSync("cargo", ["build", "--release", "--locked", "-p", bin, "--target", WASM, ...(tool.cargoArgs ?? [])], { cwd: src, env: buildEnv(tool, work, i18n), stdio: "inherit" });
  if (r.status !== 0) throw new Error(`cargo build failed (exit ${r.status ?? r.signal})`);
  log(`cargo build ${((Date.now() - started) / 60000).toFixed(1)} min`);

  const stage = path.join(work, "stage", tool.name);
  fs.rmSync(stage, { recursive: true, force: true });
  fs.mkdirSync(stage, { recursive: true });
  run(bindgen, ["--target", "web", "--no-typescript", "--remove-producers-section", "--out-dir", stage, "--out-name", "app",
    path.join(process.env.CARGO_TARGET_DIR || path.join(src, "target"), WASM, "release", `${bin}.wasm`)], { stdio: "inherit" });
  const snippets = flattenSnippets(stage);
  // 이름 구역은 wasm-opt 까지 남긴다 — 함수를 이름순으로 놓으면(같은 제네릭의 사본이 이웃한다) brotli 가 2% 더 줄인다. 끝에서 지워진다.
  const raw = path.join(stage, "app_bg.wasm");
  const small = path.join(stage, "app.wasm");
  run(wasmOpt, [...WASM_FEATURES.map((f) => `--enable-${f}`), ...(tool.wasmOptFeatures ?? []).map((f) => `--enable-${f}`), "-Oz", "--reorder-functions-by-name", "--strip-debug", "--strip-producers", raw, "-o", small], { stdio: "inherit" });
  checkMarks(tool, src, [small, path.join(stage, "app.js"), ...snippets.map((f) => path.join(stage, f))]);

  const wasm = fs.readFileSync(small);
  const js = fs.readFileSync(path.join(stage, "app.js"));
  const br = zlib.brotliCompressSync(wasm, {
    params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 11, [zlib.constants.BROTLI_PARAM_LGWIN]: 24, [zlib.constants.BROTLI_PARAM_SIZE_HINT]: wasm.length },
  });
  log(`wasm ${mb(fs.statSync(raw).size)} -> wasm-opt ${mb(wasm.length)} -> brotli ${mb(br.length)} (limit ${tool.maxCompressedMB}MB)`);
  if (br.length > tool.maxCompressedMB * 1048576) throw new Error(`app.wasm.br is ${mb(br.length)}, over the ${tool.maxCompressedMB}MB budget in ${tool.name}/config.mjs`);

  const out = path.join(OUT_ROOT, tool.name);
  fs.mkdirSync(out, { recursive: true });
  for (const f of fs.readdirSync(out)) if (/^snippet-\d+\.js$/.test(f)) fs.rmSync(path.join(out, f));
  for (const f of snippets) fs.copyFileSync(path.join(stage, f), path.join(out, f));
  fs.writeFileSync(path.join(out, "app.js"), js);
  fs.writeFileSync(path.join(out, "app.wasm.br"), br);
  fs.writeFileSync(path.join(out, "manifest.json"), `${JSON.stringify({
    tool: tool.name, app: tool.package, basedOn: `${tool.upstream.name} ${tool.upstream.version}`, commit: tool.upstream.sha,
    wasmBytes: wasm.length, wasmSha256: sha256(wasm), crates: pkgs.length,
  }, null, 2)}\n`);
  log(`staged ${out} (${mb(br.length + js.length)})`);
}

// ---- 고지 파일 ----

// 실제로 WASM 에 컴파일되는 패키지. nativePackages 는 워크스페이스 전체의 피처를 합친 상한이라 네이티브 앱만 쓰는 것이 섞인다 — 싣지 않는 것의
// 고지를 싣지 않게 `cargo tree`(이 앱 · 이 타깃의 피처로 푼다)와 겹치는 것만 남긴다.
function compiledPackages(tool, src) {
  const args = ["tree", "--locked", "-p", `${tool.package}-web`, "--target", WASM, "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}", ...(tool.cargoArgs ?? [])];
  const built = new Set(run("cargo", args, { cwd: src }).split("\n").map((l) => /^(\S+) v(\S+)/.exec(l)).filter(Boolean).map((m) => `${m[1]} ${m[2]}`));
  const pkgs = nativePackages(cargoMetadata(src, WASM), `${tool.package}-web`).filter((p) => built.has(`${p.name} ${p.version}`));
  if (pkgs.length < 50) throw new Error(`${tool.name}: only ${pkgs.length} packages matched between cargo tree and cargo metadata`);
  return pkgs;
}

const section = (title, body) => ["", "#".repeat(78), `# ${title}`, "#".repeat(78), "", body].join("\n");

function writeNotices(tools, work) {
  const byId = new Map();
  const seen = new Map();
  // 셋이 크레이트 대부분을 나눠 쓴다 — 전문은 공백 차이를 무시하고 한 번만 싣는다.
  const block = (label, text) => {
    const key = sha256(text.replace(/\s+/g, " "));
    if (seen.has(key)) return `--- ${label}: same text as ${seen.get(key)}\n`;
    seen.set(key, label);
    return `--- ${label}\n${text}\n`;
  };
  const upstream = [];
  for (const tool of tools) {
    const src = ensureSource(tool, work);
    for (const p of compiledPackages(tool, src)) {
      if (!byId.has(p.id)) byId.set(p.id, { ...p, tools: [] });
      byId.get(p.id).tools.push(tool.name);
    }
    for (const f of ["LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md"]) {
      if (fs.existsSync(path.join(src, f))) upstream.push(section(`${tool.upstream.name} — ${f}`, block(`${tool.upstream.name} ${f}`, readText(path.join(src, f)))));
    }
    for (const [title, files] of tool.noticeSections?.(src, path.join(work, "craft-i18n")) ?? []) {
      upstream.push(section(title, files.map((f) => block(`${tool.name}: ${path.basename(f)}`, readText(f))).join("\n")));
    }
  }
  const pkgs = [...byId.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
  const outside = pkgs.filter((p) => !licenceAllowed(p.license)).map((p) => `${p.name} ${p.version} (${p.license})`);
  const crates = pkgs.map((p) => [
    `${p.name} ${p.version} — ${p.license ?? "(no licence field)"} — ${source(p)}`,
    ...licenceFiles(p).map((f) => block(`${p.name} ${p.version}: ${path.basename(f)}`, readText(f))),
  ].join("\n"));
  const text = [
    "Sheetvisor, Wordvisor, Deckvisor — third-party notices",
    "",
    "These office tools, shipped inside Gitpervisor, are MODIFIED WebAssembly builds of open-source apps:",
    ...tools.map((t) => `  ${t.name} — based on ${t.upstream.name} ${t.upstream.version}, ${t.upstream.url} @ ${t.upstream.sha}`),
    "Upstream licence: MIT OR Apache-2.0; Gitpervisor uses them under the MIT licence. They are not made, endorsed or supported",
    "by the upstream authors or the ArtCraft Team, and carry none of the upstream brand marks.",
    "",
    "Changes: scripts/office-apps/<tool>/patches in the Gitpervisor source (https://github.com/imtelloper/gitpervisor).",
    ...tools.flatMap((t) => [...t.patches, ...t.libPatches].map((p) => `  ${t.name}: ${path.relative(t.dir, p).replace(/\\/g, "/")}`)),
    "",
    `Rust crates compiled in (all three together): ${pkgs.length}. Those whose licence expression is not plain MIT / Apache-2.0 / BSD /`,
    `ISC / Zlib / Unicode / CC0 / BSL-1.0 / MPL-2.0: ${outside.join("; ") || "none"}.`,
    ...upstream,
    section("Licences of every Rust crate compiled in", crates.join("\n")),
    "",
  ].join("\n");
  fs.writeFileSync(NOTICES, text);
  log(`notices ${NOTICES} (${(text.length / 1024).toFixed(0)} KiB, ${pkgs.length} crates; outside the allowlist: ${outside.length})`);
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  withCargoOnPath(process.env);
  fs.mkdirSync(opts.work, { recursive: true });
  for (const name of opts.tools) {
    tag = name;
    await build({ ...(await loadTool(name)), srcOnly: opts.srcOnly }, opts.work);
  }
  if (opts.notices) {
    tag = "office-apps";
    writeNotices(await Promise.all(TOOLS.map(loadTool)), opts.work);
  }
}

main().catch((e) => {
  console.error(`[${tag}] error: ${e.message}`);
  process.exit(1);
});
