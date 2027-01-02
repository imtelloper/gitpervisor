// 함께 싣는 편집기 실행 파일을 실제로 띄워 본다 — 창이 뜨는지, 사진을 여는지, 화면이 그려지는지, 끝나는지. 개발기가 Windows 뿐이라
// macOS · Linux 판은 빌드만 되고 한 번도 띄워 보지 못했다. native-editors.yml · figvisor.yml 이 빌드한 자리에서 부른다.
//
//   node scripts/native-editor-smoke.mjs <figvisor|filmvisor|pdfvisor> <실행 파일> <갈무리를 둘 폴더>
//
// SMOKE_FFMPEG 에 FFmpeg 의 경로를 주면(scripts/pinned-ffmpeg.mjs) 켜 둔 창이 새로 받거나 바꾼 FFmpeg 를 따라가는지도 본다.
// 앱의 자동화 통로(--control, 127.0.0.1)로 몬다. 견본은 여기서 만든다(macOS 의 HEIC 는 그 Mac 의 sips 가 만든다).
// Linux 는 화면이 없으면 xvfb-run(X11) 이나 scripts/wayland-headless.sh(Wayland) 아래에서 부른다.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { crc32, deflateSync, inflateSync } from "node:zlib";

const [editor, exeArg, outArg] = process.argv.slice(2);
const UPSTREAM = { figvisor: "FIGCRAFT", filmvisor: "FILMCRAFT", pdfvisor: "PDFCRAFT" }[editor];
if (!UPSTREAM || !exeArg || !outArg) {
  console.error("usage: node scripts/native-editor-smoke.mjs <figvisor|filmvisor|pdfvisor> <exe> <out dir>");
  process.exit(2);
}
const exe = resolve(exeArg);
const out = resolve(outArg);
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(tmpdir(), `${editor}-smoke-`));
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const say = (...line) => console.log(`[${editor}]`, ...line);

function pngChunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const chunk = Buffer.alloc(body.length + 8);
  chunk.writeUInt32BE(data.length, 0);
  body.copy(chunk, 4);
  chunk.writeUInt32BE(crc32(body), body.length + 4);
  return chunk;
}

function rgbaPng(width, height, pixelAt) {
  const rows = Buffer.alloc(height * (1 + width * 4));
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) rows.set(pixelAt(x, y), y * (1 + width * 4) + 1 + x * 4);
  }
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 6, 0, 0, 0], 8);
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    pngChunk("IHDR", head),
    pngChunk("IDAT", deflateSync(rows)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

/** 왼쪽 위 빨강 · 오른쪽 위 초록 · 왼쪽 아래 파랑 · 오른쪽 아래 투명. 뒤집히거나 투명을 잃으면 갈무리에서 보인다. */
const quadrantsPng = (width, height) =>
  rgbaPng(width, height, (x, y) => {
    const shade = 155 + Math.floor((100 * x) / width);
    const [right, bottom] = [x >= width / 2, y >= height / 2];
    return right && bottom ? [0, 0, 0, 0] : [!right && !bottom ? shade : 0, right ? shade : 0, bottom ? shade : 0, 255];
  });

/** 8비트 RGB · RGBA PNG 의 크기와 색마다의 화소 수(열쇠는 0xRRGGBB). 색이 몇 없으면 빈 창 · 한 색 창이다. */
function countPngColors(png) {
  const [width, height, depth, type] = [png.readUInt32BE(16), png.readUInt32BE(20), png[24], png[25]];
  const bytes = { 2: 3, 6: 4 }[type];
  if (depth !== 8 || !bytes) throw new Error(`screenshot is PNG depth ${depth} type ${type}`);
  const idat = [];
  for (let at = 8; at < png.length; at += 12 + png.readUInt32BE(at)) {
    if (png.toString("latin1", at + 4, at + 8) === "IDAT") idat.push(png.subarray(at + 8, at + 8 + png.readUInt32BE(at)));
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bytes;
  let above = Buffer.alloc(stride);
  const colors = new Map();
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (stride + 1)];
    const row = Buffer.from(raw.subarray(y * (stride + 1) + 1, (y + 1) * (stride + 1)));
    for (let i = 0; i < stride; i += 1) {
      const [a, b, c] = [i >= bytes ? row[i - bytes] : 0, above[i], i >= bytes ? above[i - bytes] : 0];
      const p = a + b - c;
      const [pa, pb, pc] = [Math.abs(p - a), Math.abs(p - b), Math.abs(p - c)];
      const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      row[i] += [0, a, b, (a + b) >> 1, paeth][filter];
    }
    for (let i = 0; i < stride; i += bytes) {
      const color = row.readUIntBE(i, 3);
      colors.set(color, (colors.get(color) ?? 0) + 1);
    }
    above = row;
  }
  return { width, height, colors };
}

