// 원격 뷰어의 결함 주입(src/lib/remote-screen-fault.ts · screen-codec.worker.ts 의 주입 처리)이 릴리스 번들에 남지 않는지 — 릴리스와 같은
// 설정(vite.config.ts, 프로덕션 모드)으로 번들을 임시 폴더에 구워 주입의 키 · 문구가 하나도 없는지 본다. 주입은 전부 `import.meta.env?.DEV`
// 분기 안이라 Vite 가 지워야 한다 — 누가 분기 밖에서 부르면 여기서 빨개진다. 호스트 쪽(도우미 피처)은 메인 크레이트의
// `remote_fault_injection_never_reaches_a_release_build` 가 본다.
//
//   node tests/remote/check-remote-fault-not-shipped.mjs        (앱 번들 전체를 굽는다 — 1~2분. 실패하면 비 0 종료)

import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
// 개발 소스에는 있어야 하는 것 — 없으면 이 검사가 아무것도 안 보는 셈이다
const FAULT_MARKERS = [
  { text: "gpv.remoteFault", source: "src/lib/remote-screen-fault.ts" },
  { text: "fault injection", source: "src/lib/screen-codec.worker.ts" },
  { text: "loadSimd", source: "src/lib/screen-codec.worker.ts" },
];
// 번들에 있어야 하는 것 — 주입 곁의 코드가 실제로 실렸는지(엉뚱한 폴더를 훑지 않았는지)
const SHIPPED_NEIGHBOURS = [
  { text: "gsc_decoder_open", where: "the screen codec worker" },
  { text: "no frame came out of the worker for", where: "the remote video decoder" },
];

let failed = 0;
let passed = 0;
function check(name, ok, detail = "") {
  if (ok) {
    passed++;
    console.log(`  ok   ${name}`);
  } else {
    failed++;
    console.log(`  FAIL ${name}${detail ? ` — ${detail}` : ""}`);
  }
}

for (const { text, source } of FAULT_MARKERS) check(`개발 소스 ${source} 에 "${text}" 가 있다`, readFileSync(join(ROOT, source), "utf8").includes(text));

const outDir = mkdtempSync(join(tmpdir(), "gpv-remote-fault-bundle-"));
try {
  const { build } = await import(pathToFileURL(join(ROOT, "node_modules", "vite", "dist", "node", "index.js")).href);
  await build({ root: ROOT, configFile: join(ROOT, "vite.config.ts"), mode: "production", logLevel: "warn", build: { outDir, emptyOutDir: true } });
  const files = [];
  const walk = (dir) => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (/\.(js|mjs|html)$/.test(entry.name)) files.push({ path, text: readFileSync(path, "utf8") });
    }
  };
  walk(outDir);
  check("릴리스 번들을 구웠다", files.length > 0, outDir);
  for (const { text, where } of SHIPPED_NEIGHBOURS) check(`번들에 ${where} 가 실렸다("${text}")`, files.some((file) => file.text.includes(text)));
  for (const { text } of FAULT_MARKERS) {
    const leaks = files.filter((file) => file.text.includes(text)).map((file) => file.path.slice(outDir.length + 1));
    check(`릴리스 번들에 "${text}" 가 없다`, leaks.length === 0, leaks.join(", "));
  }
} finally {
  rmSync(outDir, { recursive: true, force: true });
}

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
