//! 구조층 탐색용 8x8 창 해시(인코더 전용 — 비트열에는 실리지 않는다).
//!
//! 해시 = 행마다 가로 8화소의 다항식(Rabin-Karp 꼴, 1987) → 그 8행을 세로 다항식으로 → 곱 하나로 섞기. 쌍선형이라 가로 · 세로 순서를 바꿔도
//! 같은 값이다. x86_64 에서는 실행 중 AVX2 를 확인해 쓰고, 없으면 스칼라(값이 같다 — 시험이 잡는다). unsafe 는 이 파일의 AVX2 두 곳뿐이다.

pub(crate) const HORIZONTAL_MULTIPLIER: u32 = 0x9E37_79B1;
pub(crate) const VERTICAL_MULTIPLIER: u32 = 0x85EB_CA77;
pub(crate) const FINAL_MIX: u32 = 0x2C1B_3C6D;

pub(crate) fn block_hash_scalar(picture: &[u32], width: usize, x: usize, y: usize) -> u32 {
    let mut hash = 0u32;
    for row in 0..8 {
        let mut row_hash = 0u32;
        for &pixel in &picture[(y + row) * width + x..][..8] {
            row_hash = row_hash.wrapping_mul(HORIZONTAL_MULTIPLIER).wrapping_add(pixel);
        }
        hash = hash.wrapping_mul(VERTICAL_MULTIPLIER).wrapping_add(row_hash);
    }
    hash.wrapping_mul(FINAL_MIX)
}

/// `out[j * 8 + i]` = 왼위 모서리가 (x0 + i, y0 + j) 인 창의 해시 — 블록 주변 64위치를 한 번에.
pub(crate) fn window_hashes_8x8(picture: &[u32], width: usize, x0: usize, y0: usize, out: &mut [u32; 64]) {
    assert!(x0 + 15 <= width && (y0 + 15) * width <= picture.len(), "15x15 source must be inside the picture");
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: 위 assert 로 읽는 15x15 가 picture 안이고, avx2 는 방금 확인했다
            unsafe { window_hashes_8x8_avx2(picture.as_ptr().add(y0 * width + x0), width, out) }
            return;
        }
    }
    window_hashes_8x8_scalar(picture, width, x0, y0, out)
}

