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

/// 0 = 이 스트림 머리로는 디코더를 만들 수 없다.
///
/// # Safety
/// `header` 부터 `len` 바이트를 읽을 수 있어야 한다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decoder_open(header: *const u8, len: usize) -> *mut WasmScreenDecoder {
    match ScreenDecoder::new(std::slice::from_raw_parts(header, len)) {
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

/// 1 = 풀었다(사각형 · 화소가 새것이다), 0 = 못 풀었다(`gsc_error_*` 가 이유) — 초기화 장을 청해야 한다.
///
/// # Safety
/// `handle` 은 열린 디코더, `frame` 부터 `len` 바이트를 읽을 수 있어야 한다.
#[no_mangle]
pub unsafe extern "C" fn gsc_decode(handle: *mut WasmScreenDecoder, frame: *const u8, len: usize) -> u32 {
    let state = &mut *handle;
    state.rects.clear();
    state.rgba.clear();
    if let Err(error) = state.decoder.decode(std::slice::from_raw_parts(frame, len)) {
        state.last_error = error.to_string();
        return 0;
    }
    let (pixels, stride) = state.decoder.pixels();
    for rect in state.decoder.changed_rects() {
        state.rects.extend([rect.x, rect.y, rect.width, rect.height]);
        for row in rect.y as usize..(rect.y + rect.height) as usize {
            let start = row * stride + rect.x as usize;
            // 0x00RRGGBB → 메모리 순서 R G B A
            state.rgba.extend(pixels[start..start + rect.width as usize].iter().flat_map(|&pixel| (pixel.swap_bytes() >> 8 | 0xFF00_0000).to_le_bytes()));
        }
    }
    1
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
decoder_getter!(gsc_error_pointer, state => state.last_error.as_ptr(), *const u8);
decoder_getter!(gsc_error_len, state => state.last_error.len(), usize);
