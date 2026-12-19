// 화면 코덱(gsc1)의 네이티브 = WASM 대조 — 호스트(네이티브 인코더 · 디코더)와 뷰어 창(WASM 디코더, SIMD · 스칼라 두 판)이 같은 장에서 같은
// 화소를 내는지 고정 벡터로 본다. 네이티브 쪽 값은 코덱 크레이트의 bitstream_fixed_vectors.rs 표(비트열 해시 · 복원 화소 해시)다.
//
//   node tests/remote/check-screen-codec-native-wasm.mjs        (실패하면 비 0 종료 · cargo 와 wasm32 타깃이 있어야 한다)
//
// 1. 도우미 크레이트의 ignored 시험(screen_codec_vector_export.rs)이 고정 벡터의 장을 파일로 낸다 — 코덱 크레이트에는 비트열을 내보내는
//    길이 없어서다. 그 장의 비트열 해시가 표와 같은지 먼저 본다(옮겨 둔 그림 함수가 어긋나면 여기서 빨개진다).
// 2. 뷰어 WASM(scripts/build-screen-codec-wasm.mjs 가 굽는다)으로 장을 풀어 화면 전체를 다시 짜고, 그 화소 해시가 표와 같은지 본다.
// 3. 뷰어 결함 주입(src/lib/remote-screen-fault.ts)의 corrupt · drop 이 진짜 디코더에서 어느 실패 종류(앱 로그의 kind=)가 되는지 본다.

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
  const expectedBlock = block("FIXED_VECTOR_EXPECTED");
  // 타입 `[&[(usize, u64, u64)]; 3]` 에도 `&[` 가 있다 — 값은 `= [` 뒤부터
  const expected = expectedBlock
    .slice(expectedBlock.indexOf("= ["))
    .split("&[")
    .slice(1)
    .map((part) => [...part.matchAll(/\((\d+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)/g)].map(([, len, bits, pixels]) => ({ len: Number(len), bits: BigInt(bits), pixels: BigInt(pixels) })));
  return { cases, expected };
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
  return JSON.parse(readFileSync(EXPORT_FILE, "utf8")).cases.map((c) => ({
    ...c,
    streamHeader: Buffer.from(c.streamHeader, "hex"),
    frames: c.frames.map((f) => ({ unchanged: f.unchanged, bytes: Buffer.from(f.hex, "hex") })),
  }));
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

/**
 * Worker 와 같이 기둥마다 디코더 하나를 열고(`gsc_decoder_open`), 장마다 바뀐 사각형의 RGBA 를 화면 전체(0x00RRGGBB — 크레이트의
 * `ScreenDecoder::picture` 모양)에 옮겨 붙인다. 장을 못 풀면 그 사유를 던진다.
 */
function openWasmScreen(wasm, streamHeader, width, height) {
  const columns = streamHeader[8];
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
const vectors = exportVectors();
check(
  "내보낸 경우가 크레이트의 FIXED_VECTOR_CASES 와 같다",
  JSON.stringify(vectors.map(({ width, height, qualities }) => ({ width, height, qualities }))) === JSON.stringify(table.cases),
);
for (const [index, vector] of vectors.entries()) {
  const expected = table.expected[index];
  const actual = vector.frames.map(({ bytes }) => ({ len: bytes.length, bits: fnv1a64(bytes) }));
  check(
    `${vector.width}x${vector.height}: 내보낸 장의 비트열이 표와 같다(어긋나면 screen_codec_vector_export.rs 를 크레이트에 맞춘다)`,
    actual.length === expected.length && actual.every((frame, i) => frame.len === expected[i].len && frame.bits === expected[i].bits),
    actual.map((f) => `${f.len}:${f.bits.toString(16)}`).join(" "),
  );
}

execFileSync(process.execPath, [join(ROOT, "scripts", "build-screen-codec-wasm.mjs")], { stdio: "inherit" });
for (const file of ["gsc-simd.wasm", "gsc-scalar.wasm"]) {
  const wasm = await loadWasm(file);
  for (const [index, vector] of vectors.entries()) {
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
    const want = table.expected[index].map((frame) => frame.pixels);
    check(
      `${file} ${vector.width}x${vector.height}: 장마다 복원 화소 해시가 네이티브와 같다`,
      hashes.length === want.length && hashes.every((hash, i) => hash === want[i]),
      `wasm ${hashes.map((h) => (typeof h === "bigint" ? h.toString(16) : h)).join(" ")} / native ${want.map((h) => h.toString(16)).join(" ")}`,
    );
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
