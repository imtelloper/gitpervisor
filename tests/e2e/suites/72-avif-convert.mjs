// 트리 이미지 → AVIF 일괄 변환 — 사용자가 실제로 쓰는 동선(트리에서 여러 장 고르기 → 우클릭 → "AVIF(으)로 일괄 변환")을
// **DOM 만으로** 돌리고, 디스크에 진짜 AVIF 가 생겼는지로 판정한다.
//
// 왜 이 스위트가 있나(2026-11-25): 설치본에서 AVIF 변환이 **24장 전부** 실패했다. AVIF 는 WebView 가 직접 인코딩하지
// 못해 그때는 WASM 코덱을 메인 스레드에서 불렀는데, 릴리스의 문서 CSP 에는 'wasm-unsafe-eval' 이 없어 거절됐다 — dev 창은
// devUrl 을 직접 로드해 CSP 가 없으므로 개발·e2e 에서는 늘 됐고, 릴리스에서만 넉 달 동안 조용히 전부 실패했다(일괄 변환은
// 사유도 버렸다). 2026-12-23 부터 앱은 AV1 코덱을 싣지 않고 **사용자의 ffmpeg** 로 굽는다(image_encode_avif — PNG 를 raw IPC 로
// 보내고 AVIF 를 raw 로 받는다). 이 스위트는 그 길이 **릴리스와 같은 조건에서** 도는지 본다. ffmpeg 가 없으면 건너뛴다.
//
// 창의 DEV 여부로 두 모드를 가른다(61-pdf.mjs 와 같은 구분):
//   dev 모드  (`__gpv.ui` 있음) — 변환 동선만. CSP 단언은 사유를 달고 skip(dev 창엔 CSP 가 없어 판정할 것이 없다).
//   prod 모드 (`__gpv` 없음 · `node tests/e2e/shard.mjs prod`) — 프로덕션 번들 + security.csp 가 걸린 실제 Tauri 창.
//             변환 동선 + "이 창에서 메인 스레드 WASM 은 실제로 거절된다"(양성 대조). 대조가 초록이어야 변환 성공이
//             "CSP 아래에서도 된다"는 뜻이 된다 — CSP 가 안 걸린 창이면 릴리스에서 되는지 알 수 없다.
//
// dev 훅을 쓰지 않는 이유: prod 번들에는 훅이 없다. 훅으로 돌리는 단언은 정작 문제가 난 환경에서 못 돈다.
//
// "내 사진은 안 된다"를 재현할 때: GPV_E2E_AVIF_FROM=<폴더> 를 주면 만든 그림 대신 그 폴더의 이미지(앞에서 30장까지)를
// 픽스처로 **복사해** 돌린다(원본 폴더는 건드리지 않는다). 예: 4032×3024 카메라 사진.
import { randomBytes } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { deflateSync } from "node:zlib";

export const name = "트리 이미지 → AVIF 일괄 변환 (릴리스 CSP 아래에서도 — prod 모드)";

const sleep = (ms) => new Promise((res) => setTimeout(res, ms));
const J = JSON.stringify;

async function poll(fn, ok, tries, ms) {
  let v;
  for (let i = 0; i < tries; i++) {
    v = await fn();
    if (ok(v)) return v;
    await sleep(ms);
  }
  return v;
}

