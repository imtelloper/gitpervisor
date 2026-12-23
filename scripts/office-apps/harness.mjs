// 오피스 도구를 Tauri 없이 띄워 보는 시험 서버 — 앱과 같은 페이지(src-tauri/office-page) · 같은 CSP · 같은 파일(src-tauri/office-apps)을 준다.
// Rust 명령은 흉내 낸다: 열 문서는 --open, 저장은 --out 폴더에 쓴다. 앱에서의 실제 동작 확인을 대신하지는 않는다.
//
//   node scripts/office-apps/harness.mjs <sheetvisor|wordvisor|deckvisor> [--port 8790] [--open <파일>] [--out <폴더>] [--lang ko|en] [--theme dark|light]
//
// 페이지의 window.__calls 에 부른 명령이 차례로 쌓인다(저장한 바이트는 파일로).
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const tool = process.argv[2];
const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
};
const port = Number(arg("port", "8790"));
const open = arg("open", null);
const out = path.resolve(arg("out", path.join(os.tmpdir(), "office-apps-harness")));
const dist = path.join(ROOT, "src-tauri", "office-apps", tool);
const page = path.join(ROOT, "src-tauri", "office-page");
const manifest = JSON.parse(fs.readFileSync(path.join(dist, "manifest.json"), "utf8"));
fs.mkdirSync(out, { recursive: true });

// Rust 의 OFFICE_APP_CSP 와 같은 글자여야 한다(office_app.rs 의 테스트가 대조한다).
const CSP =
  "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data: blob:; media-src 'self' data: blob:; connect-src 'self' data: blob: ipc: http://ipc.localhost; form-action 'none'; frame-ancestors 'none'; base-uri 'none'";

// 이름표는 손으로 적은 대표 몇 개다(앱은 fontdb 로 OS 글꼴 전부를 읽는다).
const FONTS = [
  ["malgun.ttf", "Malgun Gothic", "Malgun Gothic", "MalgunGothic", "Regular"],
  ["malgunbd.ttf", "Malgun Gothic", "Malgun Gothic Bold", "MalgunGothicBold", "Bold"],
  ["arial.ttf", "Arial", "Arial", "ArialMT", "Regular"],
  ["arialbd.ttf", "Arial", "Arial Bold", "Arial-BoldMT", "Bold"],
  ["times.ttf", "Times New Roman", "Times New Roman", "TimesNewRomanPSMT", "Regular"],
  ["timesbd.ttf", "Times New Roman", "Times New Roman Bold", "TimesNewRomanPS-BoldMT", "Bold"],
  ["calibri.ttf", "Calibri", "Calibri", "Calibri", "Regular"],
  ["calibrib.ttf", "Calibri", "Calibri Bold", "Calibri-Bold", "Bold"],
  ["cour.ttf", "Courier New", "Courier New", "CourierNewPSMT", "Regular"],
]
  .map(([file, family, fullName, postscriptName, style], id) => ({ id, file: path.join("C:/Windows/Fonts", file), family, fullName, postscriptName, style, index: 0 }))
  .filter((f) => fs.existsSync(f.file));

const boot = {
  tool, app: manifest.app, lang: arg("lang", "ko"), theme: arg("theme", "light"), document: open && path.basename(open),
  fonts: FONTS.map(({ file: _file, ...f }) => f),
  uiFonts: FONTS.filter((f) => f.family === "Malgun Gothic").map((f) => ({ id: f.id, name: f.fullName, index: 0 })),
  text: { loading: "loading…", retry: "retry", saveAs: "save as", close: "close", saveCancelled: "not saved", saveFailed: "save failed:", openFailed: "open failed:", startFailed: "could not start" },
};
const MOCK = `
window.__calls = [];
window.__TAURI_INTERNALS__ = { invoke: async (cmd, args, options) => {
  window.__calls.push({ cmd, args: args instanceof Uint8Array ? { bytes: args.length } : args, headers: options?.headers });
  if (cmd === "office_app_boot") return ${JSON.stringify(boot)};
  if (cmd === "office_app_read_document") return (await fetch("/__document")).arrayBuffer();
  if (cmd === "office_app_save") {
    const r = await fetch("/__save", { method: "POST", body: args, headers: options.headers });
    if (!r.ok) throw new Error(await r.text());
    return true;
  }
  return null;
} };`;

const TYPES = { ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8", ".wasm": "application/wasm" };
const send = (res, body, type) => res.writeHead(200, { "content-type": type, "content-security-policy": CSP, "cache-control": "no-store" }).end(body);

http
  .createServer((req, res) => {
    const url = new URL(req.url, "http://x").pathname;
    const type = TYPES[path.extname(url)] ?? "application/octet-stream";
    if (req.method === "POST" && url === "/__save") {
      const chunks = [];
      req.on("data", (c) => chunks.push(c)).on("end", () => {
        const name = path.basename(decodeURIComponent(req.headers["gpv-name"]));
        fs.writeFileSync(path.join(out, name), Buffer.concat(chunks));
        console.log(`saved ${path.join(out, name)} save-as=${req.headers["gpv-save-as"]} export=${req.headers["gpv-export"]}`);
        res.writeHead(204).end();
      });
    } else if (url === "/" || url === `/${tool}/index.html`) {
      send(res, fs.readFileSync(path.join(page, "index.html"), "utf8").replace("<head>", '<head><script src="/__mock.js"></script>'), TYPES[".html"]);
    } else if (url === "/__mock.js") send(res, MOCK, type);
    else if (url === "/__document" && open) send(res, fs.readFileSync(open), type);
    else if (url === "/page/host.js" || url === "/page/host.css") send(res, fs.readFileSync(path.join(page, path.basename(url))), type);
    else if (url === `/${tool}/app.js` || (/^\/[a-z]+\/snippet-\d+\.js$/.test(url) && fs.existsSync(path.join(dist, path.basename(url))))) send(res, fs.readFileSync(path.join(dist, path.basename(url))), type);
    else if (url === `/${tool}/app.wasm`) send(res, zlib.brotliDecompressSync(fs.readFileSync(path.join(dist, "app.wasm.br"))), type);
    else if (/^\/fonts\/\d+$/.test(url) && FONTS.some((f) => f.id === Number(url.slice(7)))) send(res, fs.readFileSync(FONTS.find((f) => f.id === Number(url.slice(7))).file), "font/ttf");
    else res.writeHead(404).end();
  })
  .listen(port, "127.0.0.1", () => console.log(`${tool} http://127.0.0.1:${port}/  (saves go to ${out})`));
