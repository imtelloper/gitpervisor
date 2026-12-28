// 뷰어 창이 싣는 화면 코덱 WASM(scripts/build-screen-codec-wasm.mjs 가 굽는다 — test:unit 의 pretest 가 먼저 부른다)을 node 에 올려
// C ABI 가 Worker(src/lib/screen-codec.worker.ts)가 기대하는 모양인지와 망에서 온 엉뚱한 바이트를 오류로 돌려주는지만 본다.
// 장의 바이트 모양은 코덱이 바뀌면 같이 바뀌므로 고정 파일로 묶지 않는다 — 왕복 · 벡터 시험은 크레이트의 cargo test 몫이다.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const WASM_DIR = new URL("../../src/lib/screen-codec-wasm/", import.meta.url);
const ABI = [
  "stc_bytes_alloc",
  "stc_bytes_free",
  "stc_decoder_open",
  "stc_decoder_close",
  "stc_decode",
  "stc_decode_rects",
  "stc_width",
  "stc_height",
  "stc_rects_pointer",
  "stc_rects_count",
  "stc_rgba_pointer",
  "stc_rgba_len",
  "stc_canvas_pointer",
  "stc_canvas_len",
  "stc_canvas_left",
  "stc_canvas_stride",
  "stc_error_pointer",
  "stc_error_len",
  "stc_kernel_self_check",
];

type ScreenCodecWasm = Record<string, (...args: number[]) => number> & { memory: WebAssembly.Memory };

async function loadScreenCodecWasm(file: string): Promise<ScreenCodecWasm> {
  const bytes = readFileSync(new URL(file, WASM_DIR));
  assert.ok(WebAssembly.validate(bytes), `${file} does not validate`);
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return instance.exports as unknown as ScreenCodecWasm;
}

function withBytes<T>(wasm: ScreenCodecWasm, bytes: Uint8Array, use: (pointer: number, len: number) => T): T {
  const pointer = wasm.stc_bytes_alloc(bytes.length);
  try {
    new Uint8Array(wasm.memory.buffer, pointer, bytes.length).set(bytes);
    return use(pointer, bytes.length);
  } finally {
    wasm.stc_bytes_free(pointer, bytes.length);
  }
}

const openDecoder = (wasm: ScreenCodecWasm, header: Uint8Array, column = 0) => withBytes(wasm, header, (p, n) => wasm.stc_decoder_open(p, n, column));

function errorText(wasm: ScreenCodecWasm, handle: number): string {
  return new TextDecoder().decode(new Uint8Array(wasm.memory.buffer, wasm.stc_error_pointer(handle), wasm.stc_error_len(handle)));
}

/** `STC1` + 폭 · 높이(u16 LE) + 세로 기둥 수 u8 — 지금 판의 스트림 머리 전부(코덱 인자는 기둥 수 하나뿐이다). */
function screenStreamHeader(width: number, height: number, columns = 1): Uint8Array {
  const header = new Uint8Array(9);
  header.set([0x53, 0x54, 0x43, 0x31]);
  new DataView(header.buffer).setUint16(4, width, true);
  new DataView(header.buffer).setUint16(6, height, true);
  header[8] = columns;
  return header;
}

