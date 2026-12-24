// pdf.js 정적 자산을 public/pdfjs로 복사한다(predev/prebuild 훅). 워커가 cMap·표준 폰트·
// nowasm 디코더를 URL로 fetch/import 하므로 번들이 아니라 정적 경로로 서빙해야 한다.
// .wasm·iccs는 복사하지 않는다 — getDocument를 useWasm:false로 부르므로 JS 폴백만 쓴다.
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

const src = new URL("../node_modules/pdfjs-dist/", import.meta.url);
const dest = new URL("../public/pdfjs/", import.meta.url);
const DIRS = ["cmaps", "standard_fonts"];
const WASM = ["openjpeg_nowasm_fallback.js", "jbig2_nowasm_fallback.js"];
// pdfjs-dist 의 LiberationSans 1.x 는 GPLv2 라 싣지 않는다(CLAUDE.md 「라이선스」). 빠져도 글자는 나온다: 웹뷰에서 pdf.js 는
// Helvetica · Arial 을 깔린 글꼴에서 먼저 찾고, 이 파일은 마지막 후보일 뿐이며, 그마저 없으면 시스템 sans-serif 로 그린다.
const EXCLUDED = /Liberation/i;

// **같은 판이 이미 깔려 있으면 손대지 않는다.** 예전엔 부를 때마다 25MB 를 지우고 다시 깔았다. vite 가 떠 있으면
// (public/ 의 폴더마다 감시 핸들을 쥔다) 그 삭제가 Windows 에서 폴더를 "삭제 대기"로 남긴다 — 이 스크립트가 EPERM
// 으로 죽어 `npm run build` 가 실패하고, 비워진 채 남은 폴더 때문에 켜 둔 dev 앱의 PDF 까지 깨졌다(2026-11-25 exFAT
// 실측: dev 앱을 켠 채 prod 모드 빌드를 두 번 돌리자 재현, 재시도 2초로도 안 풀렸다). 판이 바뀌었을 때만 갈아 끼운다.
// 뒤의 표식은 싣는 파일 목록이 바뀔 때 고친다 — 같은 판이 이미 깔린 폴더도 한 번은 다시 깔려야 한다.
const version = `${JSON.parse(readFileSync(new URL("package.json", src), "utf8")).version} no-liberation`;
const stamp = new URL("VERSION", dest);
const filled = (dir) => existsSync(new URL(`${dir}/`, dest)) && readdirSync(new URL(`${dir}/`, dest)).length > 0;
const current =
  existsSync(stamp) &&
  readFileSync(stamp, "utf8") === version &&
  DIRS.every(filled) &&
  WASM.every((f) => existsSync(new URL(`wasm/${f}`, dest)));

if (!current) {
  try {
    // 재시도 — 감시 핸들이 늦게 풀리면 폴더 삭제가 ENOTEMPTY·EBUSY·EPERM 으로 한 번씩 튕긴다.
    rmSync(dest, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  } catch (e) {
    // 재시도로도 안 풀리면 누군가 그 폴더의 핸들을 놓지 않는 것이다(실측: 떠 있는 vite — 자체 재시작으로도 안 놓았다).
    throw new Error(
      `public/pdfjs 를 비우지 못했습니다(${e.code}) — 떠 있는 dev 서버(vite)가 폴더를 쥐고 있을 수 있습니다. ` +
        "dev 앱(npm run dev:app)을 껐다 켠 뒤 다시 실행하세요.",
      { cause: e },
    );
  }
  for (const dir of DIRS) {
    cpSync(new URL(`${dir}/`, src), new URL(`${dir}/`, dest), { recursive: true, filter: (from) => !EXCLUDED.test(basename(from)) });
  }
  mkdirSync(new URL("wasm/", dest), { recursive: true });
  for (const f of WASM) {
    cpSync(new URL(`wasm/${f}`, src), new URL(`wasm/${f}`, dest));
  }
  // pdfjs-dist 를 올렸을 때 GPL · LGPL 자산이 새로 섞여 들어오면 여기서 멈춘다.
  const copyleft = readdirSync(dest, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile())
    .map((e) => join(e.parentPath, e.name))
    .filter((f) => /GENERAL PUBLIC LICENSE/i.test(readFileSync(f, "latin1")));
  if (copyleft.length) {
    throw new Error(`GPL 계열 자산은 싣지 않습니다 — EXCLUDED 에 더하세요: ${copyleft.join(", ")}`);
  }
  // 마지막에 쓴다 — 복사 도중 죽으면 표식이 없어 다음 실행이 처음부터 다시 깐다.
  writeFileSync(stamp, version);
}
