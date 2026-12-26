//! 뷰어 Worker(src/lib/screen-codec.worker.ts)가 부르는 C 인터페이스. wasm-bindgen 을 쓰지 않는다 — 함수 열 개에 도구 하나와 생성 코드가
//! 더 붙을 이유가 없다. 포인터를 넘기는 쪽은 우리 Worker 하나뿐이고, 망에서 온 것은 바이트의 내용이지 길이 · 주소가 아니다.

use crate::ScreenDecoder;

pub struct WasmScreenDecoder {
    decoder: ScreenDecoder,
    /// 마지막 `decode` 의 사각형 — x, y, width, height 를 이어 놓은 것.
    rects: Vec<u32>,
    /// 그 사각형들의 RGBA 화소를 차례로 이어 붙인 것(행 사이에 빈틈이 없다).
    rgba: Vec<u8>,
    last_error: String,
}

/// 받을 바이트를 놓을 자리. `gsc_bytes_free` 로 같은 길이를 돌려준다.
#[no_mangle]
pub extern "C" fn gsc_bytes_alloc(len: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; len].into_boxed_slice()).cast()
}

/// # Safety
/// `pointer` · `len` 은 `gsc_bytes_alloc` 의 것이고 한 번만 돌려준다.
#[no_mangle]
pub unsafe extern "C" fn gsc_bytes_free(pointer: *mut u8, len: usize) {
    drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(pointer, len)));
}

/// 세로 기둥 `column` 하나만 맡는 디코더(`ScreenDecoder::for_column`) — 기둥 수는 스트림 머리에 있고, Worker 하나가 기둥 하나를 푼다.
/// 0 = 이 스트림 머리 · 기둥 번호로는 디코더를 만들 수 없다.
///
/// # Safety
/// `header` 부터 `len` 바이트를 읽을 수 있어야 한다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decoder_open(header: *const u8, len: usize, column: usize) -> *mut WasmScreenDecoder {
    match ScreenDecoder::for_column(std::slice::from_raw_parts(header, len), column) {
        Ok(decoder) => Box::into_raw(Box::new(WasmScreenDecoder { decoder, rects: Vec::new(), rgba: Vec::new(), last_error: String::new() })),
        Err(_) => std::ptr::null_mut(),
    }
}

/// # Safety
/// `handle` 은 `gsc_decoder_open` 의 것이고 한 번만 닫는다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decoder_close(handle: *mut WasmScreenDecoder) {
    drop(Box::from_raw(handle));
}

/// `frame` 은 장 전체다(맡은 기둥의 구간은 디코더가 찾는다). 1 = 풀었다(사각형 · 화소가 새것이다 — 이 기둥이 그대로면 사각형 0개),
/// 0 = 못 풀었다(`gsc_error_*` 가 이유) — 초기화 장을 청해야 한다.
///
/// # Safety
/// `handle` 은 열린 디코더, `frame` 부터 `len` 바이트를 읽을 수 있어야 한다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decode(handle: *mut WasmScreenDecoder, frame: *const u8, len: usize) -> u32 {
    let state = &mut *handle;
    if !decode_rects(state, std::slice::from_raw_parts(frame, len)) {
        return 0;
    }
    state.decoder.changed_rects_rgba(&mut state.rgba);
    1
}

/// `gsc_decode` 에서 RGBA 만들기를 뺀 것 — 사각형만 낸다(`gsc_rgba_len` 은 0). 화소는 부르는 쪽이 `gsc_canvas_*` 의 캔버스에서 바이트 순서
/// (B G R x) 그대로 옮기고 WebGL 셰이더가 채널을 바꿔 읽는다 — RGBA 로 바꿔 한 벌 더 쓰는 일(1080p 전체 화면에 약 0.8ms)이 빠진다.
///
/// # Safety
/// `gsc_decode` 와 같다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decode_rects(handle: *mut WasmScreenDecoder, frame: *const u8, len: usize) -> u32 {
    decode_rects(&mut *handle, std::slice::from_raw_parts(frame, len)) as u32
}

fn decode_rects(state: &mut WasmScreenDecoder, frame: &[u8]) -> bool {
    state.rects.clear();
    state.rgba.clear();
    if let Err(error) = state.decoder.decode(frame) {
        state.last_error = error.to_string();
        return false;
    }
    state.rects.extend(state.decoder.changed_rects().iter().flat_map(|rect| [rect.x, rect.y, rect.width, rect.height]));
    true
}

/// wasm simd128 손 커널이 스칼라 본문과 같은 값을 내는지 결정적 입력으로 견준다 — 네이티브 `cargo test` 는 wasm 에서만 컴파일되는 커널을
/// 보지 못한다(tests/unit/screen-codec-wasm.test.ts 가 두 판에서 부른다). 0 = 모두 같다, 아니면 처음 어긋난 커널 번호.
#[no_mangle]
pub extern "C" fn gsc_kernel_self_check() -> u32 {
    #[cfg(target_feature = "simd128")]
    let mismatch = match crate::transform_kernels::kernel_self_check() {
        0 if !crate::reconstruction_hash::block_lanes_self_check() => 6,
        0 if !crate::large_block_kernels::decoder_kernels_agree() => 7,
        mismatch => mismatch,
    };
    // 스칼라 판에는 손 커널이 없다 — 견줄 것이 없다
    #[cfg(not(target_feature = "simd128"))]
    let mismatch = 0;
    mismatch
}

macro_rules! decoder_getter {
    ($name:ident, $state:ident => $value:expr, $type:ty) => {
        /// # Safety
        /// `handle` 은 열린 디코더다. 돌려준 주소는 그 디코더의 다음 호출까지 유효하다.
        #[no_mangle]
        pub unsafe extern "C" fn $name(handle: *const WasmScreenDecoder) -> $type {
            let $state = &*handle;
            $value
        }
    };
}

decoder_getter!(gsc_width, state => state.decoder.size().width, u32);
decoder_getter!(gsc_height, state => state.decoder.size().height, u32);
decoder_getter!(gsc_rects_pointer, state => state.rects.as_ptr(), *const u32);
decoder_getter!(gsc_rects_count, state => state.rects.len() / 4, usize);
decoder_getter!(gsc_rgba_pointer, state => state.rgba.as_ptr(), *const u8);
decoder_getter!(gsc_rgba_len, state => state.rgba.len(), usize);
// 기둥 하나의 캔버스(`ScreenDecoder::column_canvas`) — 화소 수 · 행 간격(기둥 폭)은 화소 단위다. 기둥이 여럿이면 주소 0 · 길이 0.
decoder_getter!(gsc_canvas_pointer, state => state.decoder.column_canvas().map_or(std::ptr::null(), |(_, _, canvas)| canvas.as_ptr()), *const u32);
decoder_getter!(gsc_canvas_len, state => state.decoder.column_canvas().map_or(0, |(_, _, canvas)| canvas.len()), usize);
decoder_getter!(gsc_canvas_left, state => state.decoder.column_canvas().map_or(0, |(left, _, _)| left), usize);
decoder_getter!(gsc_canvas_stride, state => state.decoder.column_canvas().map_or(0, |(_, width, _)| width), usize);
decoder_getter!(gsc_error_pointer, state => state.last_error.as_ptr(), *const u8);
decoder_getter!(gsc_error_len, state => state.last_error.len(), usize);
