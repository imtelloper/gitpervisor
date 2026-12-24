// 코드 편집기 아이콘 글꼴 — 이 창이 Monaco 의 원래 글꼴(codicon.ttf) 대신 우리 글꼴(src/assets/fonts/editor-icons.ttf)을 실제로 읽는가.
//
// 빌드의 검사(vite.config.ts gpvEditorIcons)는 "원래 글꼴이 번들에 없다"까지만 본다. 경로가 어긋나거나 CSP(font-src)에 막히면 찾기 창 ·
// 접기 단추의 아이콘이 네모로만 보이고 오류는 어디에도 안 뜬다 — dev 창에는 CSP 가 없으므로 prod 모드에서도 같은 단언을 돌린다(훅 없이).
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

export const name = "코드 편집기 아이콘 글꼴 (우리 글꼴이 실리고 읽힌다 — prod 모드도)";

const FONT = new URL("../../../src/assets/fonts/editor-icons.ttf", import.meta.url);
const sleep = (ms) => new Promise((res) => setTimeout(res, ms));

export async function run({ cdp, report: r }) {
  // Monaco 의 CSS 는 앱이 뜬 뒤 idle 때 미리 받는다(main.tsx preloadDiffViewer) — 느린 회차에서는 30초를 넘기기도 한다.
  let got = null;
  for (let i = 0; i < 240 && !got; i++) {
    got = await cdp
      .eval(`(async () => {
        for (const sheet of document.styleSheets)
          for (const rule of sheet.cssRules) {
            if (!(rule instanceof CSSFontFaceRule) || !/codicon/.test(rule.style.getPropertyValue("font-family"))) continue;
            const url = new URL(/url\\("?([^")]+)/.exec(rule.style.getPropertyValue("src"))[1], sheet.href || location.href).href;
            const faces = await document.fonts.load("16px codicon").catch((e) => [{ status: String(e) }]);
            const bytes = new Uint8Array(await (await fetch(url)).arrayBuffer());
            return { url, status: faces.map((f) => f.status), bytes: Array.from(bytes) };
          }
        return null;
      })()`)
      .catch(() => null);
    if (!got) await sleep(250);
  }
  if (!r.check("Monaco 의 아이콘 글꼴 선언(@font-face codicon)이 이 창에 있다", !!got, got ? "" : "60초 안에 안 나타남")) return;
  const sha = (b) => createHash("sha256").update(b).digest("hex").slice(0, 16);
  const [served, ours] = [sha(Buffer.from(got.bytes)), sha(readFileSync(FONT))];
  r.check("그 선언이 가리키는 파일이 editor-icons.ttf 와 바이트까지 같다", served === ours, `${got.url} · ${got.bytes.length}B ${served} / 원본 ${ours}`);
  r.check("이 창이 그 글꼴을 실제로 읽었다(CSP · 경로에 안 막힘)", got.status.length === 1 && got.status[0] === "loaded", JSON.stringify(got.status));
}
