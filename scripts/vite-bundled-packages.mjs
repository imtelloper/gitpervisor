// vite build 가 번들에 실제로 넣은 npm 패키지 목록 → node_modules/.gpv/bundled-packages.json.
// scripts/third-party-notices.mjs 가 이것으로 고지 대상을 정한다 — package.json dependencies 에는 빌드 도구도 섞여 있다.
// Web Worker 번들은 따로 빌드되므로 worker.plugins 에도 같은 플러그인을 건다. 목록은 모듈 수준 Set 에 모으고, 빌드가 끝날
// 때마다 지금까지 모은 것을 통째로 쓴다 — 워커 빌드는 메인 번들 도중에 끝나므로 메인의 마지막 쓰기가 완전한 목록이다.
import { mkdirSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";

const OUT_DIR = join(process.cwd(), "node_modules", ".gpv");
const PACKAGE_DIR = /^(.*[\\/]node_modules[\\/](?:@[^\\/]+[\\/])?[^\\/]+)[\\/]/;
const seen = new Set();

function note(id) {
  const m = PACKAGE_DIR.exec(id.replace(/^\0/, "").split("?")[0]);
  if (m) seen.add(relative(process.cwd(), m[1]).replaceAll("\\", "/"));
}

export function gpvBundledPackages() {
  return {
    name: "gpv-bundled-packages",
    apply: "build",
    generateBundle(_options, bundle) {
      for (const out of Object.values(bundle)) {
        if (out.type === "chunk") out.moduleIds.forEach(note);
        // ?url 로 들여온 wasm · 워커 파일처럼 모듈이 아닌 산출물
        else for (const f of out.originalFileNames ?? []) note(f);
      }
    },
    closeBundle() {
      mkdirSync(OUT_DIR, { recursive: true });
      writeFileSync(join(OUT_DIR, "bundled-packages.json"), `${JSON.stringify([...seen].sort(), null, 2)}\n`);
    },
  };
}