pub(crate) fn window_hashes_8x8_scalar(picture: &[u32], width: usize, x0: usize, y0: usize, out: &mut [u32; 64]) {
    let mut row_hashes = [[0u32; 8]; 15];
    for (row, hashes) in row_hashes.iter_mut().enumerate() {
        let source = &picture[(y0 + row) * width + x0..][..15];
        for (i, hash) in hashes.iter_mut().enumerate() {
            *hash = source[i..i + 8].iter().fold(0u32, |h, &pixel| h.wrapping_mul(HORIZONTAL_MULTIPLIER).wrapping_add(pixel));
        }
    }
    for j in 0..8 {
        for i in 0..8 {
            let hash = (0..8).fold(0u32, |h, t| h.wrapping_mul(VERTICAL_MULTIPLIER).wrapping_add(row_hashes[j + t][i]));
            out[j * 8 + i] = hash.wrapping_mul(FINAL_MIX);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn window_hashes_8x8_avx2(origin: *const u32, width: usize, out: &mut [u32; 64]) {
    use std::arch::x86_64::*;
    let horizontal = _mm256_set1_epi32(HORIZONTAL_MULTIPLIER as i32);
    let vertical = _mm256_set1_epi32(VERTICAL_MULTIPLIER as i32);
    let mix = _mm256_set1_epi32(FINAL_MIX as i32);
    let mut row_hashes = [_mm256_setzero_si256(); 15];
    for (row, hashes) in row_hashes.iter_mut().enumerate() {
        let source = origin.add(row * width);
        let mut hash = _mm256_loadu_si256(source as *const __m256i);
        for t in 1..8 {
            hash = _mm256_add_epi32(_mm256_mullo_epi32(hash, horizontal), _mm256_loadu_si256(source.add(t) as *const __m256i));
        }
        *hashes = hash;
    }
    for j in 0..8 {
        let mut hash = row_hashes[j];
        for t in 1..8 {
            hash = _mm256_add_epi32(_mm256_mullo_epi32(hash, vertical), row_hashes[j + t]);
        }
        _mm256_storeu_si256(out.as_mut_ptr().add(j * 8) as *mut __m256i, _mm256_mullo_epi32(hash, mix));
    }
}

/// `block_hash_scalar` 와 같은 값. 세로를 먼저 하고 가로 거듭제곱을 곱해 더한다(쌍선형이라 같다).
pub(crate) fn block_hash(picture: &[u32], width: usize, x: usize, y: usize) -> u32 {
    assert!(x + 8 <= width && (y + 8) * width <= picture.len(), "8x8 block must be inside the picture");
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            // SAFETY: 위 assert 로 8x8 이 picture 안이고, avx2 는 방금 확인했다
            return unsafe { block_hash_avx2(picture.as_ptr().add(y * width + x), width) };
        }
    }
    block_hash_scalar(picture, width, x, y)
}

#[cfg(target_arch = "x86_64")]
const HORIZONTAL_POWERS: [u32; 8] = {
    let mut powers = [1u32; 8];
    let mut i = 6i32;
    while i >= 0 {
        powers[i as usize] = powers[i as usize + 1].wrapping_mul(HORIZONTAL_MULTIPLIER);
        i -= 1;
    }
    powers
};

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn block_hash_avx2(origin: *const u32, width: usize) -> u32 {
    use std::arch::x86_64::*;
    let vertical = _mm256_set1_epi32(VERTICAL_MULTIPLIER as i32);
    let mut columns = _mm256_loadu_si256(origin as *const __m256i);
    for row in 1..8 {
        columns = _mm256_add_epi32(_mm256_mullo_epi32(columns, vertical), _mm256_loadu_si256(origin.add(row * width) as *const __m256i));
    }
    columns = _mm256_mullo_epi32(columns, _mm256_loadu_si256(HORIZONTAL_POWERS.as_ptr() as *const __m256i));
    let mut lanes = [0u32; 8];
    _mm256_storeu_si256(lanes.as_mut_ptr() as *mut __m256i, columns);
    lanes.iter().fold(0u32, |sum, &v| sum.wrapping_add(v)).wrapping_mul(FINAL_MIX)
}

/// 캐시로 미리 당긴다(범위 밖이면 아무것도 안 한다). 메모리를 읽지 않는 힌트다.
#[inline(always)]
pub(crate) fn prefetch<T>(slice: &[T], index: usize) {
    #[cfg(target_arch = "x86_64")]
    if index < slice.len() {
        // SAFETY: prefetch 는 읽지 않는 힌트이고 주소는 slice 안이다. sse 는 x86_64 기본이다
        unsafe { std::arch::x86_64::_mm_prefetch(slice.as_ptr().add(index) as *const i8, std::arch::x86_64::_MM_HINT_T0) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = (slice, index);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise_picture(width: usize, height: usize, seed: u32) -> Vec<u32> {
        let mut state = seed;
        (0..width * height)
            .map(|_| {
                state = state.wrapping_mul(1103515245).wrapping_add(12345);
                state >> 8
            })
            .collect()
    }

    #[test]
    fn simd_window_and_block_hashes_equal_the_scalar_definition() {
        let (width, height) = (40usize, 30usize);
        let picture = noise_picture(width, height, 12345);
        for (x0, y0) in [(0, 0), (3, 7), (25, 15)] {
            let (mut fast, mut scalar) = ([0u32; 64], [0u32; 64]);
            window_hashes_8x8(&picture, width, x0, y0, &mut fast);
            window_hashes_8x8_scalar(&picture, width, x0, y0, &mut scalar);
            assert_eq!(fast, scalar);
            for j in 0..8 {
                for i in 0..8 {
                    assert_eq!(fast[j * 8 + i], block_hash_scalar(&picture, width, x0 + i, y0 + j));
                    assert_eq!(block_hash(&picture, width, x0 + i, y0 + j), block_hash_scalar(&picture, width, x0 + i, y0 + j));
                }
            }
        }
    }
}
