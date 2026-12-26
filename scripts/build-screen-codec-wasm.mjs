// 뷰어 창의 자체 화면 코덱 디코더(WASM)를 만든다 — predev · prebuild · predev:app 훅과 e2e 드라이버(tests/e2e/shard.mjs)가 부른다.
//
// 크레이트(src-tauri/remote/screen-codec)를 `cargo rustc --crate-type cdylib --target wasm32-unknown-unknown` 으로 세 번 굽는다:
// relaxed-simd 판 · SIMD 판(+simd128) · 스칼라 판. Worker(src/lib/screen-codec.worker.ts)가 `WebAssembly.validate` 로 앞의 것부터 고르고,
// 안 되거나 한 세션에서 두 번 어긋나면 스칼라 판으로 바꾼다. SIMD 판들은 RUSTFLAGS 가 달라 target 폴더를 따로 쓴다 — 같은 폴더면 판을 바꿀 때마다
// 크레이트를 처음부터 다시 굽는다. relaxed-simd 의 어림 곱셈은 두 입력이 다 -32768 일 때만 기계마다 달라지고 그런 입력은 없다(커널 자가 검사가 본다).
//
// 생성물(src/lib/screen-codec-wasm/)은 gitignore 다 — 커밋하지 않는다(코덱이 바뀌면 소스와 어긋난 바이너리가 남는다). 크레이트 소스보다
// 새것이면 건너뛴다.
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, statSync, utimesSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const CRATE_DIR = join(REPO, "src-tauri", "remote", "screen-codec");
const MANIFEST = join(REPO, "src-tauri", "Cargo.toml");
const OUT_DIR = join(REPO, "src", "lib", "screen-codec-wasm");
const WASM_TARGET = "wasm32-unknown-unknown";
const ARTIFACT = "gpv_screen_codec.wasm";
// 스칼라 판은 기본 target 폴더에 — prod e2e 빌드처럼 CARGO_TARGET_DIR 을 준 회차는 그쪽에 굽는다.
const DEFAULT_TARGET_DIR = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(REPO, "src-tauri", "target");
const BUILDS = [
  { out: "gsc-relaxed.wasm", targetDir: join(REPO, "src-tauri", "target", "wasm-relaxed-simd"), rustflags: "-C target-feature=+simd128,+relaxed-simd" },
  { out: "gsc-simd.wasm", targetDir: join(REPO, "src-tauri", "target", "wasm-simd"), rustflags: "-C target-feature=+simd128" },
  { out: "gsc-scalar.wasm", targetDir: DEFAULT_TARGET_DIR, rustflags: null },
];

// cargo 는 기본 PATH 에 없을 수 있다(CLAUDE.md 「빌드」).
const toolPath = (name) => {
  const local = join(homedir(), ".cargo", "bin", process.platform === "win32" ? `${name}.exe` : name);
  return existsSync(local) ? local : name;
};

function newestMtimeMs(dir) {
  let newest = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    newest = Math.max(newest, entry.isDirectory() ? newestMtimeMs(path) : statSync(path).mtimeMs);
  }
  return newest;
}

function fail(message) {
  console.error(`[build-screen-codec-wasm] ${message}`);
  process.exit(1);
}

const sourceMtimeMs = newestMtimeMs(CRATE_DIR);
const fresh = BUILDS.every(({ out }) => {
  const path = join(OUT_DIR, out);
  return existsSync(path) && statSync(path).mtimeMs >= sourceMtimeMs;
});
if (fresh) process.exit(0);

const sysroot = spawnSync(toolPath("rustc"), ["--print", "sysroot"], { encoding: "utf8" });
if (sysroot.status !== 0) fail(`rustc 를 실행하지 못했습니다(${sysroot.error ?? sysroot.stderr}) — Rust(rustup)를 설치하세요.`);
if (!existsSync(join(sysroot.stdout.trim(), "lib", "rustlib", WASM_TARGET))) {
  fail(`Rust 타깃 ${WASM_TARGET} 가 없습니다 — 한 번만 실행하세요: rustup target add ${WASM_TARGET}`);
}

mkdirSync(OUT_DIR, { recursive: true });
for (const { out, targetDir, rustflags } of BUILDS) {
  const started = Date.now();
  const env = { ...process.env };
  if (rustflags) env.RUSTFLAGS = [process.env.RUSTFLAGS, rustflags].filter(Boolean).join(" ");
  const args = ["rustc", "--manifest-path", MANIFEST, "-p", "gpv-screen-codec", "--lib", "--crate-type", "cdylib", "--target", WASM_TARGET, "--release", "--target-dir", targetDir];
  const built = spawnSync(toolPath("cargo"), args, { cwd: REPO, env, stdio: "inherit" });
  if (built.status !== 0) fail(`${out}: cargo ${args.join(" ")} 가 실패했습니다(exit ${built.status ?? built.error})`);
  copyFileSync(join(targetDir, WASM_TARGET, "release", ARTIFACT), join(OUT_DIR, out));
  // Windows 의 복사는 원본의 수정 시각을 옮긴다 — cargo 가 굽지 않고 넘어간 옛 산출물이면 다음 실행이 또 굽는다.
  const now = new Date();
  utimesSync(join(OUT_DIR, out), now, now);
  console.log(`[build-screen-codec-wasm] ${out} (${statSync(join(OUT_DIR, out)).size} B, ${((Date.now() - started) / 1000).toFixed(1)}s)`);
}
