// 설치본에 함께 싣는 별도 창 편집기(오픈소스 데스크톱 앱의 수정판) 실행 파일을 만드는 공용 부분: 업스트림을 고정 커밋으로 받아
// patches/ 를 번호순으로 걸고, 릴리스로 빌드하고, 검사한 뒤 Tauri externalBin 자리(src-tauri/binaries/<이름>-<타깃 트리플>[.exe])에
// 놓고 고지 파일을 만든다. 편집기마다 다른 것(업스트림 · 빌드 환경변수 · 금지 크레이트 · 고지 머리말)은 scripts/<이름>-native/build.mjs 가
// `editor` 객체로 넘긴다. Figvisor 는 이 모듈이 생기기 전의 자기 build.mjs 를 그대로 쓴다 — 그 파일이 CI 캐시 키라, 옮기는 것은
// 어차피 다시 빌드하는 다음 업스트림 판 올리기 때 한다.
//
//   node scripts/<이름>-native/build.mjs [--work <폴더>]              # 이 머신의 기본 타깃
//   node scripts/<이름>-native/build.mjs [--work <폴더>] --universal    # macOS: aarch64 + x86_64 를 lipo 로 합친다
//   node scripts/<이름>-native/build.mjs [--work <폴더>] --source-only  # 업스트림 + 패치를 작업 폴더에 놓기만 한다(시험용)
//
// 저장소 밖에서 빌드한다: 업스트림 작업 사본과 target 이 수십 GB 이고, src-tauri/target 에 두면 Gitpervisor 빌드와 잠금 · 캐시가 엉킨다.
// 작업 폴더는 --work, 없으면 FIGVISOR_BUILD_DIR, 그것도 없으면 저장소 옆 형제 폴더 figvisor-build 다(편집기마다 그 아래 업스트림 이름 폴더).
//
// 검사에 걸리면 0 이 아닌 코드로 끝나고 아무것도 복사하지 않는다.
//
// editor = {
//   bin, name,                                   // externalBin 이름 · 화면 이름
//   here,                                        // patches/ 가 있고 <BIN>-NOTICES.txt 를 쓸 폴더
//   upstream: { name, url, sha, version },       // 작업 사본 폴더는 name 의 소문자
//   pkg,                                         // cargo 패키지 = 업스트림 실행 파일 이름
//   cargoArgs?: string[],                        // cargo build 에 더할 인자(피처)
//   env(env, { work, src, triple, date }),       // 빌드 환경변수를 고친다
//   leftOut: [{ what, crates: RegExp, features: { 크레이트: [피처] } }],  // 의존성 그래프에 있으면 안 되는 것
//   forbiddenText: string[],                     // 실행 파일에 있으면 안 되는 문자열
//   knownMarks: RegExp[],                        // 남아도 되는 "artcraft"(출처를 아는 것)
//   checkSource?(src),                           // 압축돼 들어가 실행 파일에서 안 보이는 것(번역 카탈로그 등)
//   notices(src, pkgs): { intro: string[], sections: [제목, 본문][] },
// }
import { execFileSync, spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { TRIPLES, cargoMetadata, licenceAllowed, licenceFiles, nativePackages, source } from "./figvisor-native/license-inventory.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const OUT_DIR = path.join(ROOT, "src-tauri", "binaries");

const run = (cmd, args, opts = {}) => (execFileSync(cmd, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], ...opts }) ?? "").trim();
const git = (dir, ...args) => run("git", ["-C", dir, ...args]);
const hostTriple = () => /host: (\S+)/.exec(run("rustc", ["-vV"]))[1];
const exe = (triple) => (triple.includes("windows") ? ".exe" : "");
const isWindows = (triple) => triple.endsWith("-windows-msvc");

export const readText = (f) => fs.readFileSync(f, "utf8").replace(/\r\n/g, "\n").trim();