// ── 픽스처 PNG(의존성 없이) ──────────────────────────────────────────────────────────────────────
const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});
function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function pngChunk(type, data) {
  const head = Buffer.alloc(4);
  head.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const tail = Buffer.alloc(4);
  tail.writeUInt32BE(crc32(body));
  return Buffer.concat([head, body, tail]);
}
/** 가로·세로 그라디언트 RGBA PNG — 단색이 아니라야 "인코더가 뭔가 했다"가 크기로 드러난다. */
function gradientPng(w, h, blue, alpha) {
  const stride = w * 4 + 1;
  const raw = Buffer.alloc(stride * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const o = y * stride + 1 + x * 4;
      raw[o] = Math.floor((x * 255) / w);
      raw[o + 1] = Math.floor((y * 255) / h);
      raw[o + 2] = blue;
      raw[o + 3] = alpha;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

/** ISO BMFF: [size(4)]['ftyp'][major brand(4)] — AVIF 는 major brand 가 'avif'(정지 영상). */
function isAvif(bytes) {
  return bytes.length > 32 && bytes.subarray(4, 8).toString("latin1") === "ftyp" && bytes.subarray(8, 12).toString("latin1") === "avif";
}

export async function run({ cdp, report: r, fix }) {
  const prod = !(await cdp.eval("!!window.__gpv?.ui").catch(() => false));
  if (prod) {
    const origin = await cdp.eval("location.origin").catch(() => null);
    // dev 훅도 없고 앱 프로토콜도 아니면 엉뚱한 앱·빌드에 붙은 것이다 — skip 이 아니라 실패.
    if (!r.check("(prod) 훅 없는 창의 origin 이 http://tauri.localhost 다", origin === "http://tauri.localhost", `origin=${origin}`)) return;
  }

  const tool = await cdp.try("video_tool_status", {});
  if (!tool.ok || !tool.r?.found) {
    r.skip("AVIF 일괄 변환", "ffmpeg 미발견 — 앱은 AV1 인코더를 싣지 않아 사용자의 ffmpeg 가 있어야 변환된다");
    return;
  }

  // 회차마다 다른 폴더 — 앞 회차가 남긴 .avif 가 있으면 "이미 있음(충돌)"으로 빠져 변환을 건너뛴다.
  const DIR = `gpv-avif-${randomBytes(3).toString("hex")}`;
  // 마지막 장은 카메라 사진 크기(12MP)다 — 사고가 난 입력이 4032×3024 JPG 25장이었다. 작은 그림만 재면 "큰 사진에서만
  // 죽는다"(시간 초과·메모리)를 못 본다. 행마다 같은 그라디언트라 PNG 는 작고 만드는 데 1초쯤 든다.
  const SIZES = [
    [96, 64],
    [320, 200],
    [4032, 3024],
  ];
  const from = process.env.GPV_E2E_AVIF_FROM;
  const samples = from
    ? readdirSync(from)
        .filter((n) => /\.(jpe?g|png|webp)$/i.test(n))
        .slice(0, 30)
    : null;
  if (samples && samples.length < 2) {
    r.check("GPV_E2E_AVIF_FROM 폴더에 이미지가 2장 이상", false, `${from}: ${J(samples)}`);
    return;
  }
  // [이름(확장자 뺀 것), 원본 확장자]
  const items = samples
    ? samples.map((n) => [n.slice(0, n.lastIndexOf(".")), n.slice(n.lastIndexOf(".") + 1)])
    : SIZES.map((_, i) => [`shot-${i + 1}`, "png"]);
  const stems = items.map(([stem]) => stem);
  const srcExt = Object.fromEntries(items);
  const rel = (stem) => `${DIR}/${stem}.${srcExt[stem]}`;
  const abs = (stem, ext = srcExt[stem]) => join(fix.repo, DIR, `${stem}.${ext}`);
  mkdirSync(join(fix.repo, DIR), { recursive: true });
  if (samples) for (const [stem, ext] of items) copyFileSync(join(from, `${stem}.${ext}`), abs(stem));
  // 둘째 장만 반투명 — 투명 채널이 실려 가는지 본다.
  else SIZES.forEach(([w, h], i) => writeFileSync(abs(stems[i]), gradientPng(w, h, 40 + i * 90, i === 1 ? 128 : 255)));
  const origSel = prod ? null : await cdp.eval("window.__gpv.ui.getState().selectedProjectId").catch(() => null);

  const ROW = (path, dir = false) => `[data-tree-row][data-tree-path=${J(path)}]${dir ? '[data-tree-isdir="1"]' : ""}`;
  const visible = (sel) => cdp.eval(`![...document.querySelectorAll(${J(sel)})].every((e) => e.offsetWidth === 0)`).catch(() => false);
  /** 보이는 첫 요소에 마우스 이벤트를 쏜다. `inner` 는 그 요소 안의 하위 선택자(폴더 행의 화살표). */
  const fire = (sel, type, init = {}, inner = null) =>
    cdp.eval(`(() => {
      let el = [...document.querySelectorAll(${J(sel)})].find((e) => e.offsetWidth > 0);
      if (el && ${J(inner)}) el = el.querySelector(${J(inner)});
      if (!el) return false;
      const b = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent(${J(type)}, { bubbles: true, cancelable: true, clientX: b.left + 12, clientY: b.top + b.height / 2, ...${J(init)} }));
      return true;
    })()`);

  try {
    // ── 트리에 픽스처 프로젝트를 띄운다 ──
    if (prod) {
      // 러너의 add_project 는 원시 invoke 라 화면의 프로젝트 목록 캐시가 모른다. dev 는 훅으로 알리지만 prod 엔 훅이
      // 없다 — 창을 다시 불러 목록을 처음부터 읽힌다(샤드 드라이버가 띄운 빈 앱이라 잃을 상태가 없다).
      await cdp._send("Page.reload", {});
      await sleep(1500);
    } else {
      await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(fix.projectId)})`);
      await cdp.eval(`window.__gpv.queryClient.invalidateQueries({ queryKey: ["dir"] })`).catch(() => {});
    }
    const ITEM = `[data-project-id=${J(fix.projectId)}]`;
    const item = await poll(() => visible(ITEM), (v) => v === true, 80, 250);
    if (!r.check("사이드바에 픽스처 프로젝트", item === true)) return;
    if (prod) await fire(ITEM, "click");

    const dirRow = await poll(() => visible(ROW(DIR, true)), (v) => v === true, 60, 250);
    if (!dirRow) {
      // 사용자의 dev 앱에 붙여 돌릴 때 파일 트리 패널을 접어 둔 경우 — 제품 결함이 아니다.
      const why = `트리에 ${DIR} 폴더 행이 보이지 않음(파일 트리 패널이 접혀 있으면 펴고 다시 돌려라)`;
      if (prod) r.check("트리에 픽스처 폴더 행", false, why);
      else r.skip("AVIF 일괄 변환", why);
      return;
    }
    // 화살표는 한 번 눌러도 펼친다(FileTreePanel 폴더 행) — 행 더블클릭 흉내보다 덜 흔들린다.
    await fire(ROW(DIR, true), "click", {}, "svg");
    const rows = await poll(
      async () => {
        const seen = [];
        for (const s of stems) seen.push(await visible(ROW(rel(s))));
        return seen;
      },
      (v) => v.every(Boolean),
      40,
      250,
    );
    if (!r.check(`폴더를 펼치면 이미지 ${stems.length}장이 보인다`, rows.every(Boolean), J(rows))) return;

    // ── 고르고(Ctrl+클릭 — 뷰어를 열지 않는다) 우클릭 → 일괄 변환 ──
    for (const s of stems) await fire(ROW(rel(s)), "click", { ctrlKey: true });
    await sleep(200);
    // 변환이 도는 동안 뜬 CSP 위반 — 워커가 막히면 변환 실패로도 드러나지만, 무엇이 막혔는지는 이것이 말해 준다.
    await cdp.eval(`(() => {
      window.__gpvAvifCsp = [];
      window.__gpvAvifCspOn = (e) => window.__gpvAvifCsp.push(e.effectiveDirective + " " + (e.blockedURI || e.sample || ""));
      document.addEventListener("securitypolicyviolation", window.__gpvAvifCspOn);
      return true;
    })()`);
    const tConvert = Date.now();
    await fire(ROW(rel(stems[0])), "contextmenu");
    const BATCH = String.raw`/AVIF.*일괄|all to AVIF/i`;
    const clicked = await poll(
      () =>
        cdp.eval(`(() => {
          const b = [...document.querySelectorAll("button")].find((x) => x.offsetWidth > 0 && ${BATCH}.test(x.textContent || ""));
          if (!b) return null;
          b.click();
          return b.textContent;
        })()`),
      (v) => !!v,
      20,
      150,
    );
    if (!r.check(`우클릭 메뉴에 "AVIF(으)로 일괄 변환" — 선택 ${stems.length}장에 대해`, !!clicked, J(clicked))) return;

    // ── 판정: 디스크 ──
    const made = await poll(
      () => stems.map((s) => (existsSync(abs(s, "avif")) ? readFileSync(abs(s, "avif")) : null)),
      (v) => v.every(Boolean),
      // 느린 회차에도 남게 넉넉히 — 빨리 끝나면 즉시 빠져나온다. 실제 사진(GPV_E2E_AVIF_FROM)은 내용이 복잡해 더 오래 걸린다.
      samples ? 4800 : 1200,
      250,
    );
    const toast = await cdp
      .eval(`[...document.querySelectorAll('[role="status"],[role="alert"],[data-toast]')].map((e) => e.textContent).join(" | ")`)
      .catch(() => "");
    r.check(
      `${stems.length}장 모두 .avif 로 저장됐다 — 실패 0 (설치본 v0.16.8 은 여기서 전부 실패했다)`,
      made.every(Boolean),
      `생성=${J(made.map((b) => (b ? b.length : null)))} · 폴더 ${readdirSync(join(fix.repo, DIR)).length}개 · 토스트=${J(toast.slice(0, 160))}`,
    );
    r.check(
      "저장된 파일이 진짜 AVIF 다(ftyp/avif) — 반증: 같은 판정이 원본 PNG 는 AVIF 가 아니라고 한다",
      made.every((b) => b && isAvif(b)) && !isAvif(readFileSync(abs(stems[0]))),
      J(made.map((b) => (b ? b.subarray(4, 12).toString("latin1") : null))),
    );
    if (!samples)
      r.check(
        "투명 채널(auxl)은 반투명한 둘째 장에만 실린다",
        made.every((b, i) => !!b && b.includes("auxl") === (i === 1)),
        J(made.map((b) => b?.includes("auxl") ?? null)),
      );
    const last = stems.length - 1;
    const srcBig = readFileSync(abs(stems[last])).length;
    r.check(
      `마지막 장(${samples ? "표본" : "4032×3024 — 카메라 사진 크기"})의 AVIF 가 비어 있지 않다(헤더만 쓴 파일이 아니다)`,
      !!made[last] && made[last].length > 1000,
      `avif ${made[last]?.length}B · 원본 ${srcBig}B · ${((Date.now() - tConvert) / 1000).toFixed(1)}s`,
    );

    const violations = await cdp.eval(`(() => {
      document.removeEventListener("securitypolicyviolation", window.__gpvAvifCspOn);
      return window.__gpvAvifCsp;
    })()`);
    r.check("변환하는 동안 페이지 CSP 위반 0", Array.isArray(violations) && violations.length === 0, J(violations));

    // ── 양성 대조: 이 창에 CSP 가 실제로 걸려 있나 ──
    // 빈 모듈(매직+버전 8바이트) 컴파일. CSP 가 막으면 CompileError, 아니면 Module.
    const wasm = await cdp.eval(
      `WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0])).then(() => "compiled", (e) => "refused: " + e.message)`,
    );
    if (prod) {
      r.check(
        "(prod 양성 대조) 이 창에는 CSP 가 실제로 걸려 있다(메인 스레드 WASM 컴파일이 거절된다) — 그 아래에서 위 변환이 됐다",
        typeof wasm === "string" && wasm.startsWith("refused"),
        String(wasm).slice(0, 200),
      );
    } else {
      r.skip(
        "(prod 양성 대조) 메인 스레드 WASM 컴파일 거절",
        `dev 창은 devUrl 을 직접 로드해 CSP 가 걸리지 않는다(여기선 ${String(wasm).slice(0, 40)}) — node tests/e2e/shard.mjs prod 에서만 판정한다`,
      );
    }
  } finally {
    await cdp.eval(`document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`).catch(() => {});
    rmSync(join(fix.repo, DIR), { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
    if (origSel) await cdp.eval(`window.__gpv.ui.getState().selectProject(${J(origSel)})`).catch(() => {});
  }
}