for (const file of ["stc-relaxed.wasm", "stc-simd.wasm", "stc-scalar.wasm"]) {
  test(`${file}: 외부에서 아무것도 들여오지 않고 Worker 가 부르는 함수를 전부 내놓는다`, () => {
    const module = new WebAssembly.Module(readFileSync(new URL(file, WASM_DIR)));
    assert.deepEqual(WebAssembly.Module.imports(module), []);
    const exported = new Set(WebAssembly.Module.exports(module).map((e) => e.name));
    for (const name of [...ABI, "memory"]) assert.ok(exported.has(name), `${file} does not export ${name}`);
  });

  // 손으로 옮긴 wasm simd128 커널은 네이티브 cargo test 가 보지 못한다 — 스칼라 본문과 같은 값인지 WASM 안에서 견준다(스칼라 판은 늘 0).
  test(`${file}: 손 SIMD 커널이 스칼라 본문과 같은 값을 낸다(자가 검사 0)`, async () => {
    const wasm = await loadScreenCodecWasm(file);
    assert.equal(wasm.stc_kernel_self_check(), 0, "어긋난 커널 번호(transform_kernels::kernel_self_check · wasm_abi 참고)");
  });

  test(`${file}: 깨진 스트림 머리로는 디코더가 열리지 않는다(0)`, async () => {
    const wasm = await loadScreenCodecWasm(file);
    assert.equal(openDecoder(wasm, new Uint8Array(0)), 0, "빈 머리");
    assert.equal(openDecoder(wasm, new TextEncoder().encode("STC1")), 0, "잘린 머리");
    assert.equal(openDecoder(wasm, new TextEncoder().encode("XXXX\x10\x00\x10\x00")), 0, "다른 코덱");
    assert.equal(openDecoder(wasm, screenStreamHeader(0, 16)), 0, "폭 0");
    assert.equal(openDecoder(wasm, screenStreamHeader(16, 16).subarray(0, 8)), 0, "기둥 수가 없다");
    assert.equal(openDecoder(wasm, screenStreamHeader(16, 16, 5)), 0, "기둥 다섯");
    assert.equal(openDecoder(wasm, screenStreamHeader(16, 16, 2)), 0, "폭 16 은 기둥 둘로 못 나눈다");
    assert.equal(openDecoder(wasm, screenStreamHeader(3840, 16, 4), 4), 0, "없는 기둥");
    const largeBlock = screenStreamHeader(16, 16);
    largeBlock.set(new TextEncoder().encode("STC3"));
    assert.equal(openDecoder(wasm, largeBlock), 0, "큰 블록 프로필 머리에 남는 바이트");
    const opened = openDecoder(wasm, largeBlock.subarray(0, 8));
    assert.notEqual(opened, 0, "큰 블록 프로필 머리는 크기까지뿐이다");
    wasm.stc_decoder_close(opened);
  });

  test(`${file}: 기둥마다 디코더가 열린다 — 크기는 화면 전체다`, async () => {
    const wasm = await loadScreenCodecWasm(file);
    for (let column = 0; column < 4; column++) {
      const handle = openDecoder(wasm, screenStreamHeader(3840, 16, 4), column);
      assert.notEqual(handle, 0, `column ${column}`);
      assert.equal(wasm.stc_width(handle), 3840);
      // Worker 가 "bgrx" 로 화소를 옮겨 가는 캔버스 — 기둥 왼쪽 · 폭(3840 을 넷으로)
      assert.equal(wasm.stc_canvas_left(handle), column * 960, `column ${column} left`);
      assert.equal(wasm.stc_canvas_stride(handle), 960, `column ${column} stride`);
      wasm.stc_decoder_close(handle);
    }
  });

  test(`${file}: 빈 장은 오류(0)와 사유를 돌려준다`, async (t) => {
    const wasm = await loadScreenCodecWasm(file);
    const handle = openDecoder(wasm, screenStreamHeader(16, 16));
    if (handle === 0) {
      // 코덱 인자가 늘면 이 머리로는 열리지 않는다 — 그때는 인코더가 만든 머리가 있어야 이 시험을 할 수 있다.
      t.skip("이 판의 스트림 머리는 기둥 수만으로 열리지 않는다 — 인코더가 만든 머리가 필요하다");
      return;
    }
    try {
      assert.equal(wasm.stc_width(handle), 16);
      assert.equal(wasm.stc_height(handle), 16);
      assert.equal(withBytes(wasm, new Uint8Array(0), (p, n) => wasm.stc_decode(handle, p, n)), 0, "빈 장");
      assert.notEqual(errorText(wasm, handle), "");
      assert.equal(wasm.stc_rects_count(handle), 0);
      assert.equal(wasm.stc_rgba_len(handle), 0);
      assert.equal(withBytes(wasm, new Uint8Array(0), (p, n) => wasm.stc_decode_rects(handle, p, n)), 0, "빈 장(사각형만)");
      assert.notEqual(errorText(wasm, handle), "");
      assert.equal(wasm.stc_rects_count(handle), 0);
    } finally {
      wasm.stc_decoder_close(handle);
    }
  });
}
