// e2e 스위트 하나(기본은 88 채팅 보기)를 Linux(WebKitGTK) · macOS(WKWebView)의 실제 앱 창에서 돌린다 — 이 웹뷰들에는 CDP 가 없어 shard.mjs 가 못 몬다.
//   node tests/e2e/webkit.mjs <디버그 exe> <그림을 둘 폴더> [스위트 파일]
//
// 식은 페이지에 끼운 조각이 vite 에서 받아 평가하고, 마우스와 영문 키는 운영체제에 넣는다(xdotool · CGEvent) — 초점 · 겹침까지 진짜와 같다.
// 한글은 가상 키보드로 넣을 수 없어 execCommand 로 넣는다(Windows 판의 Input.insertText 와 같은 자리).
import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { createServer } from "vite";

import { Cdp } from "./lib/cdp.mjs";
import { createReport } from "./lib/report.mjs";

const [exe, out, suiteFile = "tests/e2e/suites/88-agent-chat.mjs"] = process.argv.slice(2);
const suite = await import(pathToFileURL(resolve(suiteFile)));
const MAC = process.platform === "darwin";
const J = JSON.stringify;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
mkdirSync(out, { recursive: true });

// ── 페이지 ↔ 여기 ────────────────────────────────────────────────────────────
const queue = [];
let waiter = null;
const answers = new Map();
const hand = () => {
  if (!waiter || !queue.length) return;
  waiter.end(J(queue.shift()));
  waiter = null;
};
const AGENT = `(async () => {
  if (window.__TAURI_INTERNALS__?.metadata?.currentWebview?.label !== "main") return;
  const done = (o) => fetch("/__gpv_done", { method: "POST", body: JSON.stringify(o) });
  for (;;) {
    try {
      const c = await (await fetch("/__gpv_next")).json();
      if (c.id) Promise.resolve().then(() => (0, eval)(c.expression)).then((value) => done({ id: c.id, value }), (e) => done({ id: c.id, error: String(e?.stack || e) }));
    } catch { await new Promise((r) => setTimeout(r, 300)); }
  }
})();`;
const bridge = {
  name: "gpv-webkit-e2e",
  transformIndexHtml: () => [{ tag: "script", children: AGENT, injectTo: "head-prepend" }],
  configureServer(server) {
    server.middlewares.use("/__gpv_next", (_req, res) => {
      waiter?.end("{}");
      waiter = res;
      hand();
      setTimeout(() => waiter === res && ((waiter = null), res.end("{}")), 15_000);
    });
    server.middlewares.use("/__gpv_done", (req, res) => {
      let body = "";
      req.on("data", (d) => (body += d)).on("end", () => {
        const o = JSON.parse(body);
        answers.get(o.id)?.(o);
        answers.delete(o.id);
        res.end();
      });
    });
  },
};
const cdp = new Cdp({
  send(text) {
    const { id, params } = JSON.parse(text);
    answers.set(id, (o) => {
      const result = "error" in o ? { exceptionDetails: { text: o.error } } : { result: { value: o.value } };
      cdp._ws.onmessage({ data: J({ id, result }) });
    });
    queue.push({ id, expression: params.expression });
    hand();
  },
});

// ── 입력 ─────────────────────────────────────────────────────────────────────
const osa = (script) => execFileSync("osascript", ["-l", "JavaScript", "-e", script], { encoding: "utf8", timeout: 30_000 }).trim();
const xdo = (...a) => execFileSync("xdotool", a, { encoding: "utf8", timeout: 30_000 }).trim();
const KEYS = { Enter: ["Return", 36], Escape: ["Escape", 53], Tab: ["Tab", 48] };
let origin = { x: 0, y: 0 };
const mouse = (type, x, y) => {
  const [px, py] = [Math.round(origin.x + x), Math.round(origin.y + y)];
  if (!MAC) return type === "mouseMoved" ? xdo("mousemove", "--sync", `${px}`, `${py}`) : xdo(type === "mousePressed" ? "mousedown" : "mouseup", "1");
  const kind = { mouseMoved: 5, mousePressed: 1, mouseReleased: 2 }[type];
  osa(`ObjC.import("CoreGraphics"); const e = $.CGEventCreateMouseEvent($(), ${kind}, { x: ${px}, y: ${py} }, 0); ${kind === 5 ? "" : "$.CGEventSetIntegerValueField(e, 1, 1);"} $.CGEventPost(0, e); delay(0.05)`);
};
const press = (key, shift) => {
  if (!MAC) return xdo("key", "--clearmodifiers", `${shift ? "shift+" : ""}${KEYS[key][0]}`);
  osa(`Application("System Events").keyCode(${KEYS[key][1]}${shift ? ', { using: "shift down" }' : ""})`);
};
const typeKeys = (text) => (MAC ? osa(`Application("System Events").keystroke(${J(text)})`) : xdo("type", "--delay", "20", "--", text));
const evaluate = cdp._send.bind(cdp);
cdp._send = async (method, p, o) => {
  if (method === "Runtime.evaluate") return evaluate(method, p, o);
  if (method === "Input.dispatchMouseEvent") mouse(p.type, p.x, p.y);
  else if (method === "Input.dispatchKeyEvent") p.type === "keyDown" && press(p.key, p.modifiers === 8);
  else if (method === "Input.insertText" && /^[\x20-\x7e]+$/.test(p.text)) typeKeys(p.text);
  else if (method === "Input.insertText") await cdp.eval(`document.execCommand("insertText", false, ${J(p.text)})`);
  else throw new Error(`이 다리에 없는 것: ${method}`);
  await sleep(60);
};
const shot = (name) => {
  const file = join(out, `${name}.png`);
  try {
    if (MAC) execFileSync("screencapture", ["-x", file]);
    else execFileSync("import", ["-window", "root", file]);
  } catch (e) {
    console.log(`  그림 실패 ${name}: ${e.message}`);
  }
};