const freePort = () =>
  new Promise((done, fail) => {
    const server = createServer().once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });

const token = randomBytes(32).toString("hex");
const port = await freePort();
const data = join(work, "data");
mkdirSync(data);
const ffmpegFile = join(work, "ffmpeg-path.txt");
const args = {
  figvisor: ["--fresh", "--control", `${port}`],
  // --control-input-only 를 넣으면 운영체제의 키를 버려 붙여넣기를 볼 수 없다.
  filmvisor: ["--control", `${port}`, "--empty", "--no-recover", "--data-dir", data],
  pdfvisor: ["--control", `${port}`],
}[editor];
const app = spawn(exe, args, {
  env: {
    ...process.env,
    RUST_BACKTRACE: "1",
    // 한국어 화면도 같이 본다 — 글꼴을 싣지 않아 그 컴퓨터의 한국어 글꼴로 그린다. macOS 는 이 값을 읽지 않으므로 워크플로가 시스템 언어를 바꾼다.
    LC_ALL: "ko_KR.UTF-8",
    [`${UPSTREAM}_CONTROL_TOKEN`]: token,
    [`${UPSTREAM}_DATA_DIR`]: data,
    [`${UPSTREAM}_CONFIG_DIR`]: data,
    [`${UPSTREAM}_CONTROL_DIR`]: data,
    GITPERVISOR_FFMPEG_FILE: ffmpegFile,
  },
  stdio: ["ignore", "pipe", "pipe"],
});
let printed = "";
for (const stream of [app.stdout, app.stderr]) stream.on("data", (text) => (printed += text));
let ended = null;
app.on("error", (error) => (ended = `${error}`));
app.on("exit", (code, signal) => (ended = signal ?? `code ${code}`));

const connectOnce = () =>
  new Promise((done) => {
    const s = createConnection({ host: "127.0.0.1", port }, () => done(s));
    s.once("error", () => done(null));
  });

let socket;
let nextId = 0;
const waiting = new Map();

/** 답하는 창이 나올 때까지 붙는다. GPU 가 없는 컴퓨터에서는 앱이 다른 그래픽으로 자신을 다시 띄우므로(새 프로세스, 같은 포트) 한 번 붙은
 *  연결이 답 없이 끊길 수 있다. */
async function connect() {
  let why = "the control port never opened";
  for (const until = Date.now() + 180_000; Date.now() < until; await sleep(500)) {
    if (ended !== null && ended !== "code 0") throw new Error(`the app ended before its window answered (${ended})`);
    socket = await connectOnce();
    if (!socket) continue;
    let buffered = "";
    socket.setEncoding("utf8").on("data", (text) => {
      const lines = (buffered + text).split("\n");
      buffered = lines.pop();
      for (const line of lines.filter(Boolean)) {
        const reply = JSON.parse(line);
        waiting.get(reply.id)?.(reply);
        waiting.delete(reply.id);
      }
    });
    socket.on("error", () => {}); // 바로 뒤에 close 가 온다
    socket.on("close", () => {
      for (const answer of waiting.values()) answer({ error: "the connection closed" });
      waiting.clear();
    });
    try {
      if (editor !== "figvisor") await call("auth", { token }, 60);
      await call(editor === "pdfvisor" ? "ui.state" : "ui.inspect", {}, 60); // auth 는 창이 없어도 답한다
      return;
    } catch (error) {
      why = error.message;
      socket.destroy();
    }
  }
  throw new Error(`no window answered in 180 s: ${why}`);
}

