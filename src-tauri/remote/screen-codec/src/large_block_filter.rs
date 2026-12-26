//! 큰 블록 변환층의 고리 안 거르기 하나: 옮긴 8×8 DCT 자리들(밝기 여덟 · 색 둘)의 문턱 지우기를 고르게 평균한다(Nosratinia 2001 · Guleryuz 2005).
//!
//! 한 장의 복원이 다 끝난 화소가 입력이고 거른 것이 다음 장의 참조다. 이번 장에 새로 부호화한 자리(화면내 조각과 0 아닌 계수가 온 변환 블록)만 바꾼다.
//! 싣는 것은 장마다 평면별 세기 하나뿐이다. 32×32 칸마다 지역 버퍼에서 셈한다.

use crate::binary_range_coder::BinaryCoder;
use crate::large_block_kernels::{filter_cell, FILTER_CELL};
use crate::large_block_predict::Picture;

pub(crate) const STRENGTH_MAX: u8 = 7;
/// 문턱 = 양자화 간격 × 2^((세기 − 6) / 2) / 2 — 0.09Δ ~ 0.71Δ. 1/128 단위로 반올림한 것.
const THRESHOLD: [u32; STRENGTH_MAX as usize] = [11, 16, 23, 32, 45, 64, 91];

/// 세기(1 ..= 7)와 간격(×4 화소, 1/16 단위)의 문턱을 거르기 커널의 눈금(×4 화소의 여덟 배)으로.
pub(crate) fn threshold(strength: u8, step: u16) -> i16 {
    ((THRESHOLD[strength as usize - 1] * step as u32 + 128) >> 8) as i16
}

/// 거르기 절: 평면마다의 세기(0 = 거르지 않음).
pub(crate) fn code_strengths<C: BinaryCoder>(coder: &mut C, strengths: &mut [u8; 3]) {
    strengths.iter_mut().for_each(|strength| *strength = coder.code_bits(*strength as u32, 3) as u8);
}

/// 칸 하나를 거른다. `out` 은 다음 참조의 그 칸 왼쪽 위에서 시작하고, 새로 부호화한 8×8(`fresh_blocks`, 칸 안 줄 · 4 + 칸)만 바꾼다.
#[inline]
pub(crate) fn filter_plane_cell(from: &Picture, plane: usize, x: usize, y: usize, limit: i16, fresh_blocks: u16, out: &mut [i16]) {
    let mut filtered = [0i16; FILTER_CELL * FILTER_CELL];
    filter_cell(plane > 0, &from.planes[plane], from.at(x, y), from.stride, limit, fresh_blocks, &mut filtered);
    put_fresh_blocks(&filtered, fresh_blocks, out, from.stride);
}

/// 32×32 칸 가운데 `blocks` 의 8×8 만 옮긴다.
pub(crate) fn put_fresh_blocks(cell: &[i16; FILTER_CELL * FILTER_CELL], blocks: u16, out: &mut [i16], stride: usize) {
    for by in 0..4 {
        let row = blocks >> (4 * by) & 15;
        if row == 0 {
            continue;
        }
        for y in 8 * by..8 * by + 8 {
            if row == 15 {
                out[y * stride..y * stride + FILTER_CELL].copy_from_slice(&cell[y * FILTER_CELL..(y + 1) * FILTER_CELL]);
                continue;
            }
            for bx in (0..4).filter(|bx| row >> bx & 1 == 1) {
                out[y * stride + 8 * bx..][..8].copy_from_slice(&cell[y * FILTER_CELL + 8 * bx..][..8]);
            }
        }
    }
}
