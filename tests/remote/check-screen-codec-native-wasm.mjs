// 화면 코덱(gsc1 · gsc2 · gsc3)의 네이티브 = WASM 대조 — 호스트(네이티브 인코더 · 디코더)와 뷰어 창(WASM 디코더, relaxed SIMD · SIMD · 스칼라 세 판)이 같은 장에서 같은
// 화소를 내는지 고정 벡터로 본다. 네이티브 쪽 값은 코덱 크레이트의 bitstream_fixed_vectors.rs 표(비트열 해시 · 복원 화소 해시)다.
//
//   node tests/remote/check-screen-codec-native-wasm.mjs        (실패하면 비 0 종료 · cargo 와 wasm32 타깃이 있어야 한다)
//
// 1. 도우미 크레이트의 ignored 시험(screen_codec_vector_export.rs)이 고정 벡터의 장을 파일로 낸다 — 코덱 크레이트에는 비트열을 내보내는
//    길이 없어서다. 그 장의 비트열 해시가 표와 같은지 먼저 본다(옮겨 둔 그림 함수가 어긋나면 여기서 빨개진다).
// 2. 뷰어 WASM(scripts/build-screen-codec-wasm.mjs 가 굽는다)으로 장을 풀어 화면 전체를 다시 짜고, 그 화소 해시가 표와 같은지 본다.
// 3. 뷰어 Worker(src/lib/screen-codec.worker.ts)를 그대로 올려 두 바이트 순서("rgba" · "bgrx")로 풀어도 화면이 네이티브와 같은지 본다 —
//    기둥이 여럿인 경우(도우미 시험이 네이티브 해시를 같이 낸다)를 더해, 캔버스에서 기둥 왼쪽을 빼고 옮기는 길과 돌려받은 버퍼를 다시 쓰는 길까지.
//    동영상 프로필 gsc2(머리 `GSC2` · 프로필 바이트 1)의 경우도 같이 — WASM 이 그 머리를 열고 네이티브와 같은 화소를 내는지.
// 4. 뷰어 결함 주입(src/lib/remote-screen-fault.ts)의 corrupt · drop 이 진짜 디코더에서 어느 실패 종류(앱 로그의 kind=)가 되는지 본다.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const TAURI = join(ROOT, "src-tauri");
const VECTORS_SOURCE = join(TAURI, "remote", "screen-codec", "src", "bitstream_fixed_vectors.rs");
const EXPORT_FILE = join(TAURI, "target", "gsc-fixed-vectors", "vectors.json");
const WASM_DIR = join(ROOT, "src", "lib", "screen-codec-wasm");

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