/** 실행 파일을 latin1 로 읽은 글자열에서 이 문장을 바이트 그대로 찾는 정규식. */
export const exactBytes = (s) => new RegExp(Buffer.from(s, "utf8").toString("latin1").replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g");

// 폴더 이름 같은 맨 상수 "ArtCraft" 는 rustc 가 이웃 상수와 구분자 없이 붙여 둔다. 앞에 공백이 있거나 뒤에 공백 · 문장부호가 오면
// 화면 문장의 일부일 수 있으므로 실패시킨다(\u00e2 는 ’ › … 같은 UTF-8 문장부호의 첫 바이트를 latin1 로 읽은 것).
const BARE_ARTCRAFT = /(?<! )ArtCraft(?![ .,:;!?'")\]\u2019\u00e2])/g;

function parseArgs(argv) {
  const opts = { work: process.env.FIGVISOR_BUILD_DIR || path.resolve(ROOT, "..", "figvisor-build"), universal: false };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--work") opts.work = path.resolve(argv[++i] ?? "");
    else if (argv[i] === "--universal") opts.universal = true;
    else if (argv[i] === "--source-only") opts.sourceOnly = true;
    else throw new Error(`unknown argument ${argv[i]} (usage: build.mjs [--work <dir>] [--universal | --source-only])`);
  }
  return opts;
}

// rustup 이 ~/.cargo/bin 에 깔고 셸 프로필이 PATH 에 넣지 않는 개발기가 있다(CLAUDE.md 「빌드」).
function putCargoOnPath() {
  const env = process.env;
  const bin = path.join(os.homedir(), ".cargo", "bin");
  const key = Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "PATH";
  if (fs.existsSync(bin) && !(env[key] ?? "").split(path.delimiter).includes(bin)) env[key] = `${bin}${path.delimiter}${env[key] ?? ""}`;
}

// 실제로 컴파일되는 크레이트와 피처. cargo metadata 는 피처를 워크스페이스 전체(다른 멤버 · dev-dependency)로 합쳐 시험에만 쓰는
// 인코더까지 넣으므로, 무엇이 들어가는지는 cargo tree 로 정하고 라이선스 · 경로는 metadata 에서 가져온다.
function compiledPackages(src, { pkg, cargoArgs = [] }, triple) {
  const args = ["tree", "--locked", "-p", pkg, ...cargoArgs, "-e", "normal", "--target", triple, "--prefix", "none", "--format", "{p}\t{f}"];
  const tree = execFileSync("cargo", args, { cwd: src, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"] });
  const features = new Map();
  for (const line of tree.split("\n")) {
    const m = /^(\S+) v(\S+)[^\t]*\t(\S*)/.exec(line);
    if (m) features.set(`${m[1]} ${m[2]}`, m[3].split(",").filter(Boolean));
  }
  const pkgs = nativePackages(cargoMetadata(src, triple), pkg).filter((p) => features.has(`${p.name} ${p.version}`));
  if (!pkgs.length) throw new Error(`${triple}: cargo tree gave no packages`);
  return pkgs.map((p) => ({ ...p, features: features.get(`${p.name} ${p.version}`) }));
}

// 다섯 릴리스 타깃의 합집합 — 어느 OS 에서 만들어도 같은 고지 파일이 나온다.
function unionPackages(src, editor) {
  const byId = new Map();
  for (const triple of TRIPLES) for (const p of compiledPackages(src, editor, triple)) byId.set(p.id, p);
  return [...byId.values()].sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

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
  ["UFL.txt", "Ubuntu Light (egui default UI face) — Ubuntu Font Licence 1.0"],
  ["Hack-Regular.txt", "Hack Regular (egui default monospace) — MIT + Bitstream Vera License"],
  ["OFL.txt", "Noto Emoji Regular (egui monochrome emoji) — SIL Open Font License 1.1"],
  ["emoji-icon-font-mit-license.txt", "emoji-icon-font (egui icon glyphs) — MIT"],
  ["egui-icons.txt", "egui-icons (subset of emoji-icon-font) — MIT"],
];

/**
 * craft-libs 를 쓰는 편집기에 늘 들어가는 것의 고지 절. craft-ui-contract 의 build.rs 는 egui 기본 글꼴 · Inter 두 굵기를, icons/ 는 아이콘
 * 세트를 싣는데 크레이트 라이선스(MIT OR Apache-2.0)와 따로 저작권 표기 · 전문이 필요하다.
 */
export function craftNoticeSections(pkgs) {
  const need = (name) => {
    const p = pkgs.find((q) => q.name === name);
    if (!p) throw new Error(`${name} is not in the graph; update craftNoticeSections`);
    return p;
  };
  const eguiFonts = need("epaint_default_fonts");
  const fontDir = path.join(path.dirname(eguiFonts.manifest_path), "fonts");
  const ui = need("craft-ui-contract");
  const uiDir = path.dirname(ui.manifest_path);
  const libs = path.resolve(uiDir, "..", "..");
  const iconSets = fs.readdirSync(path.join(uiDir, "icons")).filter((d) => fs.existsSync(path.join(uiDir, "icons", d, "LICENSE"))).sort();
  const walk = (d) => fs.readdirSync(d, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))
    .flatMap((e) => (e.isDirectory() ? walk(path.join(d, e.name)) : [path.join(d, e.name)]));
  const blocks = (root, files) => files.map((f) => `--- ${path.relative(root, f).replace(/\\/g, "/")}\n${readText(f)}\n`).join("\n");
  return [
    [`egui default fonts (epaint_default_fonts ${eguiFonts.version}, ${source(eguiFonts)}, unmodified)`,
      EGUI_FONTS.map(([file, label]) => `--- ${label} (${file})\n${readText(path.join(fontDir, file))}\n`).join("\n")],
    [`Inter (interface font, Regular and SemiBold, subset) and interface icons — craft-ui-contract ${ui.version}, ${source(ui)}, unmodified`,
      blocks(uiDir, [path.join(uiDir, "fonts", "inter", "OFL.txt"), ...iconSets.map((s) => path.join(uiDir, "icons", s, "LICENSE")), path.join(uiDir, "icons", "ATTRIBUTION.md")])],
    [`craft-libs ${source(ui)} — NOTICE, ATTRIBUTION.md and licenses/`,
      blocks(libs, [path.join(libs, "NOTICE"), path.join(libs, "ATTRIBUTION.md"), ...walk(path.join(libs, "licenses"))])],
  ];
}

class NativeEditorBuild {
  constructor(editor) {
    this.editor = editor;
    const dir = path.join(editor.here, "patches");
    this.patches = fs.readdirSync(dir).filter((f) => f.endsWith(".patch")).sort().map((f) => path.join(dir, f));
  }

  log(msg) {
    console.log(`[${this.editor.bin}] ${msg}`);
  }

  // git 이 쓸 트리를 버리는 인덱스로 계산한다 — 진짜 인덱스와 파일 mtime 을 건드리지 않아야 cargo 가 재빌드하지 않는다.
  // patches 가 있으면 base 에 패치를 건 트리, 없으면 작업 사본 그대로의 트리.
  treeOf(dir, base, patches) {
    const index = path.join(os.tmpdir(), `${this.editor.bin}-index-${process.pid}-${crypto.randomUUID()}`);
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

  ensureSource(dir) {
    const { url, sha } = this.editor.upstream;
    if (!fs.existsSync(path.join(dir, ".git"))) {
      this.log(`fetch ${url} @ ${sha} -> ${dir}`);
      fs.mkdirSync(dir, { recursive: true });
      git(dir, "init", "-q");
      git(dir, "remote", "add", "origin", url);
      // Windows 의 git 기본값(autocrlf=true)이면 실행 파일에 들어가는 글(번역 카탈로그 · 셰이더)이 OS 마다 달라진다.
      git(dir, "config", "core.autocrlf", "false");
    }
    if (spawnSync("git", ["-C", dir, "cat-file", "-e", `${sha}^{commit}`]).status !== 0) {
      run("git", ["-C", dir, "fetch", "-q", "--depth", "1", "origin", sha], { stdio: "inherit" });
    }
    const want = this.treeOf(dir, sha, this.patches);
    // 트리로 비교한다: 패치를 로컬 커밋으로 쌓아 둔 작업 사본도(HEAD ≠ 업스트림 SHA) 같은 내용이면 손대지 않는다.
    if (spawnSync("git", ["-C", dir, "rev-parse", "-q", "--verify", "HEAD"]).status === 0 && this.treeOf(dir, "HEAD", null) === want) {
      this.log(`patches already applied (${this.patches.length}, tree ${want.slice(0, 12)})`);
      return;
    }
    // 지난 패치를 걸어 둔 채 patches/ 가 바뀐 경우도 여기 걸린다. 패치가 만든 새 파일이 남으면 다시 걸 때 "already exists" 로
    // 실패하므로 untracked 도 본다(ignored 인 target/ 은 빠진다).
    if (git(dir, "status", "--porcelain")) {
      throw new Error(`${dir} has changes that are not exactly upstream + patches/; clean it by hand (git -C "${dir}" checkout -f ${sha} && git -C "${dir}" clean -fd)`);
    }
    git(dir, "checkout", "-q", "--detach", sha);
    this.log(`apply ${this.patches.map((p) => path.basename(p)).join(", ")}`);
    for (const p of this.patches) run("git", ["-C", dir, "apply", p], { stdio: "inherit" });
    const got = this.treeOf(dir, "HEAD", null);
    if (got !== want) throw new Error(`${dir}: tree ${got} after applying patches, expected ${want}`);
  }

  buildEnv(work, src, triple) {
    const env = { ...process.env };
    this.editor.env(env, { work, src, triple, date: git(src, "log", "-1", "--format=%cs", this.editor.upstream.sha) });
    if (isWindows(triple)) {
      // C 런타임을 exe 에 정적으로 묶는다 — 기본 빌드는 Windows 에 없는 VCRUNTIME140.dll 을 요구한다(stage-remote-bins.mjs 와 같은
      // 이유). RUSTFLAGS 가 있으면 이것을 덮으므로 아래 assertNoVcRuntimeImport 가 따로 잡는다.
      env[`CARGO_TARGET_${triple.toUpperCase().replace(/-/g, "_")}_RUSTFLAGS`] = "-C target-feature=+crt-static";
    } else {
      // 심볼 표를 뺀다 — 잃는 것은 패닉 백트레이스의 함수 이름뿐이다(figvisor-native/build.mjs 의 실측: 157MB 중 35MB). Windows 는
      // 심볼이 PDB 로 따로 나가므로 그대로 둔다.
      env.CARGO_PROFILE_RELEASE_STRIP = "symbols";
    }
    return env;
  }

  build(work, src, triple) {
    const { pkg, cargoArgs = [] } = this.editor;
    const started = Date.now();
    const args = ["build", "--release", "--locked", "-p", pkg, ...cargoArgs, "--target", triple];
    const r = spawnSync("cargo", args, { cwd: src, env: this.buildEnv(work, src, triple), stdio: "inherit" });
    if (r.status !== 0) throw new Error(`cargo build for ${triple} failed (exit ${r.status ?? r.signal})`);
    this.log(`${triple}: cargo build ${((Date.now() - started) / 60000).toFixed(1)} min`);
    return path.join(process.env.CARGO_TARGET_DIR || path.join(src, "target"), triple, "release", `${pkg}${exe(triple)}`);
  }

  checkGraph(src, triple) {
    const pkgs = compiledPackages(src, this.editor, triple);
    for (const { what, crates, features } of this.editor.leftOut) {
      const bad = pkgs.filter((p) => crates.test(p.name)).map((p) => `${p.name} ${p.version}`);
      for (const p of pkgs) for (const f of features[p.name] ?? []) if (p.features.includes(f)) bad.push(`${p.name} feature "${f}"`);
      if (bad.length) throw new Error(`${triple}: ${what} in the graph: ${bad.join(", ")}`);
    }
    this.log(`${triple}: nothing left out is back among ${pkgs.length} packages (${this.editor.leftOut.map((l) => l.what).join("; ")})`);
  }

  // strict 는 Windows 만이다. knownMarks 는 Windows x64 실행 파일의 문자열 배치를 보고 만든 것인데, 다른 링커는 상수를 다른 이웃 옆에
  // 놓고 OS 전용 코드의 문장도 다르다(2026-12-18 Figvisor 첫 CI). 그 타깃들은 남은 것을 로그에 적기만 한다 — 금지 문자열 검사는 모든
  // 타깃에서 실패시키고, 우리 패치가 새로 흘린 이름은 같은 소스를 쓰는 Windows 검사가 잡는다.
  checkMarks(file, strict) {
    const { forbiddenText, knownMarks } = this.editor;
    const buf = fs.readFileSync(file);
    // UTF-16 문자열(VERSIONINFO · Win32 API 인자)은 짝수 · 홀수 오프셋 어디서든 시작할 수 있다.
    const texts = { utf8: buf.toString("latin1"), utf16: buf.toString("utf16le") + buf.subarray(1).toString("utf16le") };
    const remnants = {};
    for (const [enc, text] of Object.entries(texts)) {
      for (const s of forbiddenText) if (text.includes(s)) throw new Error(`${file}: "${s}" appears (${enc})`);
      const known = knownMarks.reduce((t, re) => t.replace(re, ""), text);
      const rest = known.replace(BARE_ARTCRAFT, "");
      const leaks = [...new Set([...rest.matchAll(/[\s\S]{0,40}artcraft[\s\S]{0,40}/gi)].map((m) => JSON.stringify(m[0].replace(/[^\x20-\x7e]/g, "·"))))];
      if (leaks.length) {
        const where = `${file}: "artcraft" in a place knownMarks does not explain (${enc}, ${leaks.length} distinct):\n  ${leaks.slice(0, 80).join("\n  ")}`;
        if (strict) throw new Error(where);
        this.log(`not curated for this target, listed only — ${where}`);
      }
      remnants[enc] = [...knownMarks.map((re) => (text.match(re) ?? []).length), (known.match(BARE_ARTCRAFT) ?? []).length].join(",");
    }
    this.log(`brand check passed; known remnants per pattern (+ bare constants last): ${JSON.stringify(remnants)}`);
  }

  // 임포트할 DLL 이름은 exe 안에 ASCII 로 들어 있다(stage-remote-bins.mjs 와 같은 검사).
  assertNoVcRuntimeImport(file) {
    if (fs.readFileSync(file).toString("latin1").toUpperCase().includes("VCRUNTIME140")) {
      throw new Error(`${file} imports VCRUNTIME140.dll — it will not start on a Windows without the VC++ redistributable`);
    }
  }

  buildAndVerify(work, src, triple) {
    this.checkGraph(src, triple); // 빌드 전에 본다 — 빠진 것이 돌아왔으면 수십 분 빌드한 뒤에 알 이유가 없다
    const file = this.build(work, src, triple);
    this.checkMarks(file, isWindows(triple));
    if (isWindows(triple)) this.assertNoVcRuntimeImport(file);
    return file;
  }

  writeNotices(src) {
    const { name, bin, here, upstream, notices } = this.editor;
    const pkgs = unionPackages(src, this.editor);
    const { intro, sections } = notices(src, pkgs);
    const patchList = this.patches.map((p) => {
      const text = fs.readFileSync(p, "utf8");
      const title = text.split("\n")[0].replace(new RegExp(`^${name} patch \\d+ — `), "");
      const files = [...new Set([...text.matchAll(/^diff --git a\/(\S+) /gm)].map((m) => m[1]))];
      return `  ${path.basename(p)} — ${title}\n${files.map((f) => `      ${f}`).join("\n")}`;
    }).join("\n");
    const outside = pkgs.filter((p) => !licenceAllowed(p.license)).map((p) => `${p.name} ${p.version} (${p.license})`);
    const section = ([title, body]) => ["", "#".repeat(78), `# ${title}`, "#".repeat(78), "", body].join("\n");
    const text = [
      `${name} — third-party notices`,
      "",
      `${name} is a MODIFIED build of the ${upstream.name} ${upstream.version} desktop app`,
      `  source:  ${upstream.url}`,
      `  commit:  ${upstream.sha}`,
      "  licence: MIT OR Apache-2.0 (upstream LICENSE-MIT, LICENSE-APACHE and NOTICE below, unchanged)",
      "It is built and shipped by Gitpervisor (https://gitpervisor.aickyway.com), which uses it under the MIT",
      `licence. It is not made, endorsed or supported by the ${upstream.name} authors or the ArtCraft Team, and it`,
      "carries none of the upstream brand marks (docs/brand/LICENSE-brand.txt upstream).",
      "",
      "Changes: the patches below, applied in order to the commit above (full text in the Gitpervisor",
      `source, scripts/${path.basename(here)}/patches/). Everything else is the upstream code, unmodified.`,
      patchList,
      "",
      ...intro,
      "",
      `Rust crates compiled in (union of the Windows, Linux and macOS builds): ${pkgs.length}. Those whose licence`,
      `expression is not plain MIT / Apache-2.0 / BSD / ISC / Zlib / Unicode / CC0 / BSL-1.0 / MPL-2.0: ${outside.join("; ") || "none"}.`,
      ...["LICENSE-MIT", "LICENSE-APACHE", "NOTICE", "ATTRIBUTION.md"].map((f) => section([`${upstream.name} — ${f}`, readText(path.join(src, f))])),
      ...sections.map(section),
      section(["Licences of every Rust crate compiled in", crateLicencesText(pkgs)]),
      "",
    ].join("\n");
    const out = path.join(here, `${bin.toUpperCase()}-NOTICES.txt`);
    fs.writeFileSync(out, text);
    this.log(`notices ${out} (${(text.length / 1024).toFixed(0)} KiB, ${pkgs.length} crates)`);
  }

  main(argv) {
    const { bin, upstream, checkSource } = this.editor;
    const opts = parseArgs(argv);
    putCargoOnPath(); // rustc -vV · cargo metadata · cargo build 모두 이 PATH 로 찾는다
    const src = path.join(opts.work, upstream.name.toLowerCase());
    this.log(`work ${opts.work}`);
    this.ensureSource(src);
    checkSource?.(src);
    if (opts.sourceOnly) return;
    fs.mkdirSync(OUT_DIR, { recursive: true });
    if (opts.universal) {
      const triples = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
      const files = triples.map((t) => this.buildAndVerify(opts.work, src, t));
      // universal 빌드도 tauri-build 가 아키텍처마다 <이름>-<그 트리플> 을 찾는다 — 합친 것만 두면 "resource path … doesn't exist" 로
      // 멈춘다(stage-remote-bins.mjs, v0.18.0 첫 CI). 셋 다 둔다.
      triples.forEach((t, i) => fs.copyFileSync(files[i], path.join(OUT_DIR, `${bin}-${t}`)));
      const out = path.join(OUT_DIR, `${bin}-universal-apple-darwin`);
      run("lipo", ["-create", "-output", out, ...files], { stdio: "inherit" });
      this.log(`staged ${out} (${run("lipo", ["-archs", out])})`);
    } else {
      const triple = hostTriple();
      const file = this.buildAndVerify(opts.work, src, triple);
      const out = path.join(OUT_DIR, `${bin}-${triple}${exe(triple)}`);
      fs.copyFileSync(file, out);
      this.log(`staged ${out} (${fs.statSync(out).size} bytes)`);
    }
    this.writeNotices(src);
  }
}

export function buildNativeEditor(editor, argv = process.argv.slice(2)) {
  try {
    new NativeEditorBuild(editor).main(argv);
  } catch (e) {
    console.error(`[${editor.bin}] error: ${e.message}`);
    process.exit(1);
  }
}
