// src-tauri/target 에 쌓이는 죽은 빌드 산출물을 지운다 — `npm run dev:app` 앞에서 돈다(package.json `predev:app`).
//
// 왜 직접 만드나: cargo 는 옛 산출물을 지우지 않는다(2026-12-03 실측 — 6개월에 209GB, 앱 본체 사본만 145벌). cargo-sweep 의
// `--time` 은 파일 접근 시각으로 "안 쓰인 것"을 고르는데 이 PC 는 접근 시각 갱신이 꺼져 있다(fsutil disablelastaccess = 1,
// F: exFAT 에서 읽어도 안 바뀌는 것을 확인) — 그대로 쓰면 한 번 빌드하고 계속 쓰는 의존성까지 지워 주기적 전체 재빌드가 된다.
//
// 그래서 **워크스페이스 크레이트의 산출물만, 수정 시각으로** 고른다. 이 크레이트들은 코드가 바뀔 때마다 새로 써지므로
// 오래 안 써진 사본은 옛 해시(죽은 것)이거나 그동안 안 쓴 빌드 구성이다 — 잘못 지워도 그 크레이트 하나를 다시 빌드할 뿐이다.
// 외부 의존성은 건드리지 않는다(지우면 긴 재빌드가 된다).
// ponytail: 외부 의존성의 옛 사본(버전을 올릴 때 한 벌씩)은 남는다 — 느리게 쌓이므로 target 이 다시 커지면 그때 `cargo clean`.

import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const STALE_DAYS = 7;
// 워크스페이스 크레이트 이름의 머리(src-tauri/Cargo.toml · remote/*). deps 의 파일은 `_`, incremental 폴더도 `_` 를 쓴다.
const WORKSPACE_CRATE_PREFIXES = ["gitpervisor", "gpv_remote_"];

/** `libgitpervisor_lib-<해시>.rlib` · `gitpervisor.<cgu>.rcgu.o` · `gpv_remote_agent-<해시>` 처럼 워크스페이스 크레이트의 것인가. */
export function isWorkspaceArtifactName(name) {
  const bare = name.startsWith("lib") ? name.slice(3) : name;
  return WORKSPACE_CRATE_PREFIXES.some((p) => bare.startsWith(p));
}

/** target 아래에서 `deps`·`incremental` 폴더를 찾는다 — debug · release · e2e-prod/debug · <triple>/release 까지(깊이 3). */
function artifactDirsUnder(targetRoot, depth = 3) {
  const found = [];
  const walk = (dir, left) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const path = join(dir, entry.name);
      if (entry.name === "deps" || entry.name === "incremental") found.push(path);
      else if (left > 0 && entry.name !== "build" && entry.name !== ".fingerprint") walk(path, left - 1);
    }
  };
  walk(targetRoot, depth);
  return found;
}

/**
 * 지운 바이트 수를 돌려준다. `targetRoot` 밖은 절대 건드리지 않는다.
 * incremental 의 폴더는 빌드마다 세션 폴더가 새로 생겨 폴더 자신의 수정 시각이 갱신된다 — 그래서 폴더도 자기 시각으로 본다.
 */
export function sweepCargoTarget(targetRoot, { nowMs = Date.now(), staleDays = STALE_DAYS, dryRun = false } = {}) {
  const root = resolve(targetRoot);
  if (!existsSync(root)) return { removed: 0, bytes: 0 };
  const cutoff = nowMs - staleDays * 86_400_000;
  let removed = 0;
  let bytes = 0;
  for (const dir of artifactDirsUnder(root)) {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.isSymbolicLink() || !isWorkspaceArtifactName(entry.name)) continue;
      const path = join(dir, entry.name);
      if (!resolve(path).startsWith(root + sep)) continue;
      const stat = statSync(path);
      if (stat.mtimeMs >= cutoff) continue;
      bytes += entry.isDirectory() ? dirBytes(path) : stat.size;
      removed += 1;
      if (!dryRun) rmSync(path, { recursive: true, force: true });
    }
  }
  return { removed, bytes };
}

function dirBytes(dir) {
  let total = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    total += entry.isDirectory() ? dirBytes(path) : statSync(path).size;
  }
  return total;
}

function selfTest() {
  const root = mkdtempSync(join(tmpdir(), "gpv-sweep-test-"));
  const now = Date.now();
  const old = new Date(now - 30 * 86_400_000);
  const make = (rel, isOld) => {
    const path = join(root, rel);
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, "x");
    if (isOld) utimesSync(path, old, old);
    return path;
  };
  const deadApp = make("debug/deps/gitpervisor_lib-0123456789abcdef.pdb", true);
  const deadRemote = make("e2e-prod/debug/deps/libgpv_remote_agent-0123456789abcdef.rlib", true);
  const liveApp = make("debug/deps/libgitpervisor_lib-fedcba9876543210.rlib", false);
  const oldDependency = make("debug/deps/libwindows_sys-0123456789abcdef.rlib", true);
  const oldBuildScript = make("debug/build/gitpervisor-0123456789abcdef/out/x", true);
  make("debug/incremental/gitpervisor_lib-aaaa/s-old/x", true);
  const deadIncremental = join(root, "debug/incremental/gitpervisor_lib-aaaa");
  utimesSync(deadIncremental, old, old);
  try {
    const check = (cond, what) => {
      if (!cond) throw new Error(`self-test: ${what}`);
    };
    const dry = sweepCargoTarget(root, { nowMs: now, dryRun: true });
    check(dry.removed === 3 && existsSync(deadApp), "dry-run 이 지웠거나 잘못 셌다");
    sweepCargoTarget(root, { nowMs: now });
    check(!existsSync(deadApp) && !existsSync(deadRemote) && !existsSync(deadIncremental), "죽은 워크스페이스 산출물이 남았다");
    check(existsSync(liveApp), "최근에 쓴 산출물을 지웠다");
    check(existsSync(oldDependency), "외부 의존성을 지웠다");
    check(existsSync(oldBuildScript), "deps·incremental 밖을 지웠다");
    console.log("sweep-cargo-target self-test ok");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--self-test")) {
    selfTest();
  } else {
    const dryRun = process.argv.includes("--dry-run");
    const targetRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri", "target");
    try {
      const { removed, bytes } = sweepCargoTarget(targetRoot, { dryRun });
      if (removed > 0) {
        const gb = (bytes / 1024 ** 3).toFixed(1);
        console.log(`[sweep-cargo-target] ${dryRun ? "지울 것" : "지움"}: ${removed}개, ${gb}GB (${STALE_DAYS}일 넘게 안 써진 워크스페이스 산출물)`);
      }
    } catch (e) {
      // 청소 실패가 dev 앱 실행을 막으면 안 된다 — 다른 빌드가 파일을 쥐고 있을 수 있다. 다음 실행 때 다시 시도한다.
      console.warn("[sweep-cargo-target] 건너뜀:", e instanceof Error ? e.message : e);
    }
  }
}