// ── 네이티브 쪽 표 ──────────────────────────────────────────────────────────
/** bitstream_fixed_vectors.rs 의 `FIXED_VECTOR_CASES` · `FIXED_VECTOR_EXPECTED` — 소스를 읽는다(값을 이 파일에 옮겨 두면 둘이 어긋난다). */
function readFixedVectorTable() {
  const source = readFileSync(VECTORS_SOURCE, "utf8");
  const block = (name) => {
    const start = source.indexOf(`const ${name}`);
    if (start < 0) throw new Error(`${VECTORS_SOURCE}: no ${name} — update this check`);
    return source.slice(start, source.indexOf("];\n", start));
  };
  const cases = [...block("FIXED_VECTOR_CASES").matchAll(/\((\d+), (\d+), &\[([\d, ]*)\]\)/g)].map(([, width, height, qualities]) => ({
    width: Number(width),
    height: Number(height),
    qualities: qualities.split(",").map((q) => Number(q.trim())),
  }));
  // 타입 `[&[(usize, u64, u64)]; 3]` 에도 `&[` 가 있다 — 값은 `= [` 뒤부터
  const expectedOf = (name) => {
    const expectedBlock = block(name);
    return expectedBlock
      .slice(expectedBlock.indexOf("= ["))
      .split("&[")
      .slice(1)
      .map((part) => [...part.matchAll(/\((\d+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)/g)].map(([, len, bits, pixels]) => ({ len: Number(len), bits: BigInt(bits), pixels: BigInt(pixels) })));
  };
  const expected = expectedOf("FIXED_VECTOR_EXPECTED");
  const videoExpected = expectedOf("VIDEO_FIXED_VECTOR_EXPECTED");
  const largeBlockExpected = expectedOf("LARGE_BLOCK_FIXED_VECTOR_EXPECTED");
  // 동영상 프로필 · 기둥 넷 닻 — 도우미 내보내기의 둘째 동영상 경우가 이것과 같아야 WASM 대조가 크레이트가 고정한 경계를 지난다
  const anchor = source.match(/const VIDEO_COLUMNS_FIXED_VECTOR_CASE: [^=]+= \((\d+), (\d+), (\d+), &\[[\d, ]*\]\);/);
  if (!anchor) throw new Error(`${VECTORS_SOURCE}: no VIDEO_COLUMNS_FIXED_VECTOR_CASE — update this check`);
  const anchorExpected = block("VIDEO_COLUMNS_FIXED_VECTOR_EXPECTED");
  const videoColumns = {
    width: Number(anchor[1]),
    height: Number(anchor[2]),
    columns: Number(anchor[3]),
    expected: [...anchorExpected.slice(anchorExpected.indexOf("= &[")).matchAll(/\((\d+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)/g)].map(([, len, bits, pixels]) => ({ len: Number(len), bits: BigInt(bits), pixels: BigInt(pixels) })),
  };
  return { cases, expected, videoExpected, largeBlockExpected, videoColumns };
}

// ── 장 내보내기 ─────────────────────────────────────────────────────────────
const cargo = (() => {
  const local = join(homedir(), ".cargo", "bin", process.platform === "win32" ? "cargo.exe" : "cargo");
  return existsSync(local) ? local : "cargo";
})();

function exportVectors() {
  mkdirSync(dirname(EXPORT_FILE), { recursive: true });
  execFileSync(cargo, ["test", "--manifest-path", join(TAURI, "Cargo.toml"), "-p", "gpv-remote-agent", "--lib", "export_screen_codec_fixed_vectors", "--", "--ignored"], {
    stdio: ["ignore", "ignore", "inherit"],
    env: { ...process.env, GSC_VECTOR_EXPORT_FILE: EXPORT_FILE },
  });
  const exported = JSON.parse(readFileSync(EXPORT_FILE, "utf8"));
  const parse = (c) => ({
    ...c,
    streamHeader: Buffer.from(c.streamHeader, "hex"),
    frames: c.frames.map((f) => ({ unchanged: f.unchanged, bytes: Buffer.from(f.hex, "hex"), pixels: f.pixels === undefined ? undefined : BigInt(f.pixels) })),
  });
  return { vectors: exported.cases.map(parse), videoVectors: (exported.videoCases ?? []).map(parse), largeBlockVectors: (exported.largeBlockCases ?? []).map(parse), columnVectors: (exported.columnCases ?? []).map(parse), videoProfileVectors: (exported.videoProfileCases ?? []).map(parse) };
}

/** FNV-1a 64 — 크레이트 시험의 `fnv1a64` 와 같다. */
function fnv1a64(bytes) {
  let hash = 0xcbf29ce484222325n;
  for (const byte of bytes) hash = ((hash ^ BigInt(byte)) * 0x100000001b3n) & 0xffffffffffffffffn;
  return hash;
}

// ── WASM 디코더 ─────────────────────────────────────────────────────────────
async function loadWasm(file) {
  const { instance } = await WebAssembly.instantiate(readFileSync(join(WASM_DIR, file)), {});
  return instance.exports;
}

function withBytes(wasm, bytes, use) {
  const pointer = wasm.gsc_bytes_alloc(bytes.length);
  try {
    new Uint8Array(wasm.memory.buffer, pointer, bytes.length).set(bytes);
    return use(pointer, bytes.length);
  } finally {
    wasm.gsc_bytes_free(pointer, bytes.length);
  }
}

/** 스트림 머리의 기둥 수 — 큰 블록 프로필(`GSC3`)의 머리는 크기까지뿐이고 늘 기둥 하나다. */
const headerColumns = (streamHeader) => streamHeader[8] ?? 1;

/**
 * Worker 와 같이 기둥마다 디코더 하나를 열고(`gsc_decoder_open`), 장마다 바뀐 사각형의 RGBA 를 화면 전체(0x00RRGGBB — 크레이트의
 * `ScreenDecoder::picture` 모양)에 옮겨 붙인다. 장을 못 풀면 그 사유를 던진다.
 */
function openWasmScreen(wasm, streamHeader, width, height) {
  const columns = headerColumns(streamHeader);
  const handles = [];
  for (let column = 0; column < columns; column++) {
    const handle = withBytes(wasm, streamHeader, (p, n) => wasm.gsc_decoder_open(p, n, column));
    if (handle === 0) throw new Error(`column ${column} of ${columns} did not open`);
    handles.push(handle);
  }
  const picture = new Uint32Array(width * height);
  const errorText = (handle) => new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, wasm.gsc_error_pointer(handle), wasm.gsc_error_len(handle)));
  return {
    decode(frame) {
      for (const handle of handles) {
        if (withBytes(wasm, frame, (p, n) => wasm.gsc_decode(handle, p, n)) !== 1) throw new Error(errorText(handle));
        const rects = new Uint32Array(wasm.memory.buffer, wasm.gsc_rects_pointer(handle), wasm.gsc_rects_count(handle) * 4).slice();
        const rgba = new Uint8Array(wasm.memory.buffer, wasm.gsc_rgba_pointer(handle), wasm.gsc_rgba_len(handle)).slice();
        let at = 0;
        for (let r = 0; r < rects.length; r += 4) {
          const [x, y, w, h] = rects.subarray(r, r + 4);
          for (let row = y; row < y + h; row++) {
            for (let col = x; col < x + w; col++, at += 4) picture[row * width + col] = (rgba[at] << 16) | (rgba[at + 1] << 8) | rgba[at + 2];
          }
        }
      }
    },
    pictureHash: () => fnv1a64(new Uint8Array(picture.buffer)),
    close() {
      for (const handle of handles) wasm.gsc_decoder_close(handle);
    },
  };
}