// ── 앱 ───────────────────────────────────────────────────────────────────────
const data = mkdtempSync(join(tmpdir(), "gpv-e2e-webkit-"));
writeFileSync(join(data, "settings.json"), '{"settings":{"uiLanguage":"ko"}}');
const vite = await createServer({ configFile: "vite.config.ts", plugins: [bridge], logLevel: "warn" });
await vite.listen();
const app = spawn(exe, [], { stdio: ["ignore", "inherit", "inherit"], env: { ...process.env, GPV_DATA_DIR: data, GPV_WEBVIEW_DIR: join(data, "webview"), GPV_E2E_CDP_PORT: "29230" } });
app.on("exit", (code, signal) => console.log(`앱 끝남 ${code ?? signal}`));

let fail = 1;
try {
  let ready = 0;
  for (let i = 0; i < 180 && ready < 5; i++) {
    // 첫 회차에는 vite 가 의존성을 다시 묶으며 페이지를 새로 고친다 — 다섯 번 이어서 살아 있어야 시작한다.
    ready = (await evaluate("Runtime.evaluate", { expression: "!!(window.__gpv?.term && document.querySelector('#root')?.childElementCount)" }, { timeoutMs: 3000 }).catch(() => null))?.result?.result?.value ? ready + 1 : 0;
    await sleep(1000);
  }
  if (ready < 5) throw new Error("앱 화면이 뜨지 않았습니다");
  const win = (cmd) => cdp.invoke(`plugin:window|${cmd}`, { label: "main" });
  if (!(await win("is_maximized"))) await win("toggle_maximize");
  await win("set_focus");
  await sleep(1500);
  const pos = await win("inner_position");
  const dpr = await cdp.eval("devicePixelRatio");
  origin = MAC ? { x: pos.x / dpr, y: pos.y / dpr } : pos;
  // 창 관리자가 붙인 테두리만큼 어긋날 수 있다 — 한 번 움직여 보고 맞춘다.
  await cdp.eval(`window.addEventListener("mousemove", (e) => (window.__at = { x: e.clientX, y: e.clientY }), true)`);
  for (const at of [{ x: 400, y: 300 }, { x: 420, y: 320 }]) {
    mouse("mouseMoved", at.x, at.y);
    await sleep(400);
    const seen = await cdp.eval("window.__at");
    console.log("창", J({ pos, dpr, origin, at, seen, 크기: await cdp.eval("[innerWidth, innerHeight, screen.width, screen.height]"), ua: await cdp.eval("navigator.userAgent") }));
    if (seen) origin = { x: origin.x + at.x - seen.x, y: origin.y + at.y - seen.y };
  }
  // macOS 러너의 화면은 1024x768 이다 — 옆 패널을 접어 터미널 칸을 넓힌다(좁은 칸은 아래에서 따로 본다).
  const narrow = (await cdp.eval("innerWidth")) < 1200;
  shot("00-start");
  const report = createReport();
  let n = 0;
  const check = (name, ok, detail) => (shot(`${String(++n).padStart(2, "0")}${ok ? "" : "-FAIL"}`), console.log(`  [${n}]`), report.check(name, ok, detail));
  report.suite(suite.name);
  if (narrow) {
    const panels = '["gp:changes-collapsed", "gp:filetree-collapsed"]';
    await cdp.eval(`${panels}.forEach((k) => localStorage.setItem(k, "1"))`);
    console.log("접힘", await cdp.eval(`JSON.stringify(${panels}.map((k) => localStorage.getItem(k)))`));
    await cdp.eval("setTimeout(() => location.reload(), 100)");
    await sleep(8000);
  }
  await suite.run({ cdp, report: { ...report, check } }).catch((e) => check(`시험이 멈춤: ${e.stack}`, false));
  shot("99-end");
  const sum = report.summary();
  fail = sum.fail || sum.skip || !sum.pass ? 1 : 0;
} catch (e) {
  console.log(e.stack);
  shot("99-stopped");
} finally {
  app.kill();
  await sleep(1500);
  rmSync(data, { recursive: true, force: true });
}
process.exit(fail);