/** 요청 하나를 보내고 result 를 돌려준다. 앱이 거절하면 던진다. Windows 의 Figvisor 는 5초 동안 조용한 연결을 끊는다(업스트림의
 *  control_server.rs 가 첫 요청 뒤 늘린 시간 제한이 복제한 소켓에는 걸리지 않는다). 그때는 다시 붙는다. */
async function call(method, params = {}, seconds = 90) {
  if (socket.destroyed) await connect();
  const id = (nextId += 1);
  return new Promise((done, fail) => {
    const timer = setTimeout(() => fail(new Error(`${method}: no answer in ${seconds} s`)), seconds * 1000);
    waiting.set(id, (reply) => {
      clearTimeout(timer);
      if (reply.ok) done(reply.result);
      else fail(new Error(`${method}: ${JSON.stringify(reply.error ?? reply)}`));
    });
    // Figvisor 는 요청마다 token 을 보고, 나머지 둘은 연결마다 auth 한 번이다.
    socket.write(`${JSON.stringify({ id, method, params, ...(editor === "figvisor" ? { token } : {}) })}\n`);
  });
}
const run = (command, params = {}, seconds) => call("engine.execute", { command, params }, seconds);

async function screenshot(name) {
  const path = join(out, `${editor}-${name}.png`);
  // 갈무리를 기다리는 사이 문서가 바뀌면 앱이 거절한다. 느린 Intel Mac 러너에서 막 연 프로젝트가 그때 떴다(2026-12-30).
  for (let left = 3; ; left -= 1) {
    try {
      await call("ui.screenshot", { path });
      break;
    } catch (error) {
      if (left === 0 || !error.message.includes("the document changed while the capture was queued")) throw error;
      await sleep(2000);
    }
  }
  const { width, height, colors } = countPngColors(readFileSync(path));
  say(`screenshot ${name}: ${width}x${height}, ${colors.size} colours`);
  if (width < 400 || height < 300 || colors.size < 100) throw new Error(`screenshot ${name} looks blank`);
  return colors;
}

const png = join(work, "quadrants.png");
writeFileSync(png, quadrantsPng(640, 480));
const pictures = [png];
if (process.platform === "darwin") {
  // JPEG XL 은 운영체제(macOS 14 이상)가 푼다. 왼쪽 주황 · 오른쪽 보라 640×480 을 libjxl 로 만든 것이다(sips 는 쓰지 못한다).
  const jxl = join(work, "two-colours.jxl");
  writeFileSync(jxl, Buffer.from("/wr4PhAJCAIBAIQAAABABETAAjxABCwASxiLFQDUiBtj3Lh7gRAAAAmAJsABiN4AhEeAgc8HAIAFk1obANAEM75zhrtSPChkkwFDhPO0oQlmfOcMd6V4UMgmAwMQoLVlpXhQyCYDYxlSAjC+c4a7UjwoZJMBs0ckABCGbXznDHeleFDIJgMDEE4acCNsUMgmAw==", "base64"));
  pictures.push(jxl);
  const heic = join(work, "quadrants.heic");
  execFileSync("sips", ["-s", "format", "heic", png, "--out", heic], { stdio: "inherit" });
  pictures.push(heic);
}