// ── 돌리기 ──────────────────────────────────────────────────────────────────
const table = readFixedVectorTable();
check("크레이트 표를 읽었다(경우 3 · 장 12)", table.cases.length === 3 && table.expected.flat().length === 12, JSON.stringify(table.cases));
check("크레이트 동영상 프로필 표를 읽었다(VIDEO_FIXED_VECTOR_EXPECTED — 경우 3 · 장 12)", table.videoExpected.length === 3 && table.videoExpected.flat().length === 12);
check("크레이트 큰 블록 프로필 표를 읽었다(LARGE_BLOCK_FIXED_VECTOR_EXPECTED — 경우 3 · 장 12)", table.largeBlockExpected.length === 3 && table.largeBlockExpected.flat().length === 12);
const { vectors, videoVectors, largeBlockVectors, columnVectors, videoProfileVectors } = exportVectors();
// 같은 세 경우를 세 프로필로 — 화면 프로필은 FIXED_VECTOR_EXPECTED, 나머지(gsc2 · gsc3)는 제 이름의 표에 맞춘다
const fixedSets = [
  { label: "", vectors, expected: table.expected },
  { label: "gsc2 ", vectors: videoVectors, expected: table.videoExpected },
  { label: "gsc3 ", vectors: largeBlockVectors, expected: table.largeBlockExpected },
];
for (const { label, vectors: set, expected: expectedTable } of fixedSets) {
  check(
    `${label}내보낸 경우가 크레이트의 FIXED_VECTOR_CASES 와 같다`,
    JSON.stringify(set.map(({ width, height, qualities }) => ({ width, height, qualities }))) === JSON.stringify(table.cases),
  );
  for (const [index, vector] of set.entries()) {
    const expected = expectedTable[index];
    const actual = vector.frames.map(({ bytes }) => ({ len: bytes.length, bits: fnv1a64(bytes) }));
    check(
      `${label}${vector.width}x${vector.height}: 내보낸 장의 비트열이 표와 같다(어긋나면 screen_codec_vector_export.rs 를 크레이트에 맞춘다)`,
      actual.length === expected.length && actual.every((frame, i) => frame.len === expected[i].len && frame.bits === expected[i].bits),
      actual.map((f) => `${f.len}:${f.bits.toString(16)}`).join(" "),
    );
  }
}

