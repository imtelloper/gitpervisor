// Figvisor(디자인 도구) 실행 파일을 만든다: 오픈소스 FigCraft 의 데스크톱 앱(apps/figcraft)을 고정 커밋으로 받아 patches/ 를
// 걸고 릴리스로 빌드해 Tauri externalBin 자리(src-tauri/binaries/figvisor-<타깃 트리플>[.exe])에 놓는다. Gitpervisor 는 그것을
// FIGCRAFT_CONFIG_DIR 과 함께 띄운다(src-tauri/src/commands/figvisor.rs).
//
// 업스트림 릴리스 바이너리를 그대로 싣지 않고 직접 빌드하는 이유:
//   1. 특허 코덱 — 업스트림 데스크톱 판은 H.264 · HEVC · AAC · AC-3 · VP8/VP9 · AV1 구현을 소스에서 컴파일해 넣고 끄는 피처가
//      없다. 우리는 그런 코덱을 소스에서 빌드해 배포하지 않는다(CLAUDE.md 「라이선스」) → 0004 가 브라우저 판처럼 다 뺀다.
//   2. 업데이터 — 업스트림 판은 시작할 때 GitHub 릴리스를 확인하고 업스트림 설치 파일로 자신을 갈아 끼운다. 우리 판을 원본
//      FigCraft 로 바꿔 버리고, figcraft:// 링크 등록은 따로 깔린 FigCraft 의 링크를 가로챈다 → 0005 가 끈다.
//   3. 표장 — 수정판은 ArtCraft 이름 · 로고를 쓸 수 없다(업스트림 docs/brand/LICENSE-brand.txt) → 0001~0003 · 0005.
//   4. 이미지 형식 — 카메라 RAW · JPEG XL · OpenEXR 은 공개된 지 20년이 안 됐거나 제조사 독점 압축이 섞여 있고, 하나씩 확인되지
//      않은 것은 싣지 않는다(CLAUDE.md 「라이선스」) → 0007 이 디코더 · 인코더를 뺀다. HEIC · AVIF · 카메라 RAW 는 0008 이 운영체제의
//      디코더로 열고, JPEG XL · OpenEXR 은 이유와 함께 거절한다.
//   5. 내장 테마 — Adwaita · Breeze 는 색값의 출처와 라이선스를 알 수 없다 → 0009 가 뺀 craft-theme 사본을 쓴다.
//
// 저장소 밖에서 빌드한다: 업스트림 작업 사본과 target 이 수십 GB 이고, 저장소 안 src-tauri/target 에 두면 Gitpervisor 빌드와
// 잠금 · 캐시가 엉킨다. 작업 폴더는 --work, 없으면 FIGVISOR_BUILD_DIR, 그것도 없으면 저장소 옆 형제 폴더 figvisor-build 다.
//
//   node scripts/figvisor-native/build.mjs [--work <폴더>]            # 이 머신의 기본 타깃
//   node scripts/figvisor-native/build.mjs [--work <폴더>] --universal  # macOS: aarch64 + x86_64 를 lipo 로 합친다
//
// 검사(코덱 크레이트 · 표장 문자열 · VCRUNTIME140)에 걸리면 0 이 아닌 코드로 끝나고 아무것도 복사하지 않는다. 끝에서 고지 파일
// scripts/figvisor-native/FIGVISOR-NOTICES.txt 를 다시 만든다(커밋 대상 — Gitpervisor 의 THIRD_PARTY_NOTICES 가 잇는다).
import { execFileSync, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { cargoMetadata, licenceAllowed, licenceFiles, nativePackages, source, unionPackages } from "./license-inventory.mjs";

const UPSTREAM = { url: "https://github.com/storytold/figcraft", sha: "8484515ecdaaeb1da86e4a452cad52b4d9bd5857", version: "0.21.0" }; // = v0.21.0
const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..", "..");
const OUT_DIR = path.join(ROOT, "src-tauri", "binaries");
const NOTICES = path.join(HERE, "FIGVISOR-NOTICES.txt");
const PATCHES = fs.readdirSync(path.join(HERE, "patches")).filter((f) => f.endsWith(".patch")).sort().map((f) => path.join(HERE, "patches", f));

// 특허가 걸린 코덱을 구현하는 크레이트. 앞의 다섯은 업스트림 그래프에 실제로 있던 것(0004 가 뺐다), 나머지는 다음 판에서 다른
// 이름으로 들어와도 잡으려는 흔한 이름들이다.
const CODEC_CRATES = /^(craft-video|craft-audio|craft-media|craft-heif|heic-rs|rav1e|rav1d|dav1d.*|openh264.*|x264.*|x265.*|libde265.*|ffmpeg.*|vpx.*|libvpx.*|fdk-aac.*|symphonia.*|opus|audiopus.*|minimp3.*)$/;
// craft-image-codecs 는 남지만 이 피처는 HEVC(HEIF) · AV1(AVIF) 디코더를 끌어온다.
const CODEC_FEATURES = { "craft-image-codecs": ["heif", "avif-decode", "craft-video"] };
// 0007 이 뺀 이미지 형식의 구현. 카메라 RAW(craft-raw · craft-crw · craft-develop*), JPEG XL(jxl-oxide 와 jxl-* 하위 크레이트 ·
// craft-jxl · zune-jpegxl), OpenEXR(exr). craft-image-codecs 기본 피처를 통째로 다시 켜면 exr · jxl-encode 가 되살아나므로
// 피처도 본다.
const IMAGE_FORMAT_CRATES = /^(craft-raw|craft-crw|craft-develop.*|craft-jxl|jxl-.*|zune-jpegxl|exr)$/;
const IMAGE_FORMAT_FEATURES = { "craft-image-codecs": ["exr", "jxl", "jxl-encode"] };

// 실행 파일에 있으면 안 되는 문자열(UTF-8 · UTF-16LE 둘 다 본다): 0001 이 About 에서 뺀 링크 · 문장과 업스트림 공유 서버(빈
// FIGCRAFT_DEFAULT_SERVER 가 먹었는지). 그리고 0009 가 뺀 테마의 id — 맨 "Adwaita" · "Breeze" 는 Linux 판의 창 단추 모양 · 데스크톱
// 감지 코드에 남을 수 있어 넣지 않는다.
const FORBIDDEN = ["discord.gg", "collab.craftapps.dev", "ArtCraft Crafting Apps", "Made by the ArtCraft", "craft.adwaita", "craft.breeze"];
// 그 밖의 "artcraft" 중 출처를 아는 것 — 전부 craft-libs 코드 안에 있다(craft-theme 은 0009 의 vendor 사본, 나머지는 고치지 않는
// git 의존성). 빼려면 craft-libs 를 포크해야 한다.
// 출처 · 화면에 나오는 조건은 LICENSES.md 「남은 원본 이름」.
// 문장은 바이트 그대로 적는다(UTF-8 을 latin1 로 읽은 모양 — 아래 checkMarks 가 실행 파일을 그렇게 읽는다). 넓은 패턴으로 두면 같은
// 구절이 든 새 문장까지 통과한다.
const exact = (s) => new RegExp(Buffer.from(s, "utf8").toString("latin1").replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g");
const KNOWN_ARTCRAFT = [
  /"name":\s*"ArtCraft"/g, // 기본 테마 themes/artcraft.json — FigCraft 에는 테마 고르는 화면이 없다
  /craft\.artcraft/g, // 같은 테마의 id
  /artcraft(?=\{\s*"schema": "craft-design-theme")/g, // 같은 테마의 파일 키
  /craft\.ar[\s\S]{1,4}artcraft/g, // 같은 id 를 x86_64 기계어 즉치값 두 개로 비교하는 코드
  // automation 의 에이전트 안내 둘(스위트 AI-MCP 플래그가 있을 때만 보인다, agents/words.rs)과 control 의 로그 문장 둘
  exact("while ArtCraft Launcher › Settings › AI agents › Let AI agents use Craft apps is on."),
  exact("Off: turn on AI agents in ArtCraft Launcher › Settings › AI agents."),
  exact("ArtCraft Launcher: agents "),
  exact("couldn't watch the ArtCraft Launcher's agents switch, so agents stay off: "),
  /artcraft-launche/g, // craft-update 런처 카탈로그 이름 "artcraft-launcher"(16바이트로 잘린 사본도 있다) — 업데이터를 끈 판에서는 불리지 않는다
  /https:\/\/getartcraft\.com\/launcher-catalog\.toml/g, // 같은 카탈로그 주소
  /ARTCRAFT_LAUNCHER_PRETEND_VERSION/g, // craft-update 개발용 환경변수 이름
  /Documents\/ArtCraft\/Agents/g, // MCP 도구 설명의 에이전트 기본 폴더
];
// 남은 것 중 폴더 이름 같은 맨 상수 "ArtCraft"(%LOCALAPPDATA%\ArtCraft\flags.toml · Documents\ArtCraft\Agents …)는 rustc 가 이웃
// 상수와 구분자 없이 붙여 둔다. 앞에 공백이 있거나 뒤에 공백 · 문장부호가 오면 화면 문장의 일부일 수 있으므로 실패시킨다
// (\u00e2 는 ’ › … 같은 UTF-8 문장부호의 첫 바이트를 latin1 로 읽은 것).
const BARE_ARTCRAFT = /(?<! )ArtCraft(?![ .,:;!?'")\]\u2019\u00e2])/g;

const log = (msg) => console.log(`[figvisor] ${msg}`);
const run = (cmd, args, opts = {}) => (execFileSync(cmd, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], ...opts }) ?? "").trim();
const git = (dir, ...args) => run("git", ["-C", dir, ...args]);
const hostTriple = () => /host: (\S+)/.exec(run("rustc", ["-vV"]))[1];
const exe = (triple) => (triple.includes("windows") ? ".exe" : "");

function parseArgs(argv) {
  const opts = { work: process.env.FIGVISOR_BUILD_DIR || path.resolve(ROOT, "..", "figvisor-build"), universal: false };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--work") opts.work = path.resolve(argv[++i] ?? "");
    else if (argv[i] === "--universal") opts.universal = true;
    else throw new Error(`unknown argument ${argv[i]} (usage: build.mjs [--work <dir>] [--universal])`);
  }
  return opts;
}

// rustup 이 ~/.cargo/bin 에 깔고 셸 프로필이 PATH 에 넣지 않는 개발기가 있다(CLAUDE.md 「빌드」).
function withCargoOnPath(env) {
  const bin = path.join(os.homedir(), ".cargo", "bin");
  const key = Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "PATH";
  if (fs.existsSync(bin) && !(env[key] ?? "").split(path.delimiter).includes(bin)) env[key] = `${bin}${path.delimiter}${env[key] ?? ""}`;
  return env;
}

// git 이 쓸 트리를 버리는 인덱스로 계산한다 — 진짜 인덱스와 파일 mtime 을 건드리지 않아야 cargo 가 재빌드하지 않는다.
// patches 가 있으면 base 에 패치를 건 트리, 없으면 작업 사본 그대로의 트리.
function treeOf(dir, base, patches) {
  const index = path.join(os.tmpdir(), `figvisor-index-${process.pid}-${crypto.randomUUID()}`);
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

function ensureSource(dir) {
  if (!fs.existsSync(path.join(dir, ".git"))) {
    log(`fetch ${UPSTREAM.url} @ ${UPSTREAM.sha} -> ${dir}`);
    fs.mkdirSync(dir, { recursive: true });
    git(dir, "init", "-q");
    git(dir, "remote", "add", "origin", UPSTREAM.url);
  }
  if (spawnSync("git", ["-C", dir, "cat-file", "-e", `${UPSTREAM.sha}^{commit}`]).status !== 0) {
    run("git", ["-C", dir, "fetch", "-q", "--depth", "1", "origin", UPSTREAM.sha], { stdio: "inherit" });
  }
  const want = treeOf(dir, UPSTREAM.sha, PATCHES);
  // 트리로 비교한다: 패치를 로컬 커밋으로 쌓아 둔 작업 사본도(HEAD ≠ 업스트림 SHA) 같은 내용이면 손대지 않는다.
  if (spawnSync("git", ["-C", dir, "rev-parse", "-q", "--verify", "HEAD"]).status === 0 && treeOf(dir, "HEAD", null) === want) {
    log(`patches already applied (${PATCHES.length}, tree ${want.slice(0, 12)})`);
    return;
  }
  // 지난 패치를 걸어 둔 채 patches/ 가 바뀐 경우도 여기 걸린다. 패치가 만든 새 파일이 남으면 다시 걸 때 "already exists" 로
  // 실패하므로 untracked 도 본다(ignored 인 target/ 은 빠진다).
  if (git(dir, "status", "--porcelain")) {
    throw new Error(`${dir} has changes that are not exactly upstream + patches/; clean it by hand (git -C "${dir}" checkout -f ${UPSTREAM.sha} && git -C "${dir}" clean -fd)`);
  }
  git(dir, "checkout", "-q", "--detach", UPSTREAM.sha);
  log(`apply ${PATCHES.map((p) => path.basename(p)).join(", ")}`);
  for (const p of PATCHES) run("git", ["-C", dir, "apply", p], { stdio: "inherit" });
  const got = treeOf(dir, "HEAD", null);
  if (got !== want) throw new Error(`${dir}: tree ${got} after applying patches, expected ${want}`);
}

function buildEnv(work, src, triple) {
  const env = { ...process.env };
  // 글꼴 입력 없이 빌드한다(네이티브 판은 시스템 글꼴을 쓴다). 변수가 없으면 빌드 스크립트가 형제 폴더 craft-fonts 를 찾으므로
  // 없는 경로로 덮는다. CJK · 웹 글꼴 · 스크립트 내장 스위치는 웹 판 것이라 남아 있으면 지운다.
  env.CRAFT_FONTS_DIR = path.join(work, "no-craft-fonts-here");
  for (const k of ["FIGCRAFT_EMBED_CJK", "FIGCRAFT_WEB_FONTS", "CRAFT_FONTS_REQUIRED", "FIGCRAFT_EMBED_SCRIPTS"]) delete env[k];
  env.FIGCRAFT_BUILD_CHANNEL = "stable";
  // 비어 있되 **정의돼 있어야** 한다: option_env! 가 None 이면 업스트림 공개 공유 서버가 기본값이 된다
  // (crates/engine/src/sharing/live/types.rs). PowerShell 의 $env:X="" 는 변수를 지워 버리므로 여기서 정한다.
  env.FIGCRAFT_DEFAULT_SERVER = "";
  env.FIGCRAFT_BUILD_SHA = UPSTREAM.sha;
  env.FIGCRAFT_BUILD_DATE = git(src, "log", "-1", "--format=%cs", UPSTREAM.sha);
  if (triple.endsWith("-windows-msvc")) {
    // rc.exe 가 없으면 아이콘 · VERSIONINFO 없이 조용히 빌드되는 것을 막는다(apps/figcraft/build.rs).
    env.FIGCRAFT_REQUIRE_WINRES = "1";
    // C 런타임을 exe 에 정적으로 묶는다 — 기본 빌드는 Windows 에 없는 VCRUNTIME140.dll 을 요구한다(stage-remote-bins.mjs 와
    // 같은 이유). RUSTFLAGS 가 있으면 이것을 덮으므로 아래 assertNoVcRuntimeImport 가 따로 잡는다.
    env[`CARGO_TARGET_${triple.toUpperCase().replace(/-/g, "_")}_RUSTFLAGS`] = "-C target-feature=+crt-static";
  } else {
    // 심볼 표를 뺀다 — v0.29.0 의 Linux 실행 파일 157MB 중 35MB, macOS 는 아키텍처마다 27MB 가 심볼 표였다. 잃는 것은 패닉
    // 백트레이스의 함수 이름뿐이고 Figvisor 는 백트레이스를 쓰지 않는다. Windows 는 심볼이 PDB 로 따로 나가므로 그대로 둔다.
    env.CARGO_PROFILE_RELEASE_STRIP = "symbols";
  }
  return env;
}

function build(work, src, triple) {
  const started = Date.now();
  const r = spawnSync("cargo", ["build", "--release", "--locked", "-p", "figcraft", "--target", triple], { cwd: src, env: buildEnv(work, src, triple), stdio: "inherit" });
  if (r.status !== 0) throw new Error(`cargo build for ${triple} failed (exit ${r.status ?? r.signal})`);
  log(`${triple}: cargo build ${((Date.now() - started) / 60000).toFixed(1)} min`);
  return path.join(process.env.CARGO_TARGET_DIR || path.join(src, "target"), triple, "release", `figcraft${exe(triple)}`);
}

function checkCodecs(src, triple) {
  const pkgs = nativePackages(cargoMetadata(src, triple));
  const bad = pkgs.filter((p) => CODEC_CRATES.test(p.name)).map((p) => `${p.name} ${p.version}`);
  for (const p of pkgs) for (const f of CODEC_FEATURES[p.name] ?? []) if (p.features.includes(f)) bad.push(`${p.name} feature "${f}"`);
  if (bad.length) throw new Error(`${triple}: patent-encumbered codecs in the graph: ${bad.join(", ")}`);
  const formats = pkgs.filter((p) => IMAGE_FORMAT_CRATES.test(p.name)).map((p) => `${p.name} ${p.version}`);
  for (const p of pkgs) for (const f of IMAGE_FORMAT_FEATURES[p.name] ?? []) if (p.features.includes(f)) formats.push(`${p.name} feature "${f}"`);
  if (formats.length) throw new Error(`${triple}: image formats patch 0007 leaves out are back in the graph: ${formats.join(", ")}`);
  log(`${triple}: no codec or left-out image format crates among ${pkgs.length} packages`);
}

const count = (text, s) => text.split(s).length - 1;

// strict 는 Windows 만이다. 허용 목록(KNOWN_ARTCRAFT · BARE_ARTCRAFT)은 Windows x64 실행 파일의 문자열 배치를 보고 만든 것인데,
// 다른 링커는 craft-libs 상수를 다른 이웃 옆에 놓고(8바이트 상수 풀 · 구분자 없는 이웃 문자열) OS 전용 코드의 문장도 다르다
// (2026-12-18 첫 CI: Linux · macOS 셋 다 빌드는 됐고 여기서만 멈췄다). 그 타깃들은 남은 것을 로그에 적기만 한다 — 금지 문자열과
// 번역 카탈로그 검사는 모든 타깃에서 실패시키고, 우리 패치가 새로 흘린 이름은 같은 소스를 쓰는 Windows 검사가 잡는다.
function checkMarks(file, strict) {
  const buf = fs.readFileSync(file);
  // UTF-16 문자열(VERSIONINFO · Win32 API 인자)은 짝수 · 홀수 오프셋 어디서든 시작할 수 있다.
  const texts = { utf8: buf.toString("latin1"), utf16: buf.toString("utf16le") + buf.subarray(1).toString("utf16le") };
  const remnants = {};
  for (const [enc, text] of Object.entries(texts)) {
    for (const s of FORBIDDEN) if (count(text, s)) throw new Error(`${file}: "${s}" appears ${count(text, s)} time(s) (${enc})`);
    const known = KNOWN_ARTCRAFT.reduce((t, re) => t.replace(re, ""), text);
    const rest = known.replace(BARE_ARTCRAFT, "");
    const leaks = [...new Set([...rest.matchAll(/[\s\S]{0,40}artcraft[\s\S]{0,40}/gi)].map((m) => JSON.stringify(m[0].replace(/[^\x20-\x7e]/g, "·"))))];
    if (leaks.length) {
      const where = `${file}: "artcraft" in a place no known craft-libs string explains (${enc}, ${leaks.length} distinct):\n  ${leaks.slice(0, 80).join("\n  ")}`;
      if (strict) throw new Error(where);
      log(`not curated for this target, listed only — ${where}`);
    }
    remnants[enc] = [...KNOWN_ARTCRAFT.map((re) => (text.match(re) ?? []).length), (known.match(BARE_ARTCRAFT) ?? []).length].join(",");
  }
  log(`brand check passed; known craft-libs remnants per pattern (+ bare constants last): ${JSON.stringify(remnants)}`);
}

// UI 번역 카탈로그는 Brotli 로 압축돼 실행 파일에 들어가므로(crates/ui-egui/build.rs) checkMarks 가 못 본다 → 패치를 건 소스에서 본다.
function checkSourceMarks(src) {
  const dir = path.join(src, "crates", "ui-egui", "locales");
  const hits = [];
  for (const f of fs.readdirSync(dir).filter((f) => f.endsWith(".toml")).sort()) {
    fs.readFileSync(path.join(dir, f), "utf8").split("\n").forEach((line, i) => {
      if (/artcraft/i.test(line) || FORBIDDEN.some((s) => line.includes(s))) hits.push(`${f}:${i + 1}: ${line.trim().slice(0, 120)}`);
    });
  }
  if (hits.length) throw new Error(`brand marks in the UI catalogs:\n  ${hits.join("\n  ")}`);
  log("UI catalogs carry no brand marks");
}

// 임포트할 DLL 이름은 exe 안에 ASCII 로 들어 있다(stage-remote-bins.mjs 와 같은 검사).
function assertNoVcRuntimeImport(file) {
  if (fs.readFileSync(file).toString("latin1").toUpperCase().includes("VCRUNTIME140")) {
    throw new Error(`${file} imports VCRUNTIME140.dll — it will not start on a Windows without the VC++ redistributable`);
  }
}

function verify(src, triple, file) {
  checkCodecs(src, triple);
  checkMarks(file, triple.endsWith("-windows-msvc"));
  if (triple.endsWith("-windows-msvc")) assertNoVcRuntimeImport(file);
}

// ---- 고지 파일 ----

const readText = (f) => fs.readFileSync(f, "utf8").replace(/\r\n/g, "\n").trim();

function crateLicencesText(pkgs) {
  const seen = new Map();
  const parts = [];
  for (const p of pkgs) {
    parts.push("=".repeat(78), `${p.name} ${p.version} — ${p.license ?? "(no licence field)"} — ${source(p)}`, "=".repeat(78));
    const files = licenceFiles(p);
    if (!files.length) parts.push("(the package carries no licence file; its licence is the SPDX expression above)", "");
    for (const f of files) {
      const text = readText(f);
      // 같은 전문(공백 차이만 있는 것 포함)은 한 번만 싣고 가리킨다.
      const key = crypto.createHash("sha256").update(text.replace(/\s+/g, " ")).digest("hex");
      if (seen.has(key)) parts.push(`--- ${path.basename(f)}: same text as ${seen.get(key)}`);
      else { seen.set(key, `${p.name} ${p.version}: ${path.basename(f)}`); parts.push(`--- ${path.basename(f)}`, text); }
      parts.push("");
    }
  }
  return parts.join("\n");
}

const EGUI_FONTS = [
  ["Ubuntu-Light", "UFL.txt", "Ubuntu Light (egui default UI face) — Ubuntu Font Licence 1.0"],
  ["Hack-Regular", "Hack-Regular.txt", "Hack Regular (egui default monospace) — MIT + Bitstream Vera License"],
  ["NotoEmoji-Regular", "OFL.txt", "Noto Emoji Regular (egui monochrome emoji) — SIL Open Font License 1.1"],
  ["emoji-icon-font", "emoji-icon-font-mit-license.txt", "emoji-icon-font (egui icon glyphs) — MIT"],
  ["egui-icons", "egui-icons.txt", "egui-icons (subset of emoji-icon-font) — MIT"],
];

function writeNotices(src) {
  const pkgs = unionPackages(src);
  const fontsPkg = pkgs.find((p) => p.name === "epaint_default_fonts");
  if (!fontsPkg) throw new Error("epaint_default_fonts is not in the graph; update EGUI_FONTS");
  const fontDir = path.join(path.dirname(fontsPkg.manifest_path), "fonts");
  // craft-ui-contract 의 build.rs 는 CRAFT_FONTS_DIR 과 상관없이 Inter 두 굵기를, icons/icons.toml 은 아이콘 세트 SVG 를 싣는다.
  // 크레이트 라이선스(MIT OR Apache-2.0)와 따로 저작권 표기 · 전문이 필요하다.
  const uiContract = pkgs.find((p) => p.name === "craft-ui-contract");
  if (!uiContract) throw new Error("craft-ui-contract is not in the graph; update the Inter / icon notices");
  const ucDir = path.dirname(uiContract.manifest_path);
  const craftLibs = path.resolve(ucDir, "..", "..");
  const iconSets = fs.readdirSync(path.join(ucDir, "icons")).filter((d) => fs.existsSync(path.join(ucDir, "icons", d, "LICENSE"))).sort();
  const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))
    .flatMap((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]));
  const fileBlock = (root, f) => `--- ${path.relative(root, f).replace(/\\/g, "/")}\n${readText(f)}\n`;
  const patchList = PATCHES.map((p) => {
    const text = fs.readFileSync(p, "utf8");
    const title = text.split("\n")[0].replace(/^Figvisor patch \d+ — /, "");
    const files = [...new Set([...text.matchAll(/^diff --git a\/(\S+) /gm)].map((m) => m[1]))];
    return `  ${path.basename(p)} — ${title}\n${files.map((f) => `      ${f}`).join("\n")}`;
  }).join("\n");
  const outside = pkgs.filter((p) => !licenceAllowed(p.license)).map((p) => `${p.name} ${p.version} (${p.license})`);
  const section = (title, body) => ["", "#".repeat(78), `# ${title}`, "#".repeat(78), "", body].join("\n");
  const text = [
    `Figvisor — third-party notices`,
    "",
    `Figvisor is a MODIFIED build of the FigCraft ${UPSTREAM.version} desktop app (apps/figcraft)`,
    `  source:  ${UPSTREAM.url}`,
    `  commit:  ${UPSTREAM.sha}`,
    "  licence: MIT OR Apache-2.0 (upstream LICENSE-MIT, LICENSE-APACHE and NOTICE below, unchanged)",
    "It is built and shipped by Gitpervisor (https://gitpervisor.aickyway.com), which uses it under the MIT",
    "licence. It is not made, endorsed or supported by the FigCraft authors or the ArtCraft Team, and it",
    "carries none of the upstream brand marks (docs/brand/LICENSE-brand.txt upstream).",
    "",
    "Changes: the patches below, applied in order to the commit above (full text in the Gitpervisor",
    "source, scripts/figvisor-native/patches/). Everything else is the upstream code, unmodified.",
    patchList,
    "",
    "Build settings: no craft-fonts input (system fonts), no default sharing server, no updater, no",
    "video or audio codecs (H.264 / HEVC / AAC / AC-3 / VP8 / VP9 / AV1 video / MP3 / Opus / Vorbis / FLAC),",
    "no HEIF / AVIF, OpenEXR, JPEG XL or camera raw decoders. WebP still images are decoded (image-webp).",
    "HEIC, AVIF and camera raw photos are opened by the operating system's own decoders (Windows Imaging",
    "Component, ImageIO), and HEIC and AVIF photos those can't open by the user's own FFmpeg, which is not",
    "included; none is compiled in.",
    "",
    "Fonts compiled in: egui's defaults (Ubuntu Light, Hack, Noto Emoji, emoji-icon-font, egui-icons) and Inter",
    "(SIL Open Font License 1.1). Interface icons: Lucide (ISC), Phosphor (MIT), Tabler (MIT), IBM Carbon",
    "(Apache-2.0). Their copyright lines and licence texts are below.",
    "",
    "This software is based in part on the work of the Independent JPEG Group (jpeg-encoder crate, IJG licence).",
    "",
    `Rust crates compiled in (union of the Windows, Linux and macOS builds): ${pkgs.length}. Those whose licence`,
    `expression is not plain MIT / Apache-2.0 / BSD / ISC / Zlib / Unicode / CC0 / BSL-1.0 / MPL-2.0: ${outside.join("; ")}.`,
    section("FigCraft — LICENSE-MIT", readText(path.join(src, "LICENSE-MIT"))),
    section("FigCraft — LICENSE-APACHE", readText(path.join(src, "LICENSE-APACHE"))),
    section("FigCraft — NOTICE", readText(path.join(src, "NOTICE"))),
    section("FigCraft — ATTRIBUTION.md", readText(path.join(src, "ATTRIBUTION.md"))),
    section(`egui default fonts (epaint_default_fonts ${fontsPkg.version}, ${source(fontsPkg)}, unmodified)`,
      EGUI_FONTS.map(([, file, label]) => `--- ${label} (${file})\n${readText(path.join(fontDir, file))}\n`).join("\n")),
    section(`Inter (interface font, Regular and SemiBold, subset) and interface icons — craft-ui-contract ${uiContract.version}, ${source(uiContract)}, unmodified`,
      [path.join(ucDir, "fonts", "inter", "OFL.txt"), ...iconSets.map((s) => path.join(ucDir, "icons", s, "LICENSE")), path.join(ucDir, "icons", "ATTRIBUTION.md")]
        .map((f) => fileBlock(ucDir, f)).join("\n")),
    section(`craft-libs ${source(uiContract)} — ATTRIBUTION.md and licenses/ (the per-file list and licence texts its NOTICE points to)`,
      [path.join(craftLibs, "ATTRIBUTION.md"), ...walk(path.join(craftLibs, "licenses"))].map((f) => fileBlock(craftLibs, f)).join("\n")),
    section("Licences of every Rust crate compiled in", crateLicencesText(pkgs)),
    "",
  ].join("\n");
  fs.writeFileSync(NOTICES, text);
  log(`notices ${NOTICES} (${(text.length / 1024).toFixed(0)} KiB, ${pkgs.length} crates)`);
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  withCargoOnPath(process.env); // rustc -vV · cargo metadata · cargo build 모두 이 PATH 로 찾는다
  const src = path.join(opts.work, "figcraft");
  log(`work ${opts.work}`);
  ensureSource(src);
  checkSourceMarks(src);
  fs.mkdirSync(OUT_DIR, { recursive: true });
  if (opts.universal) {
    const triples = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
    const files = triples.map((t) => build(opts.work, src, t));
    triples.forEach((t, i) => verify(src, t, files[i]));
    // universal 빌드도 tauri-build 가 아키텍처마다 figvisor-<그 트리플> 을 찾는다 — 합친 것만 두면 "resource path …
    // doesn't exist" 로 멈춘다(stage-remote-bins.mjs, v0.18.0 첫 CI). 셋 다 둔다.
    triples.forEach((t, i) => fs.copyFileSync(files[i], path.join(OUT_DIR, `figvisor-${t}`)));
    const out = path.join(OUT_DIR, "figvisor-universal-apple-darwin");
    run("lipo", ["-create", "-output", out, ...files], { stdio: "inherit" });
    log(`staged ${out} (${run("lipo", ["-archs", out])})`);
  } else {
    const triple = hostTriple();
    const file = build(opts.work, src, triple);
    verify(src, triple, file);
    const out = path.join(OUT_DIR, `figvisor-${triple}${exe(triple)}`);
    fs.copyFileSync(file, out);
    log(`staged ${out} (${fs.statSync(out).size} bytes)`);
  }
  writeNotices(src);
}

try {
  main();
} catch (e) {
  console.error(`[figvisor] error: ${e.message}`);
  process.exit(1);
}