// 파일 관리자에서 복사한 파일을 실제 키로 붙여 본다. 2026-12-27 까지 Figvisor 는 Windows · Linux 에서, Pdfvisor 는 키를 짧게 누르면 안 됐는데
// 시험은 초록이었다 — 클립보드에 파일이 든 상태와 진짜 키 누름은 여기서만 만난다. Windows 는 쓰는 사람의 클립보드를 덮으므로 CI 에서만 한다.
const WAYLAND = process.platform === "linux" && Boolean(process.env.WAYLAND_DISPLAY);
const JPEG_XL = { orange: [240, 140, 20], violet: [120, 40, 200] };
const COPIED = { magenta: [230, 20, 190], teal: [10, 190, 170] };

function powershell(script) {
  const env = { ...process.env };
  delete env.PSModulePath; // PowerShell 7 아래에서 불리면 그쪽 모듈을 읽다 실패한다
  execFileSync("powershell.exe", ["-NoProfile", "-Command", script], { env, stdio: "inherit", timeout: 60_000 });
}

/** 탐색기 · Finder · 노틸러스가 하는 대로 클립보드에 파일을 둔다. */
async function copyFiles(paths) {
  if (process.platform === "win32") {
    powershell(`Set-Clipboard -LiteralPath ${paths.map((path) => `'${path.replaceAll("'", "''")}'`).join(",")}`);
  } else if (process.platform === "darwin") {
    // Finder 처럼 붙이는 동안 떠 있는다 — 바로 끝나는 osascript 는 셋 가운데 하나만 남겼다(macOS 26, 2026-12-29).
    const script = `ObjC.import("AppKit"); const pb = $.NSPasteboard.generalPasteboard; pb.clearContents;
      pb.writeObjects($(${JSON.stringify(paths)}.map((path) => {
        const item = $.NSPasteboardItem.alloc.init;
        item.setStringForType($.NSURL.fileURLWithPath(path).absoluteString, "public.file-url");
        return item;
      })));
      delay(20);`;
    spawn("osascript", ["-l", "JavaScript", "-e", script], { stdio: ["ignore", "ignore", "inherit"] });
    const look = `ObjC.import("AppKit"); const items = $.NSPasteboard.generalPasteboard.pasteboardItems.js || [];
      items.map((item) => ObjC.unwrap(item.stringForType("public.file-url"))).filter(Boolean).join("\\n");`;
    let there = [];
    for (let tries = 0; there.length < paths.length && tries < 20; tries += 1) {
      await sleep(500);
      const seen = execFileSync("osascript", ["-l", "JavaScript", "-e", look], { encoding: "utf8" });
      there = seen.split("\n").filter((url) => paths.some((path) => url.endsWith(encodeURI(basename(path)))));
    }
    if (there.length !== paths.length) throw new Error(`only ${there.length} of ${paths.length} files reached the clipboard`);
  } else {
    const input = paths.map((path) => `${pathToFileURL(path)}\r\n`).join("");
    // wl-copy 는 노틸러스처럼 같은 내용을 글로도 내놓고, xclip 은 파일 목록만 둔다.
    const [tool, ...toolArgs] = WAYLAND ? ["wl-copy", "-t", "text/uri-list"] : ["xclip", "-selection", "clipboard", "-t", "text/uri-list"];
    execFileSync(tool, toolArgs, { input, stdio: ["pipe", "ignore", "inherit"] });
  }
}

/** 창을 앞에 두고 운영체제의 키로 붙여넣기를 누른다. 앱이 자신을 다시 띄웠을 수 있어 PID 가 아니라 이름으로 찾는다. */
function pressPaste() {
  if (process.platform === "win32") {
    powershell(`$ErrorActionPreference = 'Stop'
      Add-Type -AssemblyName Microsoft.VisualBasic, System.Windows.Forms
      $app = Get-Process | Where-Object { $_.ProcessName -like '${editor}*' -and $_.MainWindowHandle -ne 0 } | Select-Object -First 1
      [Microsoft.VisualBasic.Interaction]::AppActivate($app.Id)
      Start-Sleep 1
      [System.Windows.Forms.SendKeys]::SendWait('^v')`);
  } else if (process.platform === "darwin") {
    const script = `tell application "System Events"
      set frontmost of (first process whose name contains "${editor}") to true
      delay 1
      keystroke "v" using command down
    end tell`;
    execFileSync("osascript", ["-e", script], { stdio: "inherit", timeout: 60_000 });
  } else if (WAYLAND) {
    // 창 하나뿐이라 그것이 앞에 있다. 자판이 없던 화면이라 앱이 새 자판을 알아볼 때까지 기다렸다 누른다.
    execFileSync("wtype", ["-s", "1000", "-M", "ctrl", "v", "-m", "ctrl", "-s", "500"], { stdio: "inherit", timeout: 60_000 });
  } else {
    const windows = execFileSync("xdotool", ["search", "--onlyvisible", "--name", "."], { encoding: "utf8" }).trim().split("\n");
    execFileSync("xdotool", ["windowfocus", "--sync", windows.at(-1), "key", "ctrl+v"], { stdio: "inherit", timeout: 60_000 });
  }
}

/** 갈무리에 그 색이 보여야 한다. 창의 색 공간에 따라 조금 달라진다(macOS). */
/** 갈무리에서 그 색에 가까운 화소의 수. */
function count(colors, wanted) {
  let pixels = 0;
  for (const [color, many] of colors) if ([16, 8, 0].every((shift, i) => Math.abs(((color >> shift) & 255) - wanted[i]) < 45)) pixels += many;
  return pixels;
}

function expectColours(what, colors, wantedByName) {
  for (const [name, wanted] of Object.entries(wantedByName)) {
    const pixels = count(colors, wanted);
    say(`${what} ${name}: ${pixels} pixels`);
    if (pixels < 300) throw new Error(`the ${what} ${name} picture is not on the screen`);
  }
}

/** 그림 둘과 글 파일 하나를 복사해 붙이면 두 그림이 보여야 한다. */
async function pasteCopiedFiles() {
  if (process.platform === "win32" && !process.env.CI) return;
  const files = Object.entries(COPIED).map(([name, color]) => {
    const path = join(work, `copied ${name}.png`);
    writeFileSync(path, rgbaPng(240, 160, () => [...color, 255]));
    return path;
  });
  const notes = join(work, "notes.txt");
  writeFileSync(notes, "not a picture");
  await copyFiles([...files, notes]);
  pressPaste();
  await sleep(3000);
  if (editor === "figvisor") await call("ui.menu.invoke", { id: "view.zoomFit" });
  await sleep(1500);
  expectColours("pasted", await screenshot("pasted"), COPIED);
}

/** 그 Mac 의 시스템 글꼴로 한글을 그린 그림을 열고, 운영체제의 글자 인식(Vision)이 읽은 낱말을 문서에서 찾는다. Windows · Linux 러너에는
 *  한국어 인식이 깔려 있지 않다. */
async function recognizeKorean() {
  if (process.platform !== "darwin") return;
  const path = join(work, "korean.png");
  const draw = `ObjC.import("AppKit");
    const image = $.NSImage.alloc.initWithSize($.NSMakeSize(1400, 400));
    image.lockFocus;
    $.NSColor.whiteColor.set;
    $.NSRectFill($.NSMakeRect(0, 0, 1400, 400));
    const look = $.NSDictionary.dictionaryWithObjectForKey($.NSFont.systemFontOfSize(80), $.NSFontAttributeName);
    $("대한민국 서울특별시").drawAtPointWithAttributes($.NSMakePoint(60, 150), look);
    image.unlockFocus;
    const rep = $.NSBitmapImageRep.imageRepWithData(image.TIFFRepresentation);
    rep.representationUsingTypeProperties(4, $.NSDictionary.dictionary).writeToFileAtomically(${JSON.stringify(path)}, true);`; // 4 = PNG
  execFileSync("osascript", ["-l", "JavaScript", "-e", draw], { stdio: "inherit" });
  await call("ui.set", { key: "language", value: "ko" });
  await call("ui.open", { path });
  await sleep(3000);
  await call("ui.command", { id: "ocr.recognize" });
  await sleep(1500);
  const labels = async (query) => (await call("ui.inspect", query)).widgets;
  const start = (await labels({ role: "Button" })).findLast((button) => button.label === "텍스트 인식");
  await call("ui.click", { id: start.id });
  await sleep(8000);
  await screenshot("recognized");
  for (const word of ["대한민국", "서울특별시"]) {
    await call("ui.set", { key: "find", value: word });
    await sleep(1500);
    const answer = (await labels({})).map((widget) => widget.label).find((label) => /^\d+\/\d+$|일치 항목 없음/.test(label));
    say(`find ${word}: ${answer}`);
    if (answer !== "1/1") throw new Error(`the recognized page has no ${word}: ${answer}`);
  }
  await call("ui.open", { path: pictures[0] }); // 찾기 막대가 열린 문서에 있으면 다음 키가 그 글 상자로 간다
  await sleep(1500);
}

/** 가져오기는 못 읽은 것이 있어도 성공하고 까닭만 errors 에 담는다(「AAC sound is not supported …」). 여기서는 그것도 실패다. */
async function importIntoFilmvisor(paths) {
  const result = await run("file.import", { paths });
  say("imported", JSON.stringify(result));
  if (result.errors.length) throw new Error(`import: ${result.errors.join(" / ")}`);
}

/** 열린 시퀀스의 1초를 내보내고 그 파일의 경로를 준다. */
async function exportSecond(name, settings) {
  const path = join(work, name);
  const range = { range: "custom", startSeconds: 2, endSeconds: 3 }; // 첫 1초는 검은 화면에서 밝아진다
  const { job } = await run("file.exportMedia", { path, ...settings, ...range, wait: false });
  let state;
  for (let tries = 0; tries < 240; tries += 1) {
    state = (await run("jobs.list")).find((entry) => entry.id === job);
    if (!state || state.finished) break;
    await sleep(500);
  }
  say("exported", name, JSON.stringify(state));
  if (!existsSync(path) || statSync(path).size < 10_000) throw new Error(`the export left no movie: ${name} ${JSON.stringify(state)}`);
  return path;
}

/** 켜 둔 창이 Gitpervisor 가 그 파일(commands/bundled_editor.rs)에 적어 주는 FFmpeg 를 따라가는가: 아직 받지 않은 것 · FFmpeg 가 아닌 것을 고른
 *  것 · 쓸 수 있는 것을 차례로 적고, 그때마다 새 파일을 연다. 색 하나짜리다. */
async function followFfmpeg() {
  const real = process.env.SMOKE_FFMPEG;
  if (!real) return;
  const stages = [
    ["missing", join(work, "ffmpeg"), { yellow: [255, 255, 0] }],
    ["useless", process.platform === "win32" ? "C:\\Windows\\System32\\where.exe" : "/usr/bin/true", { cyan: [0, 255, 255] }],
    ["real", real, { pink: [255, 0, 255] }],
  ];
  for (const [index, [stage, ffmpeg, wanted]] of stages.entries()) {
    const [[color, rgb]] = Object.entries(wanted);
    const path = join(work, `${color}.${editor === "filmvisor" ? "ts" : "exr"}`);
    const drawn = `color=c=0x${Buffer.from(rgb).toString("hex")}:size=320x200:rate=25`;
    if (editor === "filmvisor") {
      execFileSync(real, ["-v", "error", "-f", "lavfi", "-i", drawn, "-t", "1", "-c:v", "mpeg2video", "-q:v", "2", path]);
    } else {
      execFileSync(real, ["-v", "error", "-f", "lavfi", "-i", `${drawn},format=gbrpf32`, "-frames:v", "1", path]);
      // 꼭 있어야 하는 칸 하나를 모르는 이름으로 바꾼다 — macOS 는 OpenEXR 을 스스로 열지만 이런 것은 거절하고, FFmpeg 는 그 칸을 보지 않는다.
      writeFileSync(path, readFileSync(path, "latin1").replace("screenWindowWidth\0", "screenWindowWidtX\0"), "latin1");
    }
    writeFileSync(ffmpegFile, ffmpeg);
    const opening = {
      figvisor: () => run("image.place", { path, x: index * 700, y: 1400, width: 640, height: 400 }),
      filmvisor: () => run("file.import", { paths: [path] }),
      pdfvisor: () => call("ui.open", { path }),
    }[editor];
    say(`FFmpeg ${stage}:`, await opening().then(JSON.stringify, (error) => error.message));
    let opened = false;
    for (let left = stage === "real" ? 6 : 1; left > 0 && !opened; left -= 1) {
      await sleep(3000);
      if (editor === "figvisor") await call("ui.menu.invoke", { id: "view.zoomFit" });
      await sleep(500);
      const pixels = count(await screenshot(`ffmpeg-${stage}`), rgb);
      // Filmvisor 의 데모에는 온갖 색이 있다. 못 읽은 영상은 프로젝트에 들어오지 않는다.
      opened = editor === "filmvisor" ? JSON.stringify(await run("project.items")).includes(basename(path)) : pixels >= 300;
      say(`${color}: ${pixels} pixels, ${opened ? "opened" : "not opened"}`);
    }
    if (opened !== (stage === "real")) throw new Error(`with the ${stage} FFmpeg the ${color} file ${opened ? "opened" : "did not open"}`);
  }
}

// Linux 러너에는 그래픽 드라이버의 코덱이 없다. Filmvisor 는 켜 둔 채 받은 FFmpeg 로 내보내기까지 한다.
const ffmpegFirst = editor === "filmvisor" && process.platform === "linux";

const scenarios = {
  async figvisor() {
    await run("file.new");
    for (const [index, path] of pictures.entries()) {
      say("placed", JSON.stringify(await run("image.place", { path, x: index * 700, y: 0, width: 640, height: 480 })));
    }
    await call("ui.menu.invoke", { id: "view.zoomFit" });
    await sleep(1500);
    const colors = await screenshot("pictures");
    if (process.platform === "darwin") expectColours("JPEG XL", colors, JPEG_XL);
    await pasteCopiedFiles();
  },
  async filmvisor() {
    await run("prefs.set", { key: "general.interfaceLanguage", value: "ko" });
    await importIntoFilmvisor(pictures);
    await sleep(2000);
    await screenshot("pictures");
    await pasteCopiedFiles();
    await run("file.openDemoProject");
    await sleep(2000);
    await screenshot("demo");
    const ffmpeg = process.env.FILMVISOR_FFMPEG ?? (ffmpegFirst ? process.env.SMOKE_FFMPEG : undefined);
    // 이 컴퓨터의 인코더로, 없으면 그 FFmpeg 로 1초를 내보내고 그 파일을 다시 연다. 둘 다 없는 컴퓨터는 까닭만 남긴다.
    const h264 = (await run("export.formats")).find((format) => format.id === "h264");
    if (!h264?.available) {
      say("no H.264 encoder here:", h264?.reason);
      return;
    }
    const movies = [await exportSecond("demo.mp4", { format: "h264" })];
    if (process.platform !== "win32") {
      // 화질 기준 H.264 는 까닭을 적고 거절하는 Mac 이 있다(사용자의 FFmpeg 가 없을 때): 나온 것만 다시 연다.
      const more = [
        ["quality.mp4", { format: "h264", crf: 23 }],
        ["hevc.mp4", { format: "hevc" }],
        ["hevc-quality.mp4", { format: "hevc", crf: 23 }],
      ];
      for (const [name, settings] of more) {
        await exportSecond(name, settings).then(
          (path) => movies.push(path),
          (error) => {
            if (ffmpeg) throw error; // FFmpeg 가 있으면 거절할 까닭이 없다
            say("declined:", error.message);
          },
        );
      }
    }
    if (ffmpeg) {
      // HDR 은 10비트로만 나간다. ARM Linux 가 받던 앞선 FFmpeg 는 x265 가 8비트뿐이라 여기서 막혔다.
      await run("sequence.colorSettings", { workingSpace: "rec2100-pq" });
      const hdr = await exportSecond("hdr.mp4", { format: "hevc" });
      const { stderr } = spawnSync(ffmpeg, ["-hide_banner", "-i", hdr], { encoding: "utf8" });
      const picture = stderr.split("\n").find((line) => line.includes(": Video: "));
      say("hdr:", picture);
      if (!/yuv420p10le.*smpte2084/.test(picture)) throw new Error(`the HDR export is not one: ${picture}`);
      movies.push(hdr);
    }
    await importIntoFilmvisor(movies); // 제 손으로 쓴 그림과 소리를 다시 읽지 못하면 이 컴퓨터의 코덱 연결이 고장난 것이다
    await sleep(2000);
    await screenshot("reimported");
  },
  async pdfvisor() {
    for (const path of pictures) {
      await call("ui.open", { path });
      await sleep(3000);
      const colors = await screenshot(path.split(".").pop());
      if (path.endsWith(".jxl")) expectColours("JPEG XL", colors, JPEG_XL);
    }
    await recognizeKorean();
    await pasteCopiedFiles();
  },
};

/** 앱이 남긴 패닉. 로그 폴더와 표준 출력을 본다. */
function panics() {
  const logs = readdirSync(data, { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile() && /\.(log|txt)$/.test(entry.name))
    .map((entry) => readFileSync(join(entry.parentPath, entry.name), "utf8"));
  return [printed, ...logs].flatMap((text) => text.split("\n")).filter((line) => /panicked at/.test(line));
}

let failure = null;
try {
  await connect();
  await sleep(2000);
  if (ffmpegFirst) await followFfmpeg();
  await scenarios[editor]();
  if (!ffmpegFirst) await followFfmpeg();
  // 저장하지 않은 문서가 있으면 되묻고 떠 있는 것이 맞다(Pdfvisor). 그때는 아래에서 내린다.
  const asked = await call(editor === "pdfvisor" ? "ui.quit" : "app.quit").catch((error) => `${error}`);
  say("quit", JSON.stringify(asked));
  if (!asked?.needs_confirmation) {
    // 자신을 다시 띄운 앱은 내 자식이 아니라서 포트로 본다.
    for (let tries = 0; tries < 40 && (await connectOnce().then((s) => s?.destroy())); tries += 1) await sleep(500);
    if (await connectOnce()) throw new Error("the app was still running 20 s after quit");
  }
  for (let tries = 0; ended === null && !asked?.needs_confirmation && tries < 20; tries += 1) await sleep(500);
  if (ended !== null && ended !== "code 0") throw new Error(`the app ended with ${ended}`);
} catch (error) {
  failure = error;
  // 앱의 갈무리에는 운영체제가 띄운 창(권한 묻기 등)이 없다.
  if (process.platform === "darwin") spawnSync("screencapture", ["-x", join(out, `${editor}-whole-screen.png`)]);
}
if (ended === null) app.kill("SIGKILL");
for (let tries = 0; ended === null && tries < 20; tries += 1) await sleep(250);
const panicked = panics();
if (failure || panicked.length) {
  console.error(printed.slice(-6000));
  for (const line of panicked) console.error(line);
  console.error(`::error title=${editor}::smoke run failed: ${failure?.message ?? panicked[0]}`);
}
rmSync(work, { recursive: true, force: true, maxRetries: 5 });
process.exit(failure || panicked.length ? 1 : 0);