execFileSync(process.execPath, [join(ROOT, "scripts", "build-screen-codec-wasm.mjs")], { stdio: "inherit" });
for (const file of ["gsc-relaxed.wasm", "gsc-simd.wasm", "gsc-scalar.wasm"]) {
  const wasm = await loadWasm(file);
  for (const { label, vectors: set, expected: expectedTable } of fixedSets) {
    for (const [index, vector] of set.entries()) {
      const screen = openWasmScreen(wasm, vector.streamHeader, vector.width, vector.height);
      const hashes = [];
      try {
        for (const frame of vector.frames) {
          if (!frame.unchanged) screen.decode(frame.bytes);
          hashes.push(screen.pictureHash());
        }
      } catch (error) {
        hashes.push(`decode failed: ${error.message}`);
      } finally {
        screen.close();
      }
      const want = expectedTable[index].map((frame) => frame.pixels);
      check(
        `${file} ${label}${vector.width}x${vector.height}: 장마다 복원 화소 해시가 네이티브와 같다`,
        hashes.length === want.length && hashes.every((hash, i) => hash === want[i]),
        `wasm ${hashes.map((h) => (typeof h === "bigint" ? h.toString(16) : h)).join(" ")} / native ${want.map((h) => h.toString(16)).join(" ")}`,
      );
    }
  }
}

