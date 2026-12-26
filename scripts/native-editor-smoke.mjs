// 함께 싣는 편집기 실행 파일을 실제로 띄워 본다 — 창이 뜨는지, 사진을 여는지, 화면이 그려지는지, 끝나는지. 개발기가 Windows 뿐이라
// macOS · Linux 판은 빌드만 되고 한 번도 띄워 보지 못했다. native-editors.yml · figvisor.yml 이 빌드한 자리에서 부른다.
//
//   node scripts/native-editor-smoke.mjs <figvisor|filmvisor|pdfvisor> <실행 파일> <갈무리를 둘 폴더>
//
// 앱의 자동화 통로(--control, 127.0.0.1)로 몬다. 견본은 여기서 만든다(macOS 의 HEIC 는 그 Mac 의 sips 가 만든다).
// Linux 는 화면이 없으면 xvfb-run 아래에서 부른다.
import { execFileSync, spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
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

/** 왼쪽 위 빨강 · 오른쪽 위 초록 · 왼쪽 아래 파랑 · 오른쪽 아래 투명. 뒤집히거나 투명을 잃으면 갈무리에서 보인다. */
function quadrantsPng(width, height) {
  const rows = Buffer.alloc(height * (1 + width * 4));
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const shade = 155 + Math.floor((100 * x) / width);
      const [right, bottom] = [x >= width / 2, y >= height / 2];
      const pixel = right && bottom ? [0, 0, 0, 0] : [!right && !bottom ? shade : 0, right ? shade : 0, bottom ? shade : 0, 255];
      rows.set(pixel, y * (1 + width * 4) + 1 + x * 4);
    }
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

/** 8비트 RGB · RGBA PNG 의 크기와 서로 다른 색의 수. 빈 창 · 한 색 창을 가려낸다. */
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
  const colors = new Set();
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
    for (let i = 0; i < stride; i += bytes) colors.add(row.readUIntBE(i, 3));
    above = row;
  }
  return { width, height, colors: colors.size };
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
const args = {
  figvisor: ["--fresh", "--control", `${port}`],
  filmvisor: ["--control", `${port}`, "--control-input-only", "--empty", "--no-recover", "--data-dir", data],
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

/** 요청 하나를 보내고 result 를 돌려준다. 앱이 거절하면 던진다. */
function call(method, params = {}, seconds = 90) {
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
  await call("ui.screenshot", { path });
  const { width, height, colors } = countPngColors(readFileSync(path));
  say(`screenshot ${name}: ${width}x${height}, ${colors} colours`);
  if (width < 400 || height < 300 || colors < 100) throw new Error(`screenshot ${name} looks blank`);
}

const png = join(work, "quadrants.png");
writeFileSync(png, quadrantsPng(640, 480));
const pictures = [png];
if (process.platform === "darwin") {
  const heic = join(work, "quadrants.heic");
  execFileSync("sips", ["-s", "format", "heic", png, "--out", heic], { stdio: "inherit" });
  pictures.push(heic);
}

/** 가져오기는 못 읽은 것이 있어도 성공하고 까닭만 errors 에 담는다(「AAC sound is not supported …」). 여기서는 그것도 실패다. */
async function importIntoFilmvisor(paths) {
  const result = await run("file.import", { paths });
  say("imported", JSON.stringify(result));
  if (result.errors.length) throw new Error(`import: ${result.errors.join(" / ")}`);
}

const scenarios = {
  async figvisor() {
    await run("file.new");
    for (const [index, path] of pictures.entries()) {
      say("placed", JSON.stringify(await run("image.place", { path, x: index * 700, y: 0, width: 640, height: 480 })));
    }
    await call("ui.menu.invoke", { id: "view.zoomFit" });
    await sleep(1500);
    await screenshot("pictures");
  },
  async filmvisor() {
    await run("prefs.set", { key: "general.interfaceLanguage", value: "ko" });
    await importIntoFilmvisor(pictures);
    await sleep(2000);
    await screenshot("pictures");
    await run("file.openDemoProject");
    await sleep(2000);
    await screenshot("demo");
    // 이 컴퓨터의 인코더로 1초를 내보내고 그 파일을 다시 연다. H.264 를 맡을 것이 없는 컴퓨터(Linux 러너)는 까닭만 남긴다.
    const h264 = (await run("export.formats")).find((format) => format.id === "h264");
    if (!h264?.available) {
      say("no H.264 encoder here:", h264?.reason);
      return;
    }
    const path = join(work, "demo.mp4");
    const range = { range: "custom", startSeconds: 2, endSeconds: 3 }; // 첫 1초는 검은 화면에서 밝아진다
    const { job } = await run("file.exportMedia", { path, format: "h264", ...range, wait: false });
    let state;
    for (let tries = 0; tries < 240; tries += 1) {
      state = (await run("jobs.list")).find((entry) => entry.id === job);
      if (!state || state.finished) break;
      await sleep(500);
    }
    say("exported", JSON.stringify(state));
    if (!existsSync(path) || statSync(path).size < 10_000) throw new Error(`the H.264 export left no movie: ${JSON.stringify(state)}`);
    await importIntoFilmvisor([path]); // 제 손으로 쓴 그림과 소리를 다시 읽지 못하면 이 컴퓨터의 코덱 연결이 고장난 것이다
    await sleep(2000);
    await screenshot("reimported");
  },
  async pdfvisor() {
    for (const path of pictures) {
      await call("ui.open", { path });
      await sleep(3000);
      await screenshot(path.split(".").pop());
    }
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
  await scenarios[editor]();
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
