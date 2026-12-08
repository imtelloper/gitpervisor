// 원격 데스크톱의 두 실행 파일(gitpervisor-remote-net · gitpervisor-remote-agent)을 릴리스로 빌드해 Tauri externalBin 자리
// (src-tauri/binaries/<이름>-<타깃 트리플>[.exe])에 놓는다. 번들러가 트리플을 떼고 메인 exe 옆에 싣는다 — GUI 는 거기서 찾는다
// (src-tauri/src/remote_host_link.rs). 번들 설정은 src-tauri/tauri.remote-bins.conf.json 이고 릴리스 CI 만 넘긴다.
//
// 메인 빌드와 한 cargo 명령으로 묶지 않는다: 피처가 합쳐져 net exe 에 메인 쪽 TLS 백엔드(aws-lc)가 딸려 링크된다
// (DOCS/remote-desktop-design.md §9.1 · §9.8). dev-tools 피처(로컬 테스트 릴레이 · 가짜 도우미)는 절대 켜지 않는다.
//
//   node scripts/stage-remote-bins.mjs              # 이 머신의 기본 타깃
//   node scripts/stage-remote-bins.mjs --universal  # macOS: aarch64 + x86_64 를 lipo 로 합친 universal-apple-darwin
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const manifest = join(root, "src-tauri", "Cargo.toml");
const targetDir = process.env.CARGO_TARGET_DIR || join(root, "src-tauri", "target");
const outDir = join(root, "src-tauri", "binaries");
const NAMES = ["gitpervisor-remote-net", "gitpervisor-remote-agent"];
const universal = process.argv.includes("--universal");

const run = (cmd, args) => execFileSync(cmd, args, { stdio: "inherit" });
const hostTriple = () => /host: (\S+)/.exec(execFileSync("rustc", ["-vV"], { encoding: "utf8" }))[1];
const exe = (triple) => (triple.includes("windows") ? ".exe" : "");

function build(triple) {
  const args = ["build", "--release", "--locked", "--manifest-path", manifest, "-p", "gpv-remote-bins"];
  if (triple) args.push("--target", triple);
  // Windows(msvc)는 C 런타임을 exe 에 정적으로 묶는다. 기본 빌드는 VCRUNTIME140.dll 을 요구하는데 그 DLL 은 Windows 에 들어
  // 있지 않다(다른 프로그램이 깐 재배포 패키지에 기대는 것) — 깨끗한 Windows 10 · 11 에서 두 exe 가 뜨지도 못해 원격 수신이
  // 켜지지 않았다(2026-12-08 VM 실기: "host net closed its output before the version frame"). 본체 exe 는 Tauri CLI 가 묶는다.
  const msvc = triple ?? hostTriple();
  if (msvc.endsWith("-windows-msvc")) args.push("--config", `target.${msvc}.rustflags=["-C","target-feature=+crt-static"]`);
  run("cargo", args);
  return join(targetDir, ...(triple ? [triple] : []), "release");
}

// 위 설정이 빠지거나 RUSTFLAGS 환경 변수에 덮여도 조용히 나가지 않게 — 임포트할 DLL 이름은 exe 안에 ASCII 로 들어 있다.
function assertNoVcRuntimeImport(file) {
  if (readFileSync(file).toString("latin1").toUpperCase().includes("VCRUNTIME140")) {
    throw new Error(`${file} imports VCRUNTIME140.dll — it will not start on a Windows without the VC++ redistributable`);
  }
}

mkdirSync(outDir, { recursive: true });
if (universal) {
  const triples = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
  const dirs = triples.map(build);
  for (const name of NAMES) {
    // universal 빌드도 아키텍처마다 한 번씩 컴파일하고 그때마다 tauri-build 가 <이름>-<그 트리플> 을 찾는다 — 합친 것만
    // 두면 "resource path … -aarch64-apple-darwin doesn't exist" 로 멈춘다(v0.18.0 첫 CI). 셋 다 둔다.
    triples.forEach((triple, i) => copyFileSync(join(dirs[i], name), join(outDir, `${name}-${triple}`)));
    const out = join(outDir, `${name}-universal-apple-darwin`);
    run("lipo", ["-create", "-output", out, ...dirs.map((dir) => join(dir, name))]);
    run("lipo", ["-archs", out]);
    console.log(`staged ${out}`);
  }
} else {
  const triple = hostTriple();
  const dir = build(null);
  for (const name of NAMES) {
    const out = join(outDir, `${name}-${triple}${exe(triple)}`);
    copyFileSync(join(dir, `${name}${exe(triple)}`), out);
    if (triple.endsWith("-windows-msvc")) assertNoVcRuntimeImport(out);
    console.log(`staged ${out}`);
  }
}