// 동영상 프로필 머리: `GSC2` · 폭 · 높이 · 기둥 수 · 프로필 1 — WASM(두 판)이 열고 장마다 네이티브와 같은 화면을 낸다
check(
  "도우미 시험이 동영상 프로필 경우(머리 GSC2 · 프로필 1)를 냈다",
  videoProfileVectors.length === 2 &&
    videoProfileVectors.every((v) => v.streamHeader.subarray(0, 4).toString("latin1") === "GSC2" && v.streamHeader.length === 10 && v.streamHeader[9] === 1 && v.frames.every((f) => typeof f.pixels === "bigint")),
  JSON.stringify(videoProfileVectors.map((v) => v.streamHeader.toString("hex"))),
);
{
  const { width, height, columns, expected } = table.videoColumns;
  const video = videoProfileVectors.find((v) => v.width === width && v.height === height && v.columns === columns);
  check(
    `동영상 프로필 기둥 ${columns} 경우(${width}x${height})가 크레이트 VIDEO_COLUMNS_FIXED_VECTOR_CASE 의 비트열 · 화소와 같다`,
    expected.length === 4 &&
      video !== undefined &&
      video.frames.length === expected.length &&
      video.frames.every((frame, i) => frame.bytes.length === expected[i].len && fnv1a64(frame.bytes) === expected[i].bits && frame.pixels === expected[i].pixels),
    video ? video.frames.map((f) => `${f.bytes.length}:${fnv1a64(f.bytes).toString(16)}:${f.pixels.toString(16)}`).join(" ") : "no such exported case",
  );
}
// 동영상 프로필은 변환층 색 잔차가 반 해상도다 — 같은 그림 · 기둥 · 눈금의 화면 프로필 경우(COLUMN_VECTOR_CASES)와 화소가 다른 장이 있어야 그 길을 지난 것이다
const pairedVideoVectors = videoProfileVectors.flatMap((video) => {
  const screen = columnVectors.find((c) => c.width === video.width && c.height === video.height && c.columns === video.columns && c.frames.length === video.frames.length);
  return screen ? [{ video, screen }] : [];
});
check(
  "동영상 프로필 경우가 같은 조건의 화면 프로필 경우와 손실 장에서 다른 화소를 낸다(반 해상도 색 잔차를 지난다)",
  pairedVideoVectors.length > 0 && pairedVideoVectors.every(({ video, screen }) => video.frames.some((frame, i) => frame.pixels !== screen.frames[i].pixels)),
);
// 동영상 프로필은 기둥 경계를 고르게 나눈다 — 화면 프로필과 경계가 다른 경우가 있어야 Worker 대조가 그 식을 본다
check(
  "동영상 프로필 경우 중 기둥 경계가 화면 프로필과 다른 것이 있다(고르게 나눈 경계를 지난다)",
  videoProfileVectors.some((v) => screenColumnEdges(v.width, v.columns, true).join() !== screenColumnEdges(v.width, v.columns, false).join()),
  JSON.stringify(videoProfileVectors.map((v) => screenColumnEdges(v.width, v.columns, true))),
);
for (const file of ["gsc-relaxed.wasm", "gsc-simd.wasm", "gsc-scalar.wasm"]) {
  const wasm = await loadWasm(file);
  for (const vector of videoProfileVectors) {
    const screen = openWasmScreen(wasm, vector.streamHeader, vector.width, vector.height);
    const hashes = [];
    try {
      for (const frame of vector.frames) {
        if (!frame.unchanged) screen.decode(frame.bytes);
        hashes.push(screen.pictureHash());
      }
    } catch (error) {
      hashes.push(`decode failed: ${error.message}`);
    } finally {
      screen.close();
    }
    const want = vector.frames.map((frame) => frame.pixels);
    check(
      `${file} 동영상 프로필 ${vector.width}x${vector.height} 기둥 ${vector.streamHeader[8]}: 장마다 복원 화소 해시가 네이티브와 같다`,
      hashes.length === want.length && hashes.every((hash, i) => hash === want[i]),
      `wasm ${hashes.map((h) => (typeof h === "bigint" ? h.toString(16) : h)).join(" ")} / native ${want.map((h) => h.toString(16)).join(" ")}`,
    );
  }
}

// ── 뷰어 Worker 그대로 ──────────────────────────────────────────────────────
// Worker 모듈을 부를 때마다 새로 올린다(모듈 전역이 디코더 하나다). `self` 는 부를 때 읽으므로 Worker 는 한 번에 하나씩 돌린다.
// WASM 은 Worker 가 fetch 로 받는다 — node 의 fetch 는 file: 을 받지 않는다.
globalThis.fetch = async (url) => {
  const bytes = new Uint8Array(readFileSync(fileURLToPath(url)));
  return { ok: true, status: 200, arrayBuffer: async () => bytes.buffer };
};
const WORKER_URL = pathToFileURL(join(ROOT, "src", "lib", "screen-codec.worker.ts")).href;
let workerImports = 0;

/**
 * 기둥 `column` 의 Worker 하나로 장들을 차례로 풀고 장마다 (사각형, 화소 사본)을 돌려준다. 주 스레드처럼 그린(= 베낀) 뒤 버퍼를 돌려주므로
 * 다음 장은 돌려받은 버퍼에 쓴다 — 옛 화소가 남으면 화면 해시가 어긋난다.
 */
async function decodeWithWorker(streamHeader, column, scalar, pixelOrder, frames) {
  let waiting = null;
  const replies = [];
  const workerSelf = {
    onmessage: null,
    postMessage(message) {
      replies.push(message);
      waiting?.();
    },
  };
  globalThis.self = workerSelf;
  await import(`${WORKER_URL}?n=${++workerImports}`);
  const ask = async (data) => {
    const answered = new Promise((done) => (waiting = done));
    workerSelf.onmessage({ data });
    await answered;
    const reply = replies.shift();
    if (reply.kind !== "opened" && reply.kind !== "decoded") throw new Error(`${reply.kind}: ${reply.error}`);
    return reply;
  };
  await ask({ kind: "open", runId: 1, streamHeader: streamHeader.buffer.slice(streamHeader.byteOffset, streamHeader.byteOffset + streamHeader.length), scalar, column, pixelOrder });
  const decoded = [];
  for (const [seq, bytes] of frames.entries()) {
    const reply = await ask({ kind: "frame", runId: 1, seq, tsMs: seq, bytes: bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.length) });
    decoded.push({ rects: [...reply.rects], pixels: new Uint8Array(reply.rgba).slice() });
    workerSelf.onmessage({ data: { kind: "recycle", rgba: reply.rgba } });
  }
  return decoded;
}

/**
 * 기둥 경계 — 크레이트 screen_columns.rs 의 screen_column_edges(채운 폭 = 8의 배수, 안쪽 경계는 64의 배수). 화면 프로필은 앞 기둥들이 같은 폭이고
 * 마지막이 나머지, 동영상 프로필(`video`)은 경계 k = ⌊k·W/(K·64)⌋·64.
 */
function screenColumnEdges(width, columns, video) {
  const padded = Math.max(Math.ceil(width / 8) * 8, 16);
  const step = Math.floor(padded / columns / 64) * 64;
  return [...Array(columns).keys()].map((column) => (video ? Math.floor((column * padded) / (columns * 64)) * 64 : column * step)).concat(padded);
}

/** 기둥마다 Worker 로 풀어 화면 전체(0x00RRGGBB)를 장마다 다시 짜고 그 해시를 낸다. 사각형 종류도 센다(시험이 헛돌지 않게). */
async function workerScreenHashes(vector, scalar, pixelOrder) {
  const changed = vector.frames.filter((frame) => !frame.unchanged);
  const perColumn = [];
  for (let column = 0; column < headerColumns(vector.streamHeader); column++) {
    perColumn.push(await decodeWithWorker(vector.streamHeader, column, scalar, pixelOrder, changed.map((frame) => frame.bytes)));
  }
  const [red, blue] = pixelOrder === "bgrx" ? [2, 0] : [0, 2];
  const edges = screenColumnEdges(vector.width, perColumn.length, vector.streamHeader.length === 10);
  const picture = new Uint32Array(vector.width * vector.height);
  const hashes = [];
  const seen = { wholeColumn: 0, insideColumn: 0, opaque: true };
  let next = 0;
  for (const frame of vector.frames) {
    if (!frame.unchanged) {
      for (const [column, columnFrames] of perColumn.entries()) {
        const { rects, pixels } = columnFrames[next];
        const [left, stride] = [edges[column], edges[column + 1] - edges[column]];
        let at = 0;
        for (let r = 0; r < rects.length; r += 4) {
          const [x, y, w, h] = rects.slice(r, r + 4);
          if (left > 0 && x === left && w === stride) seen.wholeColumn++;
          if (left > 0 && w < stride) seen.insideColumn++;
          for (let row = y; row < y + h; row++) {
            for (let col = x; col < x + w; col++, at += 4) {
              picture[row * vector.width + col] = (pixels[at + red] << 16) | (pixels[at + 1] << 8) | pixels[at + blue];
              if (pixelOrder === "rgba" && pixels[at + 3] !== 255) seen.opaque = false;
            }
          }
        }
        if (at !== pixels.length) throw new Error(`rects cover ${at} bytes, pixels hold ${pixels.length}`);
      }
      next++;
    }
    hashes.push(fnv1a64(new Uint8Array(picture.buffer)));
  }
  return { hashes, seen };
}

const workerCases = [
  ...[fixedSets[0], fixedSets[2]].flatMap(({ vectors: set, expected }) => set.map((vector, index) => ({ vector, want: expected[index].map((frame) => frame.pixels) }))),
  ...columnVectors.map((vector) => ({ vector, want: vector.frames.map((frame) => frame.pixels) })),
  ...videoProfileVectors.map((vector) => ({ vector, want: vector.frames.map((frame) => frame.pixels) })),
];
check(
  "도우미 시험이 기둥 여럿인 경우(기둥 4)도 냈다",
  columnVectors.length === 1 && columnVectors.every((vector) => vector.streamHeader[8] === vector.columns && vector.frames.every((frame) => typeof frame.pixels === "bigint")),
  JSON.stringify(columnVectors.map(({ width, height, columns }) => ({ width, height, columns }))),
);
for (const scalar of [false, true]) {
  for (const pixelOrder of ["rgba", "bgrx"]) {
    for (const { vector, want } of workerCases) {
      const name = `Worker(${scalar ? "스칼라" : "SIMD"}, ${pixelOrder}) ${vector.streamHeader.subarray(0, 4).toString("latin1")} ${vector.width}x${vector.height} 기둥 ${headerColumns(vector.streamHeader)}`;
      try {
        const { hashes, seen } = await workerScreenHashes(vector, scalar, pixelOrder);
        check(
          `${name}: 장마다 화면 해시가 네이티브와 같다`,
          hashes.length === want.length && hashes.every((hash, i) => hash === want[i]) && seen.opaque,
          `worker ${hashes.map((h) => h.toString(16)).join(" ")} / native ${want.map((h) => h.toString(16)).join(" ")} opaque=${seen.opaque}`,
        );
        // 왼쪽이 0 이 아닌 기둥에서 기둥 폭 전체(한 번에 옮기는 길)와 일부 폭(행마다 · 기둥 왼쪽을 빼는 길)이 둘 다 나와야 이 대조가 그 길들을 본다
        if (vector.streamHeader[8] > 1) check(`${name}: 두 옮기는 길을 다 거쳤다`, seen.wholeColumn > 0 && seen.insideColumn > 0, JSON.stringify(seen));
      } catch (error) {
        check(`${name}: 장마다 화면 해시가 네이티브와 같다`, false, error.message);
      }
    }
  }
}

// 뷰어 결함 주입이 진짜 디코더에서 어느 실패가 되는가 — 앱 로그의 `decode-failed kind=` 가 이것으로 갈린다(failure-logs 의 세는 법)
const { corruptRemoteScreenFrame } = await import(pathToFileURL(join(ROOT, "src", "lib", "remote-screen-fault.ts")).href);
const { remoteScreenDecodeFailureKind } = await import(pathToFileURL(join(ROOT, "src", "lib", "screen-codec-client.ts")).href);
const wasm0 = await loadWasm("gsc-simd.wasm");
const injected = (frames) => {
  const vector = vectors[2];
  const screen = openWasmScreen(wasm0, vector.streamHeader, vector.width, vector.height);
  try {
    for (const frame of frames(vector.frames.map((f) => f.bytes))) screen.decode(frame);
    return null;
  } catch (error) {
    return { kind: remoteScreenDecodeFailureKind(error.message), reason: error.message };
  } finally {
    screen.close();
  }
};
const corrupt = injected((frames) => [frames[0], corruptRemoteScreenFrame(frames[1])]);
console.log(`  (corrupt@2 → ${JSON.stringify(corrupt)})`);
check("corrupt@2: 뒤집은 장을 WASM 디코더가 거절하고 손상 · 확인값 실패로 센다", corrupt !== null && (corrupt.kind === "corrupt" || corrupt.kind === "checksum"), JSON.stringify(corrupt));
const drop = injected((frames) => [frames[0], frames[2]]);
console.log(`  (drop@2 → ${JSON.stringify(drop)})`);
check("drop@2: 건너뛴 뒤의 장은 순번 어긋남으로 센다", drop?.kind === "sequence", JSON.stringify(drop));

console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
