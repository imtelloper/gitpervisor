//! 변환층 커널: 정수 DCT 4x4 · 8x8 · 16x16, 부화소 보간, SAD.
//!
//! DCT 는 짝/홀 재귀 분해(W. Chen 외, 1977 의 나비 구조)이고 같은 정수 행렬 곱과 비트까지 같다(시험). 전부 i32 wrapping 이라 어떤 입력에도
//! 패닉하지 않고 x86_64 · aarch64 · wasm32 가 같은 값을 낸다. SIMD 는 자동 벡터화에 맡긴다: x86_64 는 같은 본문을 AVX2 로 한 번 더 컴파일해
//! 실행 중에 고르고, wasm32 는 `-C target-feature=+simd128` 로 같은 본문이 벡터화된다. 자동 벡터화가 못 따라간 것만 손으로 옮겼다
//! (x86_64 `dct_avx2` · `interpolation_avx2` · `avx2` 의 양자화 · 색 잔차 줄, wasm32 `interpolation_simd128` · `deblock_simd128` · `ycbcr_simd128`,
//! aarch64 `transform_kernels_neon.rs` 의 보간 · SAD · SATD · SSD · DCT · 양자화 · 색 잔차 줄).
//! unsafe 는 그 고르는 자리와 손 커널의 읽기 · 쓰기뿐이다. wasm32 손 커널은 네이티브 시험이 보지 못해 `kernel_self_check` 가 본문과 견준다.

/// 정규 직교 DCT 기저 x 4096(세 크기 공통 눈금 — 두 번 곱한 뒤 2^24 로 나눈다).
pub(crate) const DCT4: [[i32; 4]; 4] = [[2048, 2048, 2048, 2048], [2676, 1108, -1108, -2676], [2048, -2048, -2048, 2048], [1108, -2676, 2676, -1108]];

pub(crate) const DCT8: [[i32; 8]; 8] = [
    [1448, 1448, 1448, 1448, 1448, 1448, 1448, 1448],
    [2009, 1703, 1138, 400, -400, -1138, -1703, -2009],
    [1892, 784, -784, -1892, -1892, -784, 784, 1892],
    [1703, -400, -2009, -1138, 1138, 2009, 400, -1703],
    [1448, -1448, -1448, 1448, 1448, -1448, -1448, 1448],
    [1138, -2009, 400, 1703, -1703, -400, 2009, -1138],
    [784, -1892, 1892, -784, -784, 1892, -1892, 784],
    [400, -1138, 1703, -2009, 2009, -1703, 1138, -400],
];

pub(crate) const DCT16: [[i32; 16]; 16] = [
    [1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024, 1024],
    [1441, 1386, 1277, 1119, 919, 683, 420, 142, -142, -420, -683, -919, -1119, -1277, -1386, -1441],
    [1420, 1204, 805, 283, -283, -805, -1204, -1420, -1420, -1204, -805, -283, 283, 805, 1204, 1420],
    [1386, 919, 142, -683, -1277, -1441, -1119, -420, 420, 1119, 1441, 1277, 683, -142, -919, -1386],
    [1338, 554, -554, -1338, -1338, -554, 554, 1338, 1338, 554, -554, -1338, -1338, -554, 554, 1338],
    [1277, 142, -1119, -1386, -420, 919, 1441, 683, -683, -1441, -919, 420, 1386, 1119, -142, -1277],
    [1204, -283, -1420, -805, 805, 1420, 283, -1204, -1204, 283, 1420, 805, -805, -1420, -283, 1204],
    [1119, -683, -1386, 142, 1441, 420, -1277, -919, 919, 1277, -420, -1441, -142, 1386, 683, -1119],
    [1024, -1024, -1024, 1024, 1024, -1024, -1024, 1024, 1024, -1024, -1024, 1024, 1024, -1024, -1024, 1024],
    [919, -1277, -420, 1441, -142, -1386, 683, 1119, -1119, -683, 1386, 142, -1441, 420, 1277, -919],
    [805, -1420, 283, 1204, -1204, -283, 1420, -805, -805, 1420, -283, -1204, 1204, 283, -1420, 805],
    [683, -1441, 919, 420, -1386, 1119, 142, -1277, 1277, -142, -1119, 1386, -420, -919, 1441, -683],
    [554, -1338, 1338, -554, -554, 1338, -1338, 554, 554, -1338, 1338, -554, -554, 1338, -1338, 554],
    [420, -1119, 1441, -1277, 683, 142, -919, 1386, -1386, 919, -142, -683, 1277, -1441, 1119, -420],
    [283, -805, 1204, -1420, 1420, -1204, 805, -283, -283, 805, -1204, 1420, -1420, 1204, -805, 283],
    [142, -420, 683, -919, 1119, -1277, 1386, -1441, 1441, -1386, 1277, -1119, 919, -683, 420, -142],
];

type Square<const N: usize> = [[i32; N]; N];

/// y[k][lane] = (Σ_i c[k][i]·x[i][lane] + rnd) >> sh. 홀수 행은 x[i] - x[s-1-i] 에, 짝수 행은 합에 재귀.
#[inline(always)]
fn forward_pass<const N: usize>(x: &Square<N>, c: &Square<N>, rnd: i32, sh: u32) -> Square<N> {
    let mut y = [[0i32; N]; N];
    let mut v = *x;
    let (mut size, mut level) = (N, 0);
    while size > 1 {
        let half = size / 2;
        let mut odd = [[0i32; N]; N];
        for i in 0..half {
            for j in 0..N {
                odd[i][j] = v[i][j].wrapping_sub(v[size - 1 - i][j]);
                v[i][j] = v[i][j].wrapping_add(v[size - 1 - i][j]);
            }
        }
        for m in 0..half {
            let k = (2 * m + 1) << level;
            let mut acc = [0i32; N];
            for i in 0..half {
                let coefficient = c[k][i];
                for j in 0..N {
                    acc[j] = acc[j].wrapping_add(coefficient.wrapping_mul(odd[i][j]));
                }
            }
            for j in 0..N {
                y[k][j] = acc[j].wrapping_add(rnd) >> sh;
            }
        }
        size = half;
        level += 1;
    }
    for j in 0..N {
        y[0][j] = c[0][0].wrapping_mul(v[0][j]).wrapping_add(rnd) >> sh;
    }
    y
}

/// x[i][lane] = (Σ_k c[k][i]·y[k][lane] + rnd) >> sh — `forward_pass` 의 전치.
#[inline(always)]
fn inverse_pass<const N: usize>(y: &Square<N>, c: &Square<N>, rnd: i32, sh: u32, used: usize) -> Square<N> {
    let mut v = [[0i32; N]; N];
    for j in 0..N {
        v[0][j] = c[0][0].wrapping_mul(y[0][j]);
    }
    let mut size = 2;
    let mut level = N.trailing_zeros() - 1;
    while size <= N {
        let half = size / 2;
        let mut odd = [[0i32; N]; N];
        for i in 0..half {
            for m in 0..half {
                let k = (2 * m + 1) << level;
                if k >= used {
                    break;
                }
                let coefficient = c[k][i];
                for j in 0..N {
                    odd[i][j] = odd[i][j].wrapping_add(coefficient.wrapping_mul(y[k][j]));
                }
            }
        }
        for i in 0..half {
            for j in 0..N {
                let even = v[i][j];
                v[size - 1 - i][j] = even.wrapping_sub(odd[i][j]);
                v[i][j] = even.wrapping_add(odd[i][j]);
            }
        }
        size *= 2;
        if level == 0 {
            break;
        }
        level -= 1;
    }
    for row in v.iter_mut() {
        for value in row.iter_mut() {
            *value = value.wrapping_add(rnd) >> sh;
        }
    }
    v
}

#[inline(always)]
fn transpose<const N: usize>(a: &Square<N>) -> Square<N> {
    let mut b = [[0i32; N]; N];
    for i in 0..N {
        for j in 0..N {
            b[j][i] = a[i][j];
        }
    }
    b
}

#[inline(always)]
fn forward_dct_square<const N: usize>(block: &Square<N>, c: &Square<N>) -> Square<N> {
    let a = forward_pass(block, c, 256, 9);
    transpose(&forward_pass(&transpose(&a), c, 1 << 14, 15))
}

#[cfg(test)]
#[inline(always)]
fn forward_dct_n<const N: usize>(x: &[i32], c: &Square<N>) -> [i32; 256] {
    let mut block = [[0i32; N]; N];
    for i in 0..N {
        block[i].copy_from_slice(&x[i * N..i * N + N]);
    }
    let y = forward_dct_square(&block, c);
    let mut out = [0i32; 256];
    for i in 0..N {
        out[i * N..i * N + N].copy_from_slice(&y[i]);
    }
    out
}

#[inline(always)]
fn inverse_dct_n<const N: usize>(y: &[i32], c: &Square<N>, (rows_used, columns_used): (usize, usize)) -> [i32; 256] {
    let mut out = [0i32; 256];
    let mut block = [[0i32; N]; N];
    for i in 0..N {
        block[i].copy_from_slice(&y[i * N..i * N + N]);
    }
    let a = inverse_pass(&block, c, 256, 9, rows_used);
    let x = transpose(&inverse_pass(&transpose(&a), c, 1 << 14, 15, columns_used));
    for i in 0..N {
        out[i * N..i * N + N].copy_from_slice(&x[i]);
    }
    out
}

#[cfg(test)]
#[inline(always)]
pub(crate) fn forward_dct_scalar(x: &[i32], n: usize) -> [i32; 256] {
    match n {
        4 => forward_dct_n(x, &DCT4),
        8 => forward_dct_n(x, &DCT8),
        _ => forward_dct_n(x, &DCT16),
    }
}

#[inline(always)]
#[cfg(test)]
pub(crate) fn inverse_dct_scalar(y: &[i32], n: usize) -> [i32; 256] {
    let used = (n, n);
    match n {
        4 => inverse_dct_n(y, &DCT4, used),
        8 => inverse_dct_n(y, &DCT8, used),
        _ => inverse_dct_n(y, &DCT16, used),
    }
}

/// 0 아닌 계수가 든 (줄 수, 열 수) — 그 밖의 줄 · 열은 역DCT 의 곱이 모두 0 이라 건너뛴다(값은 그대로다).
#[inline(always)]
fn used_rows_and_columns(y: &[i32; 256], n: usize) -> (usize, usize) {
    let mut columns = [0i32; 16];
    let mut rows = 0;
    for (r, row) in y[..n * n].chunks_exact(n).enumerate() {
        let mut any = 0;
        for (column, &v) in columns.iter_mut().zip(row) {
            *column |= v;
            any |= v;
        }
        if any != 0 {
            rows = r + 1;
        }
    }
    (rows, columns[..n].iter().rposition(|&v| v != 0).map_or(0, |c| c + 1))
}

/// AVX2 나비 DCT: 스칼라 나비와 같은 순서 · 같은 32비트 wrapping 연산을 8칸 묶음으로 한다(그래서 값이 비트까지 같다 — 시험).
/// 행렬은 행마다 8칸 벡터 L 개(L = N / 8)로 들고, 두 번째 차원은 8x8 전치로 돌린다.
#[cfg(target_arch = "x86_64")]
mod dct_avx2 {
    use super::Square;
    use std::arch::x86_64::*;

    type Rows<const N: usize, const L: usize> = [[__m256i; L]; N];

    #[inline(always)]
    unsafe fn round_shift(v: __m256i, rounding: __m256i, shift: __m128i) -> __m256i {
        _mm256_sra_epi32(_mm256_add_epi32(v, rounding), shift)
    }

    #[inline(always)]
    unsafe fn forward_pass<const N: usize, const L: usize>(x: &Rows<N, L>, c: &Square<N>, rounding: i32, shift: i32) -> Rows<N, L> {
        let zero = _mm256_setzero_si256();
        let (rounding, shift) = (_mm256_set1_epi32(rounding), _mm_cvtsi32_si128(shift));
        let mut y = [[zero; L]; N];
        let mut v = *x;
        let (mut size, mut level) = (N, 0);
        while size > 1 {
            let half = size / 2;
            let mut odd = [[zero; L]; N];
            for i in 0..half {
                for j in 0..L {
                    odd[i][j] = _mm256_sub_epi32(v[i][j], v[size - 1 - i][j]);
                    v[i][j] = _mm256_add_epi32(v[i][j], v[size - 1 - i][j]);
                }
            }
            for m in 0..half {
                let k = (2 * m + 1) << level;
                let mut acc = [zero; L];
                for i in 0..half {
                    let coefficient = _mm256_set1_epi32(c[k][i]);
                    for j in 0..L {
                        acc[j] = _mm256_add_epi32(acc[j], _mm256_mullo_epi32(coefficient, odd[i][j]));
                    }
                }
                for j in 0..L {
                    y[k][j] = round_shift(acc[j], rounding, shift);
                }
            }
            size = half;
            level += 1;
        }
        let dc = _mm256_set1_epi32(c[0][0]);
        for j in 0..L {
            y[0][j] = round_shift(_mm256_mullo_epi32(dc, v[0][j]), rounding, shift);
        }
        y
    }

    #[inline(always)]
    unsafe fn inverse_pass<const N: usize, const L: usize>(y: &Rows<N, L>, c: &Square<N>, rounding: i32, shift: i32, used: usize) -> Rows<N, L> {
        let zero = _mm256_setzero_si256();
        let (rounding, shift) = (_mm256_set1_epi32(rounding), _mm_cvtsi32_si128(shift));
        let mut v = [[zero; L]; N];
        let dc = _mm256_set1_epi32(c[0][0]);
        for j in 0..L {
            v[0][j] = _mm256_mullo_epi32(dc, y[0][j]);
        }
        let mut size = 2;
        let mut level = N.trailing_zeros() - 1;
        while size <= N {
            let half = size / 2;
            let mut odd = [[zero; L]; N];
            for (i, odd) in odd.iter_mut().enumerate().take(half) {
                for m in 0..half {
                    let k = (2 * m + 1) << level;
                    if k >= used {
                        break;
                    }
                    let coefficient = _mm256_set1_epi32(c[k][i]);
                    for j in 0..L {
                        odd[j] = _mm256_add_epi32(odd[j], _mm256_mullo_epi32(coefficient, y[k][j]));
                    }
                }
            }
            for i in 0..half {
                for j in 0..L {
                    let even = v[i][j];
                    v[size - 1 - i][j] = _mm256_sub_epi32(even, odd[i][j]);
                    v[i][j] = _mm256_add_epi32(even, odd[i][j]);
                }
            }
            size *= 2;
            if level == 0 {
                break;
            }
            level -= 1;
        }
        for row in v.iter_mut() {
            for value in row.iter_mut() {
                *value = round_shift(*value, rounding, shift);
            }
        }
        v
    }

    #[inline(always)]
    unsafe fn transpose8(r: [__m256i; 8]) -> [__m256i; 8] {
        let t0 = _mm256_unpacklo_epi32(r[0], r[1]);
        let t1 = _mm256_unpackhi_epi32(r[0], r[1]);
        let t2 = _mm256_unpacklo_epi32(r[2], r[3]);
        let t3 = _mm256_unpackhi_epi32(r[2], r[3]);
        let t4 = _mm256_unpacklo_epi32(r[4], r[5]);
        let t5 = _mm256_unpackhi_epi32(r[4], r[5]);
        let t6 = _mm256_unpacklo_epi32(r[6], r[7]);
        let t7 = _mm256_unpackhi_epi32(r[6], r[7]);
        let u0 = _mm256_unpacklo_epi64(t0, t2);
        let u1 = _mm256_unpackhi_epi64(t0, t2);
        let u2 = _mm256_unpacklo_epi64(t1, t3);
        let u3 = _mm256_unpackhi_epi64(t1, t3);
        let u4 = _mm256_unpacklo_epi64(t4, t6);
        let u5 = _mm256_unpackhi_epi64(t4, t6);
        let u6 = _mm256_unpacklo_epi64(t5, t7);
        let u7 = _mm256_unpackhi_epi64(t5, t7);
        [
            _mm256_permute2x128_si256(u0, u4, 0x20),
            _mm256_permute2x128_si256(u1, u5, 0x20),
            _mm256_permute2x128_si256(u2, u6, 0x20),
            _mm256_permute2x128_si256(u3, u7, 0x20),
            _mm256_permute2x128_si256(u0, u4, 0x31),
            _mm256_permute2x128_si256(u1, u5, 0x31),
            _mm256_permute2x128_si256(u2, u6, 0x31),
            _mm256_permute2x128_si256(u3, u7, 0x31),
        ]
    }

    #[inline(always)]
    unsafe fn transpose<const N: usize, const L: usize>(a: &Rows<N, L>) -> Rows<N, L> {
        let mut b = [[_mm256_setzero_si256(); L]; N];
        for rb in 0..L {
            for cb in 0..L {
                let block = transpose8(std::array::from_fn(|i| a[cb * 8 + i][rb]));
                for (i, row) in block.into_iter().enumerate() {
                    b[rb * 8 + i][cb] = row;
                }
            }
        }
        b
    }

    #[inline(always)]
    unsafe fn load<const N: usize, const L: usize>(x: &[i32; 256]) -> Rows<N, L> {
        let mut rows = [[_mm256_setzero_si256(); L]; N];
        for (r, row) in rows.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let chunk: &[i32; 8] = x[r * N + j * 8..r * N + j * 8 + 8].try_into().expect("inside the block");
                *v = _mm256_loadu_si256(chunk.as_ptr() as *const __m256i);
            }
        }
        rows
    }

    #[inline(always)]
    unsafe fn store<const N: usize, const L: usize>(rows: &Rows<N, L>) -> [i32; 256] {
        let mut out = [0i32; 256];
        for (r, row) in rows.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                let chunk: &mut [i32; 8] = (&mut out[r * N + j * 8..r * N + j * 8 + 8]).try_into().expect("inside the block");
                _mm256_storeu_si256(chunk.as_mut_ptr() as *mut __m256i, *v);
            }
        }
        out
    }

    // SAFETY(아래 넷): 부르는 쪽이 AVX2 를 확인했다. 읽고 쓰는 곳은 256칸 고정 배열 안(위 load · store 가 자른다)이다
    #[cfg(test)]
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward8(x: &[i32; 256]) -> [i32; 256] {
        let a = forward_pass::<8, 1>(&load::<8, 1>(x), &super::DCT8, 256, 9);
        store::<8, 1>(&transpose(&forward_pass::<8, 1>(&transpose(&a), &super::DCT8, 1 << 14, 15)))
    }

    #[cfg(test)]
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward16(x: &[i32; 256]) -> [i32; 256] {
        let a = forward_pass::<16, 2>(&load::<16, 2>(x), &super::DCT16, 256, 9);
        store::<16, 2>(&transpose(&forward_pass::<16, 2>(&transpose(&a), &super::DCT16, 1 << 14, 15)))
    }

    /// 원본 − 예측의 블록을 MB 평면에서 바로 행 벡터로 읽는다(잔차를 256칸 배열에 썼다가 다시 읽지 않는다).
    #[inline(always)]
    unsafe fn load_residual<const N: usize, const L: usize>(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> Rows<N, L> {
        let widen = |plane: &[i16; 256], at: usize| _mm256_cvtepi16_epi32(_mm_loadu_si128(plane[at..at + 8].as_ptr() as *const __m128i));
        let mut rows = [[_mm256_setzero_si256(); L]; N];
        for (r, row) in rows.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                let at = (oy + r) * 16 + ox + j * 8;
                *v = match prediction {
                    Some(p) => _mm256_sub_epi32(widen(source, at), widen(p, at)),
                    None => widen(source, at),
                };
            }
        }
        rows
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward8_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [i32; 64] {
        let a = forward_pass::<8, 1>(&load_residual::<8, 1>(source, prediction, ox, oy), &super::DCT8, 256, 9);
        let y = transpose(&forward_pass::<8, 1>(&transpose(&a), &super::DCT8, 1 << 14, 15));
        let mut out = [0i32; 64];
        for (r, row) in y.iter().enumerate() {
            _mm256_storeu_si256(out[r * 8..r * 8 + 8].as_mut_ptr() as *mut __m256i, row[0]);
        }
        out
    }

    /// `forward8_of_residual` 의 입력(반 해상도 색 잔차 8x8)을 내리기 줄(`avx2::downsampled_chroma_row`)에서 바로 받는다 — 잔차를 256칸
    /// 배열에 썼다가 다시 읽지 않는다. 줄 값을 i16 로 줄였다 늘리는 것(위 16비트 버리기 · 부호 늘리기)이 내리기 본문의 `as i16` 과
    /// `load_residual` 의 늘리기와 같아 값이 내리기 → `forward8_of_residual` 과 같다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward8_of_downsampled_residual(source: &[i16; 256], prediction: &[i16; 256]) -> [i32; 64] {
        let mut rows: Rows<8, 1> = [[_mm256_setzero_si256()]; 8];
        for (y, row) in rows.iter_mut().enumerate() {
            row[0] = _mm256_srai_epi32(_mm256_slli_epi32(super::avx2::downsampled_chroma_row(source, prediction, y), 16), 16);
        }
        let a = forward_pass::<8, 1>(&rows, &super::DCT8, 256, 9);
        let y = transpose(&forward_pass::<8, 1>(&transpose(&a), &super::DCT8, 1 << 14, 15));
        let mut out = [0i32; 64];
        for (r, row) in y.iter().enumerate() {
            _mm256_storeu_si256(out[r * 8..r * 8 + 8].as_mut_ptr() as *mut __m256i, row[0]);
        }
        out
    }

    /// 동영상 프로필 색 블록의 반 해상도 잔차 d(8x8 줄 여덟): 역양자화(`dequantize_level` 을 8칸씩) → `inverse_dct(c, 8)`(계수가 DC 하나면
    /// 그 값 하나, 아니면 `inverse8` 과 같은 두 패스). 역양자화의 곱은 i32 칸에서 센다: |수준값| ≤ `LEVEL_MAX` · 간격 < 2^13 이라 곱이 2^31
    /// 안이다(본문은 i64).
    #[inline(always)]
    unsafe fn half_resolution_chroma_residual(levels: &[i32; 64], step: i32) -> Rows<8, 1> {
        let (step, eight, cap) = (_mm256_set1_epi32(step), _mm256_set1_epi32(8), _mm256_set1_epi32(32767));
        let mut c: Rows<8, 1> = [[_mm256_setzero_si256()]; 8];
        let (mut rows, mut any_column) = (0, _mm256_setzero_si256());
        for (r, row) in c.iter_mut().enumerate() {
            // SAFETY: 줄 r(< 8)의 여덟 칸 = 64 칸 배열 안
            let level = _mm256_loadu_si256(levels.as_ptr().add(r * 8) as *const __m256i);
            let magnitude = _mm256_min_epi32(_mm256_srli_epi32(_mm256_add_epi32(_mm256_mullo_epi32(_mm256_abs_epi32(level), step), eight), 4), cap);
            row[0] = _mm256_sign_epi32(magnitude, level);
            if _mm256_testz_si256(row[0], row[0]) == 0 {
                rows = r + 1;
            }
            any_column = _mm256_or_si256(any_column, row[0]);
        }
        // 0 아닌 열의 끝(`used_rows_and_columns` 와 같은 값)
        let nonzero_columns = !(_mm256_movemask_ps(_mm256_castsi256_ps(_mm256_cmpeq_epi32(any_column, _mm256_setzero_si256()))) as u32) & 0xFF;
        let columns = 32 - nonzero_columns.leading_zeros() as usize;
        if rows <= 1 && columns <= 1 {
            return [[_mm256_set1_epi32(super::inverse_dct_of_dc(_mm256_cvtsi256_si32(c[0][0]), 8))]; 8];
        }
        let a = inverse_pass::<8, 1>(&c, &super::DCT8, 256, 9, rows);
        transpose(&inverse_pass::<8, 1>(&transpose(&a), &super::DCT8, 1 << 14, 15, columns))
    }

    /// 동영상 프로필 색 시험의 왜곡: 잔차(`half_resolution_chroma_residual`) → 올려 더하기(`avx2::upsampled_chroma_rows`) → 원본과의 SSD 를
    /// 레지스터에서 잇는다 — 계수 · 복원을 배열에 쓰지 않는다. 차는 i16 칸에서 센다: 원본 · 복원이 색 범위(±512) 안이라 차는 ±1024, 제곱 짝의
    /// 합(madd)과 블록 합은 i32 안이다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn half_resolution_chroma_distortion(levels: &[i32; 64], step: i32, prediction: &[i16; 256], source: &[i16; 256]) -> i64 {
        let d = half_resolution_chroma_residual(levels, step);
        let mut sum = _mm256_setzero_si256();
        for (half_y, row) in d.iter().enumerate() {
            for (k, restored) in super::avx2::upsampled_chroma_rows(prediction, row[0], half_y).into_iter().enumerate() {
                // SAFETY: 줄 2 · half_y + k(< 16)의 16칸 = 256 칸 배열 안
                let s = _mm256_loadu_si256(source.as_ptr().add((2 * half_y + k) * 16) as *const __m256i);
                let e = _mm256_sub_epi16(s, restored);
                sum = _mm256_add_epi32(sum, _mm256_madd_epi16(e, e));
            }
        }
        let lanes: [i32; 8] = std::mem::transmute(sum);
        lanes.iter().sum::<i32>() as i64
    }

    /// 같은 복원을 `out` 에 쓴다(부호기의 정해진 색 블록).
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn reconstruct_half_resolution_chroma_of_levels(levels: &[i32; 64], step: i32, prediction: &[i16; 256], out: &mut [i16; 256]) {
        let d = half_resolution_chroma_residual(levels, step);
        for (half_y, row) in d.iter().enumerate() {
            for (k, restored) in super::avx2::upsampled_chroma_rows(prediction, row[0], half_y).into_iter().enumerate() {
                // SAFETY: 줄 2 · half_y + k(< 16)의 16칸에 쓴다
                _mm256_storeu_si256(out.as_mut_ptr().add((2 * half_y + k) * 16) as *mut __m256i, restored);
            }
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward16_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>) -> [i32; 256] {
        let a = forward_pass::<16, 2>(&load_residual::<16, 2>(source, prediction, 0, 0), &super::DCT16, 256, 9);
        store::<16, 2>(&transpose(&forward_pass::<16, 2>(&transpose(&a), &super::DCT16, 1 << 14, 15)))
    }

    /// 행 0-3 과 4-7 을 따로 4점 나비로(칸 8개 = 나란한 두 블록).
    #[inline(always)]
    unsafe fn forward4_pass_two_blocks(rows: [[__m256i; 1]; 8], rounding: i32, shift: i32) -> [__m256i; 8] {
        let top = forward_pass::<4, 1>(&[rows[0], rows[1], rows[2], rows[3]], &super::DCT4, rounding, shift);
        let bottom = forward_pass::<4, 1>(&[rows[4], rows[5], rows[6], rows[7]], &super::DCT4, rounding, shift);
        [top[0][0], top[1][0], top[2][0], top[3][0], bottom[0][0], bottom[1][0], bottom[2][0], bottom[3][0]]
    }

    /// 8x8 자리의 4x4 넷을 한 번에: 8칸 벡터 하나가 나란한 두 블록의 한 행이라 세로 나비 하나가 두 블록을 같이 하고, 8x8 전치가 블록 넷을
    /// 한꺼번에 돌린다. 스칼라와 같은 i32 wrapping 셈이라 어떤 입력에도 값이 같다. 반환 [s] 는 블록 (s & 1, s >> 1) 의 행 우선 16칸.
    /// SAFETY: 부르는 쪽이 AVX2 를 확인했다. 읽기는 `load_residual` 의 8행, 쓰기는 반환 배열 안이다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward4_quad_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [[i32; 16]; 4] {
        let a = forward4_pass_two_blocks(load_residual::<8, 1>(source, prediction, ox, oy), 256, 9);
        let t = transpose8(a);
        let y = transpose8(forward4_pass_two_blocks([[t[0]], [t[1]], [t[2]], [t[3]], [t[4]], [t[5]], [t[6]], [t[7]]], 1 << 14, 15));
        let mut out = [[0i32; 16]; 4];
        for (r, row) in y.iter().enumerate() {
            let (left, right) = (_mm256_castsi256_si128(*row), _mm256_extracti128_si256(*row, 1));
            let (s, at) = ((r / 4) * 2, (r % 4) * 4);
            _mm_storeu_si128(out[s][at..at + 4].as_mut_ptr() as *mut __m128i, left);
            _mm_storeu_si128(out[s + 1][at..at + 4].as_mut_ptr() as *mut __m128i, right);
        }
        out
    }

    const fn pair(first: i32, second: i32) -> i32 {
        (first & 0xffff) | (second << 16)
    }

    /// 나비 단계마다 홀수 행 k = (2m + 1) << 단계의 계수를 둘씩 i16 짝으로 묶은 것(pmaddwd 하나가 두 항을 곱해 더한다).
    const PAIRS16_LEVEL0: [[i32; 4]; 8] = {
        let mut t = [[0; 4]; 8];
        let mut m = 0;
        while m < 8 {
            let mut p = 0;
            while p < 4 {
                t[m][p] = pair(super::DCT16[2 * m + 1][2 * p], super::DCT16[2 * m + 1][2 * p + 1]);
                p += 1;
            }
            m += 1;
        }
        t
    };
    const PAIRS16_LEVEL1: [[i32; 2]; 4] = {
        let mut t = [[0; 2]; 4];
        let mut m = 0;
        while m < 4 {
            let k = (2 * m + 1) << 1;
            t[m] = [pair(super::DCT16[k][0], super::DCT16[k][1]), pair(super::DCT16[k][2], super::DCT16[k][3])];
            m += 1;
        }
        t
    };
    const PAIRS16_LEVEL2: [[i32; 1]; 2] = [[pair(super::DCT16[4][0], super::DCT16[4][1])], [pair(super::DCT16[12][0], super::DCT16[12][1])]];
    /// 마지막 단계(남은 둘 v0 · v1): DC = c·(v0 + v1), 8행 = c·(v0 − v1).
    const PAIRS16_LEVEL3: [[i32; 1]; 2] = [[pair(super::DCT16[0][0], super::DCT16[0][0])], [pair(super::DCT16[8][0], -super::DCT16[8][0])]];

    /// 행 둘씩 i16 칸을 엇갈려 i32 칸 하나에 (짝수 행, 홀수 행)을 둔다. lo 의 칸은 열 0-3 · 8-11, hi 는 4-7 · 12-15 다.
    #[inline(always)]
    unsafe fn interleave_pairs<const P: usize>(rows: &[__m256i]) -> ([__m256i; P], [__m256i; P]) {
        let (mut lo, mut hi) = ([_mm256_setzero_si256(); P], [_mm256_setzero_si256(); P]);
        for p in 0..P {
            lo[p] = _mm256_unpacklo_epi16(rows[2 * p], rows[2 * p + 1]);
            hi[p] = _mm256_unpackhi_epi16(rows[2 * p], rows[2 * p + 1]);
        }
        (lo, hi)
    }

    #[inline(always)]
    unsafe fn madd_row<const P: usize>(lo: &[__m256i; P], hi: &[__m256i; P], pairs: &[i32; P], rounding: __m256i, shift: __m128i) -> [__m256i; 2] {
        let (mut a, mut b) = (rounding, rounding);
        for p in 0..P {
            let c = _mm256_set1_epi32(pairs[p]);
            a = _mm256_add_epi32(a, _mm256_madd_epi16(lo[p], c));
            b = _mm256_add_epi32(b, _mm256_madd_epi16(hi[p], c));
        }
        [_mm256_sra_epi32(a, shift), _mm256_sra_epi32(b, shift)]
    }

    /// `forward_pass::<16, _>` 와 같은 나비를 i16 칸에서. 반환 [k] = (lo, hi) i32 — 칸 차례는 `interleave_pairs` 의 것이다.
    /// 입력 |x| ≤ 4095 이면 나비의 합(8개까지)이 i16 에 들고 곱의 합이 i32 를 넘지 않아 i32 나비와 값이 같다.
    #[inline(always)]
    unsafe fn forward16_pass_narrow(x: &[__m256i; 16], rounding: i32, shift: i32) -> [[__m256i; 2]; 16] {
        let (rounding, shift) = (_mm256_set1_epi32(rounding), _mm_cvtsi32_si128(shift));
        let mut y = [[_mm256_setzero_si256(); 2]; 16];
        let (mut odd, mut v) = ([_mm256_setzero_si256(); 8], [_mm256_setzero_si256(); 8]);
        for i in 0..8 {
            odd[i] = _mm256_sub_epi16(x[i], x[15 - i]);
            v[i] = _mm256_add_epi16(x[i], x[15 - i]);
        }
        let (lo, hi) = interleave_pairs::<4>(&odd);
        for (m, pairs) in PAIRS16_LEVEL0.iter().enumerate() {
            y[2 * m + 1] = madd_row(&lo, &hi, pairs, rounding, shift);
        }
        let (mut odd, mut even) = ([_mm256_setzero_si256(); 4], [_mm256_setzero_si256(); 4]);
        for i in 0..4 {
            odd[i] = _mm256_sub_epi16(v[i], v[7 - i]);
            even[i] = _mm256_add_epi16(v[i], v[7 - i]);
        }
        let v = even;
        let (lo, hi) = interleave_pairs::<2>(&odd);
        for (m, pairs) in PAIRS16_LEVEL1.iter().enumerate() {
            y[(2 * m + 1) << 1] = madd_row(&lo, &hi, pairs, rounding, shift);
        }
        let odd = [_mm256_sub_epi16(v[0], v[3]), _mm256_sub_epi16(v[1], v[2])];
        let v = [_mm256_add_epi16(v[0], v[3]), _mm256_add_epi16(v[1], v[2])];
        let (lo, hi) = interleave_pairs::<1>(&odd);
        y[4] = madd_row(&lo, &hi, &PAIRS16_LEVEL2[0], rounding, shift);
        y[12] = madd_row(&lo, &hi, &PAIRS16_LEVEL2[1], rounding, shift);
        let (lo, hi) = interleave_pairs::<1>(&v);
        y[0] = madd_row(&lo, &hi, &PAIRS16_LEVEL3[0], rounding, shift);
        y[8] = madd_row(&lo, &hi, &PAIRS16_LEVEL3[1], rounding, shift);
        y
    }

    /// 128비트 칸마다 8x8 i16 전치: 출력 [c] 의 아래 칸 = 행 0-7 의 열 c, 위 칸 = 행 0-7 의 열 8 + c.
    #[inline(always)]
    unsafe fn transpose8_i16_in_lanes(r: &[__m256i]) -> [__m256i; 8] {
        let mut a = [_mm256_setzero_si256(); 8];
        for i in 0..4 {
            a[2 * i] = _mm256_unpacklo_epi16(r[2 * i], r[2 * i + 1]);
            a[2 * i + 1] = _mm256_unpackhi_epi16(r[2 * i], r[2 * i + 1]);
        }
        let b = [
            _mm256_unpacklo_epi32(a[0], a[2]),
            _mm256_unpackhi_epi32(a[0], a[2]),
            _mm256_unpacklo_epi32(a[1], a[3]),
            _mm256_unpackhi_epi32(a[1], a[3]),
            _mm256_unpacklo_epi32(a[4], a[6]),
            _mm256_unpackhi_epi32(a[4], a[6]),
            _mm256_unpacklo_epi32(a[5], a[7]),
            _mm256_unpackhi_epi32(a[5], a[7]),
        ];
        let mut columns = [_mm256_setzero_si256(); 8];
        for c in 0..4 {
            columns[2 * c] = _mm256_unpacklo_epi64(b[c], b[c + 4]);
            columns[2 * c + 1] = _mm256_unpackhi_epi64(b[c], b[c + 4]);
        }
        columns
    }

    #[inline(always)]
    unsafe fn transpose16_i16(a: &[__m256i; 16]) -> [__m256i; 16] {
        let (top, bottom) = (transpose8_i16_in_lanes(&a[..8]), transpose8_i16_in_lanes(&a[8..]));
        let mut columns = [_mm256_setzero_si256(); 16];
        for j in 0..8 {
            columns[j] = _mm256_permute2x128_si256(top[j], bottom[j], 0x20);
            columns[j + 8] = _mm256_permute2x128_si256(top[j], bottom[j], 0x31);
        }
        columns
    }

    /// 인터 잔차의 16x16 순방향 DCT 를 i16 칸 + pmaddwd 로: 잔차와 첫 패스 결과가 모두 |·| ≤ 4095 일 때만 값을 내고(그때 `forward16_of_residual`
    /// 과 비트까지 같다), 아니면 None — 부르는 쪽이 i32 갈래로 간다. i32 갈래는 곱마다 vpmulld(두 µop)라 이 커널의 몫이 결정 단계의 약 8% 였다.
    /// SAFETY: 부르는 쪽이 AVX2 를 확인했다. 읽기는 256칸 고정 배열의 행 16개, 쓰기는 반환 배열의 행 16개뿐이다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn forward16_of_residual_narrow(source: &[i16; 256], prediction: &[i16; 256]) -> Option<[i32; 256]> {
        let (high, low) = (_mm256_set1_epi16(4095), _mm256_set1_epi16(-4095));
        let mut outside = _mm256_setzero_si256();
        let mut residual = [_mm256_setzero_si256(); 16];
        for (r, row) in residual.iter_mut().enumerate() {
            let s = _mm256_loadu_si256(source[r * 16..r * 16 + 16].as_ptr() as *const __m256i);
            let p = _mm256_loadu_si256(prediction[r * 16..r * 16 + 16].as_ptr() as *const __m256i);
            // 넘치면 ±32767 근처로 포화해 아래 검사에 걸린다
            *row = _mm256_subs_epi16(s, p);
            outside = _mm256_or_si256(outside, _mm256_or_si256(_mm256_cmpgt_epi16(*row, high), _mm256_cmpgt_epi16(low, *row)));
        }
        let wide = forward16_pass_narrow(&residual, 256, 9);
        // 칸 차례가 lo · hi 로 갈려 있어도 128비트 칸마다 묶으면 열 0-15 차례로 돌아온다(|a| > 32767 은 포화해 검사에 걸린다)
        let mut a = [_mm256_setzero_si256(); 16];
        for (row, wide) in a.iter_mut().zip(&wide) {
            *row = _mm256_packs_epi32(wide[0], wide[1]);
            outside = _mm256_or_si256(outside, _mm256_or_si256(_mm256_cmpgt_epi16(*row, high), _mm256_cmpgt_epi16(low, *row)));
        }
        if _mm256_testz_si256(outside, outside) == 0 {
            return None;
        }
        let y = forward16_pass_narrow(&transpose16_i16(&a), 1 << 14, 15);
        // y[l] 의 칸: lo = k 0-3 · 8-11, hi = k 4-7 · 12-15. 8x8 i32 전치로 out[k][l] 자리에 둔다
        let mut out = [0i32; 256];
        for half in 0..2 {
            for block in 0..2 {
                let mut rows = [_mm256_setzero_si256(); 8];
                for (i, row) in rows.iter_mut().enumerate() {
                    *row = y[block * 8 + i][half];
                }
                let columns = transpose8(rows);
                for (slot, row) in columns.into_iter().enumerate() {
                    let k = slot % 4 + 4 * half + 8 * (slot / 4);
                    let at = k * 16 + block * 8;
                    _mm256_storeu_si256(out[at..at + 8].as_mut_ptr() as *mut __m256i, row);
                }
            }
        }
        Some(out)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn inverse8(y: &[i32; 256], (rows, columns): (usize, usize)) -> [i32; 256] {
        let a = inverse_pass::<8, 1>(&load::<8, 1>(y), &super::DCT8, 256, 9, rows);
        store::<8, 1>(&transpose(&inverse_pass::<8, 1>(&transpose(&a), &super::DCT8, 1 << 14, 15, columns)))
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn inverse16(y: &[i32; 256], (rows, columns): (usize, usize)) -> [i32; 256] {
        let a = inverse_pass::<16, 2>(&load::<16, 2>(y), &super::DCT16, 256, 9, rows);
        store::<16, 2>(&transpose(&inverse_pass::<16, 2>(&transpose(&a), &super::DCT16, 1 << 14, 15, columns)))
    }
}

/// `x` = n x n 화소(행 우선, n 은 4 · 8 · 16). 반환의 앞 n x n 이 계수다. 4x4 는 8칸 묶음 SIMD 가 맞지 않아 스칼라뿐이다.
/// 부호기는 잔차에서 바로 하는 `forward_dct*_of_residual` 을 쓴다 — 이것은 그 기준(시험)이다.
#[cfg(test)]
pub(crate) fn forward_dct(x: &[i32; 256], n: usize) -> [i32; 256] {
    #[cfg(target_arch = "x86_64")]
    if n != 4 && avx2_available() {
        return unsafe {
            if n == 8 {
                dct_avx2::forward8(x)
            } else {
                dct_avx2::forward16(x)
            }
        };
    }
    #[cfg(target_arch = "aarch64")]
    if n != 4 {
        return unsafe {
            if n == 8 {
                neon::forward8(x)
            } else {
                neon::forward16(x)
            }
        };
    }
    forward_dct_scalar(x, n)
}

#[inline(always)]
fn residual_square<const N: usize>(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> Square<N> {
    std::array::from_fn(|y| {
        std::array::from_fn(|x| {
            let i = (oy + y) * 16 + ox + x;
            source[i] as i32 - prediction.map_or(0, |p| p[i] as i32)
        })
    })
}

/// 원본 − 예측(None 이면 원본 그대로)의 4x4 블록(MB 평면의 (ox, oy))의 DCT 계수(행 우선). `forward_dct` 와 같은 값이다 — 256칸 배열을
/// 거치지 않을 뿐이다(인터 밝기 4x4 나눔 시험이 MB 마다 수십 번 부른다).
#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
pub(crate) fn forward_dct4_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [i32; 16] {
    let y = forward_dct_square(&residual_square::<4>(source, prediction, ox, oy), &DCT4);
    std::array::from_fn(|k| y[k / 4][k % 4])
}

/// 8x8 자리 (ox, oy) 의 4x4 넷 — [s] 는 (ox + (s & 1)·4, oy + (s >> 1)·4) 의 `forward_dct4_of_residual` 과 같다(4x4 나눔 시험이 한 번에 부른다).
pub(crate) fn forward_dct4_quad_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [[i32; 16]; 4] {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { dct_avx2::forward4_quad_of_residual(source, prediction, ox, oy) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::forward4_quad_of_residual(source, prediction, ox, oy) };
    #[cfg(not(target_arch = "aarch64"))]
    std::array::from_fn(|s| forward_dct4_of_residual(source, prediction, ox + (s & 1) * 4, oy + (s >> 1) * 4))
}

pub(crate) fn forward_dct8_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [i32; 64] {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { dct_avx2::forward8_of_residual(source, prediction, ox, oy) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::forward8_of_residual(source, prediction, ox, oy) };
    #[allow(unreachable_code)]
    let y = forward_dct_square(&residual_square::<8>(source, prediction, ox, oy), &DCT8);
    std::array::from_fn(|k| y[k / 8][k % 8])
}

/// MB 평면 하나 통째(16x16).
pub(crate) fn forward_dct16_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>) -> [i32; 256] {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        // 화면내(예측 없음)는 원본 값이 커서 좁은 갈래의 범위를 거의 언제나 넘는다
        if let Some(y) = prediction.and_then(|p| unsafe { dct_avx2::forward16_of_residual_narrow(source, p) }) {
            return y;
        }
        return unsafe { dct_avx2::forward16_of_residual(source, prediction) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::forward16_of_residual(source, prediction) };
    #[allow(unreachable_code)]
    let y = forward_dct_square(&residual_square::<16>(source, prediction, 0, 0), &DCT16);
    std::array::from_fn(|k| y[k / 16][k % 16])
}

/// DC 만 있는 블록의 역DCT 화소값(블록 전체가 이 값) — 일반 경로와 같은 값이다.
#[inline(always)]
pub(crate) fn inverse_dct_of_dc(dc: i32, n: usize) -> i32 {
    let c = match n {
        4 => DCT4[0][0],
        8 => DCT8[0][0],
        _ => DCT16[0][0],
    };
    let t = c.wrapping_mul(dc).wrapping_add(256) >> 9;
    c.wrapping_mul(t).wrapping_add(1 << 14) >> 15
}

pub(crate) fn inverse_dct(y: &[i32; 256], n: usize) -> [i32; 256] {
    let used = used_rows_and_columns(y, n);
    if used.0 <= 1 && used.1 <= 1 {
        let mut out = [0i32; 256];
        out[..n * n].fill(inverse_dct_of_dc(y[0], n));
        return out;
    }
    #[cfg(target_arch = "x86_64")]
    if n != 4 && avx2_available() {
        return unsafe {
            if n == 8 {
                dct_avx2::inverse8(y, used)
            } else {
                dct_avx2::inverse16(y, used)
            }
        };
    }
    #[cfg(target_arch = "aarch64")]
    if n != 4 {
        return unsafe {
            if n == 8 {
                neon::inverse8(y, used)
            } else {
                neon::inverse16(y, used)
            }
        };
    }
    match n {
        4 => inverse_dct_n(y, &DCT4, used),
        8 => inverse_dct_n(y, &DCT8, used),
        _ => inverse_dct_n(y, &DCT16, used),
    }
}

/// 아래 커널들은 본문(`*_body`, `#[inline(always)]`) 하나를 두 번 컴파일한다: x86_64 에서 AVX2 가 있으면 AVX2 로 컴파일한 사본을, 없으면
/// 기본 사본을 부른다. 정수 연산뿐이라 두 사본의 값이 같다(시험). aarch64 · wasm32(`+simd128`)는 기본 사본을 컴파일러가 벡터화한다
/// (aarch64 는 보간 · SAD · SATD · SSD · 양자화 · 색 잔차 줄이 `neon` 손 커널이다).
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn avx2_available() -> bool {
    std::is_x86_feature_detected!("avx2")
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use super::*;

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn deblock_eight(lanes: &mut [[i16; 8]; 4], strength: i32, lo: i32, hi: i32) {
        super::deblock_eight_body(lanes, strength, lo, hi)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn ycbcr_row_to_rgb(luma: &[i16], cb: &[i16], cr: &[i16], out: &mut [u32]) {
        super::ycbcr_row_to_rgb_body(luma, cb, cr, out)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn rgb_row_to_ycbcr(rgb: &[u32; 16], out: [&mut [i16; 16]; 3]) {
        super::rgb_row_to_ycbcr_body(rgb, out)
    }

    // SAFETY(모두): 부르는 쪽이 `avx2_available()` 을 확인했다. 본문은 안전한 Rust 다
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn interpolate_quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
        super::interpolation_avx2::quarter_pel(p, x0, y0, mv, range, out)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn interpolate_bilinear(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
        super::interpolation_avx2::bilinear(p, x0, y0, mv, out)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn bilinear_sum_of_absolute_differences(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], source: &MacroblockPlane) -> u32 {
        super::interpolation_avx2::bilinear_sad(p, x0, y0, mv, source)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn sum_of_absolute_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
        super::interpolation_avx2::sad(a, b)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn sum_of_absolute_transformed_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
        super::sum_of_absolute_transformed_differences_body(a, b)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn sum_of_squared_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> i64 {
        super::sum_of_squared_differences_body(a, b)
    }

    /// 반 해상도 색 잔차의 줄 y(0..8): 2x2 합을 i32 칸에서 센 (합 + 2) >> 2 여덟 칸(madd 로 이웃 둘의 합) — 어느 i16 입력에도 본문의 i32 셈과
    /// 같다. 본문의 `as i16` 으로 줄이는 것은 부르는 쪽이 한다.
    #[inline(always)]
    pub(super) unsafe fn downsampled_chroma_row(source: &MacroblockPlane, prediction: &MacroblockPlane, y: usize) -> std::arch::x86_64::__m256i {
        use std::arch::x86_64::*;
        #[inline(always)]
        unsafe fn two_row_sums(plane: &MacroblockPlane, y: usize) -> __m256i {
            let ones = _mm256_set1_epi16(1);
            // SAFETY: 줄 2y · 2y+1(< 16)의 16칸 = 256 칸 배열 안
            let upper = _mm256_madd_epi16(_mm256_loadu_si256(plane.as_ptr().add(2 * y * 16) as *const __m256i), ones);
            let lower = _mm256_madd_epi16(_mm256_loadu_si256(plane.as_ptr().add((2 * y + 1) * 16) as *const __m256i), ones);
            _mm256_add_epi32(upper, lower)
        }
        let sum = _mm256_sub_epi32(two_row_sums(source, y), two_row_sums(prediction, y));
        _mm256_srai_epi32(_mm256_add_epi32(sum, _mm256_set1_epi32(2)), 2)
    }

    /// 올려 더하기(`add_upsampled_chroma_residual`)의 반 해상도 줄 하나를 i16 칸에서: d 줄(i32 여덟 칸)을 ±1024 로 잘라 두 칸씩 되풀이하고 예측 줄
    /// 2y · 2y+1 에 더해 색 범위로 자른 복원 두 줄. 예측이 색 범위(±512) 안일 때만 본문과 같다(범위 논증은
    /// `reconstruct_half_resolution_chroma_of_levels` 위 주석).
    #[inline(always)]
    pub(super) unsafe fn upsampled_chroma_rows(prediction: &MacroblockPlane, d: std::arch::x86_64::__m256i, half_y: usize) -> [std::arch::x86_64::__m256i; 2] {
        use std::arch::x86_64::*;
        let d = _mm256_min_epi32(_mm256_max_epi32(d, _mm256_set1_epi32(-1024)), _mm256_set1_epi32(1024));
        // 칸마다 묶기: (d0..d3, d0..d3 | d4..d7, d4..d7), 아래 넷끼리 엮으면 (d0 d0 .. d3 d3 | d4 d4 .. d7 d7) = 올린 한 줄 16칸.
        // ±1024 로 자른 뒤라 포화 묶기가 값을 바꾸지 않는다
        let packed = _mm256_packs_epi32(d, d);
        let repeated = _mm256_unpacklo_epi16(packed, packed);
        let (low, high) = (_mm256_set1_epi16(CHROMA_RANGE.low as i16), _mm256_set1_epi16(CHROMA_RANGE.high as i16));
        // 클로저로 두 줄을 돌리면 그 안의 AVX2 내장 함수가 이 함수 안으로 펼쳐지지 않았다 — 두 줄을 그대로 적는다
        // SAFETY: 줄 2 · half_y · 2 · half_y + 1(< 16)의 16칸 = 256 칸 배열 안
        let upper = _mm256_loadu_si256(prediction.as_ptr().add(2 * half_y * 16) as *const __m256i);
        let lower = _mm256_loadu_si256(prediction.as_ptr().add((2 * half_y + 1) * 16) as *const __m256i);
        [
            _mm256_min_epi16(_mm256_max_epi16(_mm256_add_epi16(upper, repeated), low), high),
            _mm256_min_epi16(_mm256_max_epi16(_mm256_add_epi16(lower, repeated), low), high),
        ]
    }

    /// `quantize_block_body` 를 8칸씩 손으로 옮긴 것: 자동 벡터화는 u64 곱 · f32 지수 · 최대값을 칸마다 따로 풀어 16칸 블록에도 수백 사이클을 썼다.
    /// 식은 칸마다 본문과 같다 — 32x32→64 곱은 짝 · 홀 칸을 따로, 왜곡 제곱은 i64 로 더한다. 0 아닌 칸의 비교 결과는 `nonzero` 비트로도 낸다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn quantize_block<const N: usize>(
        coefficients: &[i32; N],
        levels: &mut [i32; N],
        zigzag_position: &[u8; N],
        quantizer: &DeadzoneQuantizer,
        nonzero: &mut NonzeroMask,
    ) -> QuantizedBlockStats {
        use std::arch::x86_64::*;
        const { assert!(N % 8 == 0) };
        let step = _mm256_set1_epi32(quantizer.step);
        let deadzone = _mm256_set1_epi32(quantizer.deadzone as i32);
        let reciprocal = _mm256_set1_epi32(quantizer.reciprocal as i32);
        let (cap, numerator_max, level_max) = (_mm256_set1_epi32(1 << 15), _mm256_set1_epi32((1 << 20) - 1), _mm256_set1_epi32(LEVEL_MAX as i32));
        let (eight, restored_max, exponent_bias, one) = (_mm256_set1_epi32(8), _mm256_set1_epi32(32767), _mm256_set1_epi32(126), _mm256_set1_epi32(1));
        let zero = _mm256_setzero_si256();
        *nonzero = [0; 4];
        // 수준값이 모두 0 인 블록(동영상 후보의 색 · 나눔 블록에 많다)은 왜곡 = Σ 크기² 뿐이다. 크기 ≤ 4095 라 i32 칸 합이 넘치지 않는다
        let zero_max = _mm256_set1_epi32(quantizer.zero_magnitude_max as i32);
        let mut largest = zero;
        for i in (0..N).step_by(8) {
            // SAFETY: i + 8 <= N 인 고정 배열 안을 읽는다
            largest = _mm256_max_epu32(largest, _mm256_abs_epi32(_mm256_loadu_si256(coefficients.as_ptr().add(i) as *const __m256i)));
        }
        if _mm256_movemask_epi8(_mm256_cmpeq_epi32(_mm256_max_epu32(largest, zero_max), zero_max)) == -1 {
            let mut squares = zero;
            for i in (0..N).step_by(8) {
                // SAFETY: 위와 같다
                let magnitude = _mm256_abs_epi32(_mm256_loadu_si256(coefficients.as_ptr().add(i) as *const __m256i));
                squares = _mm256_add_epi32(squares, _mm256_mullo_epi32(magnitude, magnitude));
                _mm256_storeu_si256(levels.as_mut_ptr().add(i) as *mut __m256i, zero);
            }
            let lanes: [i32; 8] = std::mem::transmute(squares);
            return QuantizedBlockStats { distortion: lanes.iter().map(|&v| v as i64).sum(), nonzero: 0, length_sum: 0, end: 0 };
        }
        let (mut distortion, mut coded_count, mut length_sum, mut end) = (zero, zero, zero, zero);
        for i in (0..N).step_by(8) {
            // SAFETY: i + 8 <= N 인 고정 배열 안을 읽고 쓴다
            let c = _mm256_loadu_si256(coefficients.as_ptr().add(i) as *const __m256i);
            let magnitude = _mm256_min_epu32(_mm256_abs_epi32(c), cap);
            let numerator = _mm256_min_epu32(_mm256_add_epi32(_mm256_slli_epi32(magnitude, 4), deadzone), numerator_max);
            let even = _mm256_srli_epi64(_mm256_mul_epu32(numerator, reciprocal), 33);
            let odd = _mm256_slli_epi64(_mm256_srli_epi64(_mm256_mul_epu32(_mm256_srli_epi64(numerator, 32), reciprocal), 33), 32);
            let level = _mm256_min_epu32(_mm256_or_si256(even, odd), level_max);
            let restored = _mm256_min_epu32(_mm256_srli_epi32(_mm256_add_epi32(_mm256_mullo_epi32(level, step), eight), 4), restored_max);
            let e = _mm256_sub_epi32(magnitude, restored);
            distortion = _mm256_add_epi64(distortion, _mm256_mul_epi32(e, e));
            distortion = _mm256_add_epi64(distortion, _mm256_mul_epi32(_mm256_srli_epi64(e, 32), _mm256_srli_epi64(e, 32)));
            _mm256_storeu_si256(levels.as_mut_ptr().add(i) as *mut __m256i, _mm256_sign_epi32(level, c));
            let coded = _mm256_cmpgt_epi32(level, zero);
            coded_count = _mm256_sub_epi32(coded_count, coded);
            nonzero[i >> 6] |= (_mm256_movemask_ps(_mm256_castsi256_ps(coded)) as u32 as u64) << (i & 63);
            let length = _mm256_sub_epi32(_mm256_srli_epi32(_mm256_castps_si256(_mm256_cvtepi32_ps(level)), 23), exponent_bias);
            length_sum = _mm256_add_epi32(length_sum, _mm256_and_si256(length, coded));
            let position = _mm256_cvtepu8_epi32(_mm_loadl_epi64(zigzag_position.as_ptr().add(i) as *const __m128i));
            end = _mm256_max_epu32(end, _mm256_and_si256(_mm256_add_epi32(position, one), coded));
        }
        let lanes = |v: __m256i| -> [i32; 8] { std::mem::transmute(v) };
        let wide: [i64; 4] = std::mem::transmute(distortion);
        QuantizedBlockStats {
            distortion: wide.iter().sum(),
            nonzero: lanes(coded_count).iter().sum::<i32>() as u32,
            length_sum: lanes(length_sum).iter().sum::<i32>() as u32,
            end: lanes(end).into_iter().max().unwrap_or(0) as u32,
        }
    }
}

/// 보간 · SAD 커널을 AVX2 로 손으로 옮긴 것 — 자동 벡터화는 8탭을 i32 칸으로 풀고 줄마다 조각을 모아 16x16 한 장에 수천 사이클을 썼다.
/// 8탭은 이웃한 두 탭을 짝지어 `madd`(i16 곱 둘의 합 → i32, 어떤 i16 에도 넘치지 않는다)로, 쌍선형은 본문처럼 i16(감싸는 연산)으로 센다.
/// 값은 본문과 같다(시험).
#[cfg(target_arch = "x86_64")]
mod interpolation_avx2 {
    use super::*;
    use std::arch::x86_64::*;

    #[inline(always)]
    unsafe fn load16(s: &[i16]) -> __m256i {
        _mm256_loadu_si256(s[..16].as_ptr() as *const __m256i)
    }

    #[inline(always)]
    unsafe fn store16(v: __m256i, out: &mut [i16]) {
        _mm256_storeu_si256(out[..16].as_mut_ptr() as *mut __m256i, v)
    }

    /// 탭 짝(2k, 2k+1)을 madd 한 칸(아래 16비트 · 위 16비트)에 넣은 상수 넷.
    #[inline(always)]
    unsafe fn tap_pairs() -> [__m256i; 4] {
        std::array::from_fn(|k| _mm256_set1_epi32((HALF_PEL_TAPS[2 * k] & 0xffff) | (HALF_PEL_TAPS[2 * k + 1] << 16)))
    }

    /// `half_pel_row` 의 16칸: out[c] = clamp((16 + Σ 탭[t] · rows[t][c]) >> 5, 범위). i16 로 묶을 때의 포화는 범위가 i16 안이라 자른 값을 바꾸지 않는다.
    #[inline(always)]
    unsafe fn half_pel_16(rows: [__m256i; 8], taps: &[__m256i; 4], low: __m256i, high: __m256i) -> __m256i {
        let rounding = _mm256_set1_epi32(16);
        let (mut lo, mut hi) = (rounding, rounding);
        for k in 0..4 {
            lo = _mm256_add_epi32(lo, _mm256_madd_epi16(_mm256_unpacklo_epi16(rows[2 * k], rows[2 * k + 1]), taps[k]));
            hi = _mm256_add_epi32(hi, _mm256_madd_epi16(_mm256_unpackhi_epi16(rows[2 * k], rows[2 * k + 1]), taps[k]));
        }
        let packed = _mm256_packs_epi32(_mm256_srai_epi32(lo, 5), _mm256_srai_epi32(hi, 5));
        _mm256_min_epi16(_mm256_max_epi16(packed, low), high)
    }

    #[inline(always)]
    pub(super) unsafe fn quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
        let (fx, fy) = (mv[0] & 3, mv[1] & 3);
        let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
        if fx == 0 && fy == 0 {
            return copy_macroblock_plane(p, ix, iy, out);
        }
        let taps = tap_pairs();
        let (low, high) = (_mm256_set1_epi16(range.low as i16), _mm256_set1_epi16(range.high as i16));
        let (columns, rows) = (quarter_pel_taps(fx), quarter_pel_taps(fy));
        let half_columns = columns.contains(&QuarterPelTap::Half);
        let half_rows = rows.contains(&QuarterPelTap::Half);
        let integer_columns = columns.iter().any(|t| *t != QuarterPelTap::Half);
        let mut horizontal = [[0i16; 16]; 23];
        if half_columns {
            let (from, to) = if half_rows { (-3, 20) } else { (0, 17) };
            for r in from..to {
                let s: &[i16; 23] = p.row::<23>(ix - 3, iy + r);
                store16(half_pel_16(std::array::from_fn(|t| load16(&s[t..])), &taps, low, high), &mut horizontal[(r + 3) as usize]);
            }
        }
        let mut vertical = [[0i16; 17]; 16];
        if half_rows && integer_columns {
            for (y, row) in vertical.iter_mut().enumerate() {
                let s: [&[i16; 17]; 8] = std::array::from_fn(|t| p.row::<17>(ix, iy + y as i32 + t as i32 - 3));
                store16(half_pel_16(std::array::from_fn(|t| load16(&s[t][..])), &taps, low, high), &mut row[..]);
                // 17번째 칸(1/4 화소 3 이 정수 자리 +1 을 읽는다)은 하나뿐이라 그냥 센다
                let acc = 16 + s.iter().zip(HALF_PEL_TAPS).map(|(r, tap)| tap * r[16] as i32).sum::<i32>();
                row[16] = (acc >> 5).clamp(range.low, range.high) as i16;
            }
        }
        let mut diagonal = [[0i16; 16]; 16];
        if half_rows && half_columns {
            for (y, row) in diagonal.iter_mut().enumerate() {
                store16(half_pel_16(std::array::from_fn(|t| load16(&horizontal[y + t])), &taps, low, high), row);
            }
        }
        let sample_row = |row: QuarterPelTap, column: QuarterPelTap, y: usize| -> &[i16] {
            match (row, column) {
                (QuarterPelTap::Integer(dy), QuarterPelTap::Integer(dx)) => p.row::<16>(ix + dx as i32, iy + (y + dy) as i32),
                (QuarterPelTap::Integer(dy), QuarterPelTap::Half) => &horizontal[y + dy + 3],
                (QuarterPelTap::Half, QuarterPelTap::Integer(dx)) => &vertical[y][dx..dx + 16],
                (QuarterPelTap::Half, QuarterPelTap::Half) => &diagonal[y],
            }
        };
        // 넷의 평균 (a + b + c + d + 2) >> 2 — 합을 madd 로 i32 에서 센다(어떤 i16 에도 넘치지 않고, 결과는 i16 에 든다)
        let (ones, two) = (_mm256_set1_epi16(1), _mm256_set1_epi32(2));
        for (y, o) in out.chunks_exact_mut(16).enumerate() {
            let (a, b) = (load16(sample_row(rows[0], columns[0], y)), load16(sample_row(rows[0], columns[1], y)));
            let (c, d) = (load16(sample_row(rows[1], columns[0], y)), load16(sample_row(rows[1], columns[1], y)));
            let lo = _mm256_add_epi32(_mm256_madd_epi16(_mm256_unpacklo_epi16(a, b), ones), _mm256_madd_epi16(_mm256_unpacklo_epi16(c, d), ones));
            let hi = _mm256_add_epi32(_mm256_madd_epi16(_mm256_unpackhi_epi16(a, b), ones), _mm256_madd_epi16(_mm256_unpackhi_epi16(c, d), ones));
            let average = _mm256_packs_epi32(_mm256_srai_epi32(_mm256_add_epi32(lo, two), 2), _mm256_srai_epi32(_mm256_add_epi32(hi, two), 2));
            store16(average, o);
        }
    }

    /// `bilinear_row` 의 16칸(i16 감싸는 곱 · 합 — 순서가 달라도 2^16 나머지라 같다).
    #[inline(always)]
    unsafe fn bilinear_16(a: &[i16; 17], b: &[i16; 17], w: &[__m256i; 4]) -> __m256i {
        let top = _mm256_add_epi16(_mm256_mullo_epi16(w[0], load16(&a[..])), _mm256_mullo_epi16(w[1], load16(&a[1..])));
        let bottom = _mm256_add_epi16(_mm256_mullo_epi16(w[2], load16(&b[..])), _mm256_mullo_epi16(w[3], load16(&b[1..])));
        _mm256_srai_epi16(_mm256_add_epi16(_mm256_add_epi16(top, bottom), _mm256_set1_epi16(8)), 4)
    }

    #[inline(always)]
    unsafe fn bilinear_weight_vectors(mv: [i32; 2]) -> [__m256i; 4] {
        bilinear_weights(mv).map(|w| _mm256_set1_epi16(w))
    }

    #[inline(always)]
    pub(super) unsafe fn bilinear(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
        let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
        if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
            return copy_macroblock_plane(p, ix, iy, out);
        }
        let w = bilinear_weight_vectors(mv);
        for (y, o) in out.chunks_exact_mut(16).enumerate() {
            let y = iy + y as i32;
            store16(bilinear_16(p.row::<17>(ix, y), p.row::<17>(ix, y + 1), &w), o);
        }
    }

    /// |a − b| 16칸을 i32 여덟 칸에 더한다. 차는 max − min 을 u16 으로 읽어 어떤 i16 짝에도 맞다.
    #[inline(always)]
    unsafe fn add_absolute_differences(sum: __m256i, a: __m256i, b: __m256i) -> __m256i {
        let d = _mm256_sub_epi16(_mm256_max_epi16(a, b), _mm256_min_epi16(a, b));
        let zero = _mm256_setzero_si256();
        _mm256_add_epi32(sum, _mm256_add_epi32(_mm256_unpacklo_epi16(d, zero), _mm256_unpackhi_epi16(d, zero)))
    }

    #[inline(always)]
    unsafe fn horizontal_sum(v: __m256i) -> u32 {
        let lanes: [u32; 8] = std::mem::transmute(v);
        lanes.iter().sum()
    }

    #[inline(always)]
    pub(super) unsafe fn bilinear_sad(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], source: &MacroblockPlane) -> u32 {
        let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
        let mut sum = _mm256_setzero_si256();
        if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
            for (r, s) in source.chunks_exact(16).enumerate() {
                sum = add_absolute_differences(sum, load16(p.row::<16>(ix, iy + r as i32)), load16(s));
            }
            return horizontal_sum(sum);
        }
        let w = bilinear_weight_vectors(mv);
        for (r, s) in source.chunks_exact(16).enumerate() {
            let y = iy + r as i32;
            sum = add_absolute_differences(sum, bilinear_16(p.row::<17>(ix, y), p.row::<17>(ix, y + 1), &w), load16(s));
        }
        horizontal_sum(sum)
    }

    /// 16x16 SATD(4x4 아다마르 넷씩) 를 i16 칸에서. 세로는 행 넷끼리, 가로는 칸 짝 바꾸기(i16 · i32 단위) + 섞기로 한 줄 안의 4칸씩 한다.
    /// 차이가 |d| ≤ 2047 이면 아다마르 값이 |·| ≤ 32752 라 i16 에 들어 본문과 같은 값이고, 아니면 None(부르는 쪽이 i32 본문으로 간다).
    /// 본문의 AVX2 사본은 i32 칸이라 한 번이 약 84ns 였다.
    /// SAFETY: 부르는 쪽이 AVX2 를 확인했다. 읽기는 256칸 고정 배열의 행 16개뿐이다.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn satd_narrow(a: &MacroblockPlane, b: &MacroblockPlane) -> Option<u32> {
        let (high, low, ones) = (_mm256_set1_epi16(2047), _mm256_set1_epi16(-2047), _mm256_set1_epi16(1));
        let swap_neighbours = _mm256_setr_epi8(2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13, 2, 3, 0, 1, 6, 7, 4, 5, 10, 11, 8, 9, 14, 15, 12, 13);
        let (mut outside, mut sum) = (_mm256_setzero_si256(), _mm256_setzero_si256());
        for group in a.chunks_exact(64).zip(b.chunks_exact(64)) {
            let mut d = [_mm256_setzero_si256(); 4];
            for (r, row) in d.iter_mut().enumerate() {
                // 넘치면 포화해 아래 검사에 걸린다
                *row = _mm256_subs_epi16(load16(&group.0[r * 16..]), load16(&group.1[r * 16..]));
                outside = _mm256_or_si256(outside, _mm256_or_si256(_mm256_cmpgt_epi16(*row, high), _mm256_cmpgt_epi16(low, *row)));
            }
            let (s0, s1) = (_mm256_add_epi16(d[0], d[1]), _mm256_add_epi16(d[2], d[3]));
            let (d0, d1) = (_mm256_sub_epi16(d[0], d[1]), _mm256_sub_epi16(d[2], d[3]));
            for row in [_mm256_add_epi16(s0, s1), _mm256_sub_epi16(s0, s1), _mm256_add_epi16(d0, d1), _mm256_sub_epi16(d0, d1)] {
                // 4칸 (x0, x1, x2, x3) → (x0 + x1, x1 − x0, x2 + x3, x3 − x2) → 짝 거리 2 로 한 번 더: 절댓값이 본문의 넷과 같다
                let swapped = _mm256_shuffle_epi8(row, swap_neighbours);
                let y = _mm256_blend_epi16(_mm256_add_epi16(row, swapped), _mm256_sub_epi16(row, swapped), 0xAA);
                let swapped = _mm256_shuffle_epi32(y, 0xB1);
                let z = _mm256_blend_epi16(_mm256_add_epi16(y, swapped), _mm256_sub_epi16(y, swapped), 0xCC);
                sum = _mm256_add_epi32(sum, _mm256_madd_epi16(_mm256_abs_epi16(z), ones));
            }
        }
        if _mm256_testz_si256(outside, outside) == 0 {
            return None;
        }
        Some(horizontal_sum(sum))
    }

    #[inline(always)]
    pub(super) unsafe fn sad(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
        let mut sum = _mm256_setzero_si256();
        for (x, y) in a.chunks_exact(16).zip(b.chunks_exact(16)) {
            sum = add_absolute_differences(sum, load16(x), load16(y));
        }
        horizontal_sum(sum)
    }
}

/// 뷰어(wasm simd128)의 1/4 화소 보간: `interpolation_avx2` 와 같은 식을 8칸 벡터 둘로 한 줄(16칸)씩 센다 — 자동 벡터화는 8탭을 i32 칸으로
/// 풀어 섞인 화면 디코드의 1/6 을 이 함수가 썼다. 값은 본문과 같다(`kernel_self_check`). 쌍선형 · 역DCT 는 손으로 옮겨도 자동 벡터화보다
/// 빨라지지 않아(2026-12-18 실측) 옮기지 않았다.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod interpolation_simd128 {
    use super::*;
    use core::arch::wasm32::*;

    #[inline(always)]
    fn load8(s: &[i16]) -> v128 {
        let s = &s[..8];
        // SAFETY: 위에서 자른 i16 여덟 칸(16바이트)을 읽는다 — v128_load 는 정렬을 요구하지 않는다
        unsafe { v128_load(s.as_ptr() as *const v128) }
    }

    #[inline(always)]
    fn store8(v: v128, out: &mut [i16]) {
        let out = &mut out[..8];
        // SAFETY: 위에서 자른 i16 여덟 칸에 쓴다
        unsafe { v128_store(out.as_mut_ptr() as *mut v128, v) }
    }

    #[inline(always)]
    fn interleave_low(a: v128, b: v128) -> v128 {
        i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(a, b)
    }

    #[inline(always)]
    fn interleave_high(a: v128, b: v128) -> v128 {
        i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(a, b)
    }

    /// 탭 짝(2k, 2k+1)을 dot 한 칸(아래 16비트 · 위 16비트)에 넣은 상수 넷.
    #[inline(always)]
    fn tap_pairs() -> [v128; 4] {
        std::array::from_fn(|k| i32x4_splat((HALF_PEL_TAPS[2 * k] & 0xffff) | (HALF_PEL_TAPS[2 * k + 1] << 16)))
    }

    /// `half_pel_row` 의 8칸. i16 로 묶을 때의 포화는 범위가 i16 안이라 자른 값을 바꾸지 않는다.
    #[inline(always)]
    fn half_pel_8(rows: [v128; 8], taps: &[v128; 4], low: v128, high: v128) -> v128 {
        let rounding = i32x4_splat(16);
        let (mut lo, mut hi) = (rounding, rounding);
        for k in 0..4 {
            lo = i32x4_add(lo, i32x4_dot_i16x8(interleave_low(rows[2 * k], rows[2 * k + 1]), taps[k]));
            hi = i32x4_add(hi, i32x4_dot_i16x8(interleave_high(rows[2 * k], rows[2 * k + 1]), taps[k]));
        }
        let packed = i16x8_narrow_i32x4(i32x4_shr(lo, 5), i32x4_shr(hi, 5));
        i16x8_min(i16x8_max(packed, low), high)
    }

    /// 16칸 한 줄: `rows[t]` = t 번째 탭이 읽는 칸들의 시작(16칸 이상).
    #[inline(always)]
    fn half_pel_16(rows: [&[i16]; 8], taps: &[v128; 4], low: v128, high: v128, out: &mut [i16]) {
        for half in [0, 8] {
            store8(half_pel_8(std::array::from_fn(|t| load8(&rows[t][half..])), taps, low, high), &mut out[half..]);
        }
    }

    pub(super) fn quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
        let (fx, fy) = (mv[0] & 3, mv[1] & 3);
        let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
        if fx == 0 && fy == 0 {
            return copy_macroblock_plane(p, ix, iy, out);
        }
        let taps = tap_pairs();
        let (low, high) = (i16x8_splat(range.low as i16), i16x8_splat(range.high as i16));
        let (columns, rows) = (quarter_pel_taps(fx), quarter_pel_taps(fy));
        let half_columns = columns.contains(&QuarterPelTap::Half);
        let half_rows = rows.contains(&QuarterPelTap::Half);
        let integer_columns = columns.iter().any(|t| *t != QuarterPelTap::Half);
        let mut horizontal = [[0i16; 16]; 23];
        if half_columns {
            let (from, to) = if half_rows { (-3, 20) } else { (0, 17) };
            for r in from..to {
                let s: &[i16; 23] = p.row::<23>(ix - 3, iy + r);
                half_pel_16(std::array::from_fn(|t| &s[t..]), &taps, low, high, &mut horizontal[(r + 3) as usize]);
            }
        }
        let mut vertical = [[0i16; 17]; 16];
        if half_rows && integer_columns {
            for (y, row) in vertical.iter_mut().enumerate() {
                let s: [&[i16; 17]; 8] = std::array::from_fn(|t| p.row::<17>(ix, iy + y as i32 + t as i32 - 3));
                half_pel_16(std::array::from_fn(|t| &s[t][..]), &taps, low, high, &mut row[..]);
                // 17번째 칸(1/4 화소 3 이 정수 자리 +1 을 읽는다)은 하나뿐이라 그냥 센다
                let acc = 16 + s.iter().zip(HALF_PEL_TAPS).map(|(r, tap)| tap * r[16] as i32).sum::<i32>();
                row[16] = (acc >> 5).clamp(range.low, range.high) as i16;
            }
        }
        let mut diagonal = [[0i16; 16]; 16];
        if half_rows && half_columns {
            for (y, row) in diagonal.iter_mut().enumerate() {
                half_pel_16(std::array::from_fn(|t| &horizontal[y + t][..]), &taps, low, high, row);
            }
        }
        let sample_row = |row: QuarterPelTap, column: QuarterPelTap, y: usize| -> &[i16] {
            match (row, column) {
                (QuarterPelTap::Integer(dy), QuarterPelTap::Integer(dx)) => p.row::<16>(ix + dx as i32, iy + (y + dy) as i32),
                (QuarterPelTap::Integer(dy), QuarterPelTap::Half) => &horizontal[y + dy + 3],
                (QuarterPelTap::Half, QuarterPelTap::Integer(dx)) => &vertical[y][dx..dx + 16],
                (QuarterPelTap::Half, QuarterPelTap::Half) => &diagonal[y],
            }
        };
        // 넷의 평균 (a + b + c + d + 2) >> 2 — 합을 dot 으로 i32 에서 센다(어떤 i16 에도 넘치지 않고, 결과는 i16 에 든다)
        let (ones, two) = (i16x8_splat(1), i32x4_splat(2));
        for (y, o) in out.chunks_exact_mut(16).enumerate() {
            let (a, b) = (sample_row(rows[0], columns[0], y), sample_row(rows[0], columns[1], y));
            let (c, d) = (sample_row(rows[1], columns[0], y), sample_row(rows[1], columns[1], y));
            for half in [0, 8] {
                let (a, b, c, d) = (load8(&a[half..]), load8(&b[half..]), load8(&c[half..]), load8(&d[half..]));
                let lo = i32x4_add(i32x4_dot_i16x8(interleave_low(a, b), ones), i32x4_dot_i16x8(interleave_low(c, d), ones));
                let hi = i32x4_add(i32x4_dot_i16x8(interleave_high(a, b), ones), i32x4_dot_i16x8(interleave_high(c, d), ones));
                store8(i16x8_narrow_i32x4(i32x4_shr(i32x4_add(lo, two), 2), i32x4_shr(i32x4_add(hi, two), 2)), &mut o[half..]);
            }
        }
    }
}

// 고르는 자리의 `unsafe { neon::… }` 는 target_feature 함수를 부르는 것뿐이다 — aarch64 타깃은 NEON 이 늘 있다.
#[cfg(target_arch = "aarch64")]
#[path = "transform_kernels_neon.rs"]
mod neon;

/// 참조 평면: 둘레에 `PLANE_MARGIN` 화소 여백(가장자리 복제)을 둔 i16 평면. 화면 밖을 가리키는 벡터도 여백 안이면 그대로 읽는다.
#[derive(Clone)]
pub(crate) struct Plane {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: usize,
    pub(crate) data: Vec<i16>,
}

pub(crate) const PLANE_MARGIN: i32 = 40;

impl Plane {
    pub(crate) fn new(width: i32, height: i32) -> Result<Plane, String> {
        let stride = (width + 2 * PLANE_MARGIN) as usize;
        Ok(Plane { width, height, stride, data: crate::try_filled_vec(stride * (height + 2 * PLANE_MARGIN) as usize, 0, "transform plane")? })
    }

    #[inline]
    pub(crate) fn index(&self, x: i32, y: i32) -> usize {
        (y + PLANE_MARGIN) as usize * self.stride + (x + PLANE_MARGIN) as usize
    }

    /// (x, y) 에서 오른쪽으로 N 화소. 범위는 호출자가 벡터 한계로 묶었다 — 넘으면 패닉이지 잘못된 값이 아니다.
    #[inline(always)]
    fn row<const N: usize>(&self, x: i32, y: i32) -> &[i16; N] {
        let i = self.index(x, y);
        self.data[i..i + N].try_into().expect("row inside the plane")
    }

    /// `extend_edges` 를 MB(16x16) 하나의 몫만: 그 MB 가 가장자리에 닿은 쪽의 여백(모서리 포함)을 다시 채운다. 여백은 가장자리 화소만으로
    /// 정해지므로, 바뀐 MB 마다 이것을 부르면 평면 전체를 다시 채운 것과 같다 — 글자 몇 자 바뀐 장에 평면 여섯 장의 여백을 다 쓰지 않는다.
    pub(crate) fn extend_edges_of_macroblock(&mut self, mbx: i32, mby: i32) {
        let (w, h, margin) = (self.width, self.height, PLANE_MARGIN as usize);
        let (x0, y0, x1, y1) = (mbx * 16, mby * 16, mbx * 16 + 16, mby * 16 + 16);
        for y in y0..y1 {
            if x0 == 0 {
                let (left, a) = (self.data[self.index(0, y)], self.index(-PLANE_MARGIN, y));
                self.data[a..a + margin].fill(left);
            }
            if x1 == w {
                let (right, b) = (self.data[self.index(w - 1, y)], self.index(w, y));
                self.data[b..b + margin].fill(right);
            }
        }
        // 위 · 아래 여백은 왼쪽 · 오른쪽 여백까지 포함한 열을 옮긴다(모서리)
        let column_start = if x0 == 0 { -PLANE_MARGIN } else { x0 };
        let column_end = if x1 == w { w + PLANE_MARGIN } else { x1 };
        let columns = (column_end - column_start) as usize;
        if y0 == 0 {
            let from = self.index(column_start, 0);
            for y in -PLANE_MARGIN..0 {
                let to = self.index(column_start, y);
                self.data.copy_within(from..from + columns, to);
            }
        }
        if y1 == h {
            let from = self.index(column_start, h - 1);
            for y in h..h + PLANE_MARGIN {
                let to = self.index(column_start, y);
                self.data.copy_within(from..from + columns, to);
            }
        }
    }

    #[cfg(test)]
    fn extend_edges(&mut self) {
        let (w, h) = (self.width, self.height);
        for y in 0..h {
            let left = self.data[self.index(0, y)];
            let right = self.data[self.index(w - 1, y)];
            let a = self.index(-PLANE_MARGIN, y);
            self.data[a..a + PLANE_MARGIN as usize].fill(left);
            let b = self.index(w, y);
            self.data[b..b + PLANE_MARGIN as usize].fill(right);
        }
        let stride = self.stride;
        for y in -PLANE_MARGIN..0 {
            let (from, to) = (self.index(-PLANE_MARGIN, 0), self.index(-PLANE_MARGIN, y));
            self.data.copy_within(from..from + stride, to);
        }
        for y in h..h + PLANE_MARGIN {
            let (from, to) = (self.index(-PLANE_MARGIN, h - 1), self.index(-PLANE_MARGIN, y));
            self.data.copy_within(from..from + stride, to);
        }
    }
}

/// MB 한 평면(16x16, 행 우선).
pub(crate) type MacroblockPlane = [i16; 256];

#[inline(always)]
pub(crate) fn copy_macroblock_plane(p: &Plane, x: i32, y: i32, out: &mut MacroblockPlane) {
    for (r, row) in out.chunks_exact_mut(16).enumerate() {
        row.copy_from_slice(p.row::<16>(x, y + r as i32));
    }
}

pub(crate) fn sum_of_absolute_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::sum_of_absolute_differences(a, b) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::sad(a, b) };
    #[cfg(not(target_arch = "aarch64"))]
    sum_of_absolute_differences_body(a, b)
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn sum_of_absolute_differences_body(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
    let mut sum = 0u32;
    for (x, y) in a.iter().zip(b) {
        sum += (*x as i32 - *y as i32).unsigned_abs();
    }
    sum
}

/// 4x4 아다마르 변환한 차의 절대값 합(SATD) — 변환 부호화 비용의 값싼 대리값이다(H.264 참조 부호기 JM 의 SATD 비용, 2003).
/// 부호기의 후보 줄 세우기에만 쓴다. 본문은 줄 넷을 한꺼번에 더하게 두어 자동 벡터화되게 했다.
pub(crate) fn sum_of_absolute_transformed_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        if let Some(sum) = unsafe { interpolation_avx2::satd_narrow(a, b) } {
            return sum;
        }
        return unsafe { avx2::sum_of_absolute_transformed_differences(a, b) };
    }
    #[cfg(target_arch = "aarch64")]
    if let Some(sum) = unsafe { neon::satd_narrow(a, b) } {
        return sum;
    }
    sum_of_absolute_transformed_differences_body(a, b)
}

#[inline(always)]
fn sum_of_absolute_transformed_differences_body(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
    let mut sum = 0u32;
    for by in 0..4 {
        let mut d = [[0i32; 16]; 4];
        for (r, row) in d.iter_mut().enumerate() {
            let at = (by * 4 + r) * 16;
            for x in 0..16 {
                row[x] = a[at + x] as i32 - b[at + x] as i32;
            }
        }
        // 세로 4점 아다마르(블록 넷을 한 줄 16칸에 나란히)
        let mut v = [[0i32; 16]; 4];
        for x in 0..16 {
            let (s0, s1, d0, d1) = (d[0][x] + d[1][x], d[2][x] + d[3][x], d[0][x] - d[1][x], d[2][x] - d[3][x]);
            v[0][x] = s0 + s1;
            v[1][x] = s0 - s1;
            v[2][x] = d0 + d1;
            v[3][x] = d0 - d1;
        }
        // 가로 4점 아다마르
        for row in &v {
            for block in row.chunks_exact(4) {
                let (s0, s1, d0, d1) = (block[0] + block[1], block[2] + block[3], block[0] - block[1], block[2] - block[3]);
                sum += (s0 + s1).unsigned_abs() + (s0 - s1).unsigned_abs() + (d0 + d1).unsigned_abs() + (d0 - d1).unsigned_abs();
            }
        }
    }
    sum
}

pub(crate) fn sum_of_squared_differences(a: &MacroblockPlane, b: &MacroblockPlane) -> i64 {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::sum_of_squared_differences(a, b) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::ssd(a, b) };
    #[cfg(not(target_arch = "aarch64"))]
    sum_of_squared_differences_body(a, b)
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn sum_of_squared_differences_body(a: &MacroblockPlane, b: &MacroblockPlane) -> i64 {
    // 한 평면의 합은 256 · 2040² 이라 i32 에 들어간다
    let mut sum = 0i32;
    for (x, y) in a.iter().zip(b) {
        let d = *x as i32 - *y as i32;
        sum += d * d;
    }
    sum as i64
}

/// 동영상 프로필의 색 잔차 내리기(부호기): r = 원본 − 예측(16x16)을 2x2 칸마다 (r00 + r01 + r10 + r11 + 2) >> 2 로 `out` 의 왼쪽 위 8x8 에
/// (줄 간격 16 — 밝기 8x8 블록과 같은 자리라 `forward_dct8_of_residual` 을 그대로 쓴다). `>>` 는 산술 시프트라 음수도 같은 식이다.
/// r ∈ [−1024, 1024] 라 합은 ±4096, 결과는 i16 안이다.
pub(crate) fn downsample_chroma_residual(source: &MacroblockPlane, prediction: &MacroblockPlane, out: &mut MacroblockPlane) {
    downsample_chroma_residual_body(source, prediction, out)
}

#[inline(always)]
fn downsample_chroma_residual_body(source: &MacroblockPlane, prediction: &MacroblockPlane, out: &mut MacroblockPlane) {
    for y in 0..8 {
        for x in 0..8 {
            let mut sum = 0i32;
            for i in [2 * y * 16 + 2 * x, 2 * y * 16 + 2 * x + 1, (2 * y + 1) * 16 + 2 * x, (2 * y + 1) * 16 + 2 * x + 1] {
                sum += source[i] as i32 - prediction[i] as i32;
            }
            out[y * 16 + x] = ((sum + 2) >> 2) as i16;
        }
    }
}

/// 동영상 프로필의 색 시험(부호기)의 내리기 + 8x8 정변환 = `forward_dct8_of_residual(내리기(원본, 예측))`. x86_64 AVX2 는 반 해상도 잔차를
/// 배열에 쓰지 않고 레지스터에서 바로 변환한다(색 시험은 후보마다 평면 둘씩 불린다).
pub(crate) fn forward_dct8_of_downsampled_chroma_residual(source: &MacroblockPlane, prediction: &MacroblockPlane) -> [i32; 64] {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { dct_avx2::forward8_of_downsampled_residual(source, prediction) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::forward8_of_downsampled_residual(source, prediction) };
    #[allow(unreachable_code)]
    let mut half = [0i16; 256];
    downsample_chroma_residual(source, prediction, &mut half);
    forward_dct8_of_residual(&half, None, 0, 0)
}

/// 동영상 프로필 색 블록의 복원(부호기): `add_upsampled_chroma_residual(예측, inverse_dct(역양자화, 8))` — 복호기의
/// `reconstruct_half_resolution_chroma` 와 같은 화소다. `levels` 는 행 우선 8x8 수준값(양자화가 낸 것 — |값| ≤ `LEVEL_MAX`, 끝 뒤 자리는 0 이라
/// 칸마다 역양자화해도 지그재그 순으로 끝까지 한 것과 같다). x86_64 AVX2 는 계수 · 잔차를 배열에 쓰지 않고 올려 더하기를 i16 칸에서 센다
/// (`avx2::upsampled_chroma_rows`): 예측이 색 범위(±512) 안이면 clamp(p + d, ±512) = clamp(p + clamp(d, ±1024), ±512) 이고(|d| > 1024 면 두 쪽 다
/// 같은 끝으로 잘린다) |p + clamp(d)| ≤ 1536 이라 i16 덧셈이 넘치지 않는다. 예측은 늘 색 범위 안이다 — 8탭 보간 · 밝기 보상은 색 범위로
/// 자르고, 쌍선형 · 정수 복사는 평면 값의 가중 평균 · 그대로이며 평면 값은 복원(자름) · 디블로킹(자름) · RGB → YCbCr(±510)에서만 오고, 화면내
/// 평평한 예측은 (±4096 + 4) >> 3 이다. 그 밖의 예측에서는 AVX2 길이 본문과 다를 수 있다.
pub(crate) fn reconstruct_half_resolution_chroma_of_levels(levels: &[i32; 64], step: i32, prediction: &MacroblockPlane, out: &mut MacroblockPlane) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { dct_avx2::reconstruct_half_resolution_chroma_of_levels(levels, step, prediction, out) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::reconstruct_half_resolution_chroma_of_levels(levels, step, prediction, out) };
    #[allow(unreachable_code)]
    let mut c = [0i32; 256];
    for (c, &level) in c.iter_mut().zip(levels) {
        *c = dequantize_level(level, step);
    }
    add_upsampled_chroma_residual(prediction, &inverse_dct(&c, 8), out);
}

/// 동영상 프로필 색 시험의 왜곡: SSD(원본, `reconstruct_half_resolution_chroma_of_levels` 의 복원). 원본 · 예측은 색 범위 안이다(예측은
/// 그 함수 위 주석, 원본은 RGB → YCbCr). x86_64 AVX2 는 복원을 배열에 쓰지 않고 레지스터에서 바로 잰다.
pub(crate) fn half_resolution_chroma_distortion(levels: &[i32; 64], step: i32, prediction: &MacroblockPlane, source: &MacroblockPlane) -> i64 {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { dct_avx2::half_resolution_chroma_distortion(levels, step, prediction, source) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::half_resolution_chroma_distortion(levels, step, prediction, source) };
    #[allow(unreachable_code)]
    let mut restored = [0i16; 256];
    reconstruct_half_resolution_chroma_of_levels(levels, step, prediction, &mut restored);
    sum_of_squared_differences(source, &restored)
}

/// 동영상 프로필의 색 복원: 반 해상도 잔차 d(8x8, 줄 간격 8 — `inverse_dct` 의 앞 64칸)를 최근접(2x2 되풀이)으로 올려 전 해상도 예측에
/// 더하고 색 범위로 자른다 — out(x, y) = clamp(예측(x, y) + d(x >> 1, y >> 1), −512, 512). d 는 i32 라 합이 넘치지 않는다
/// (`reconstruct_half_resolution_chroma` 의 범위).
pub(crate) fn add_upsampled_chroma_residual(prediction: &MacroblockPlane, residual: &[i32; 256], out: &mut MacroblockPlane) {
    add_upsampled_chroma_residual_body(prediction, residual, out)
}

#[inline(always)]
fn add_upsampled_chroma_residual_body(prediction: &MacroblockPlane, residual: &[i32; 256], out: &mut MacroblockPlane) {
    for y in 0..16 {
        for x in 0..16 {
            out[y * 16 + x] = (prediction[y * 16 + x] as i32 + residual[(y >> 1) * 8 + (x >> 1)]).clamp(CHROMA_RANGE.low, CHROMA_RANGE.high) as i16;
        }
    }
}

/// 정수 화소 자리(벡터 0)의 SAD — 예측을 만들지 않고 참조 평면에서 바로 잰다.
#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
pub(crate) fn sum_of_absolute_differences_at(p: &Plane, x: i32, y: i32, source: &MacroblockPlane) -> u32 {
    let mut sum = 0u32;
    for (r, s) in source.chunks_exact(16).enumerate() {
        for (a, b) in p.row::<16>(x, y + r as i32).iter().zip(s) {
            sum += (*a as i32 - *b as i32).unsigned_abs();
        }
    }
    sum
}

/// MPEG-4 Visual(1999) 반화소 8탭 필터(/32).
const HALF_PEL_TAPS: [i32; 8] = [-1, 3, -6, 20, 20, -6, 3, -1];

/// 1/4 화소 격자의 한 축: 두 표본이 정수 자리(+0 · +1)인지 반화소 자리인지. fraction 0 → (정, 정), 1 → (정, 반), 2 → (반, 반), 3 → (반, 정+1).
#[derive(Clone, Copy, PartialEq)]
enum QuarterPelTap {
    Integer(usize),
    Half,
}

fn quarter_pel_taps(fraction: i32) -> [QuarterPelTap; 2] {
    match fraction {
        0 => [QuarterPelTap::Integer(0), QuarterPelTap::Integer(0)],
        1 => [QuarterPelTap::Integer(0), QuarterPelTap::Half],
        2 => [QuarterPelTap::Half, QuarterPelTap::Half],
        _ => [QuarterPelTap::Half, QuarterPelTap::Integer(1)],
    }
}

/// 평면 값의 범위(x4 정밀도): 밝기 0..=1020, 색 -512..=512. 반화소 필터의 넘침을 이 안으로 자른다.
#[derive(Clone, Copy)]
pub(crate) struct SampleRange {
    pub(crate) low: i32,
    pub(crate) high: i32,
}

pub(crate) const LUMA_RANGE: SampleRange = SampleRange { low: 0, high: 1020 };
pub(crate) const CHROMA_RANGE: SampleRange = SampleRange { low: -512, high: 512 };

/// 8탭 반화소 한 줄: out[c] = clamp((16 + Σ_t 탭[t] · rows[t][c]) >> 5, 범위).
#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn half_pel_row<const N: usize>(rows: [&[i16]; 8], range: SampleRange, out: &mut [i16; N]) {
    let mut acc = [16i32; N];
    for (row, tap) in rows.iter().zip(HALF_PEL_TAPS) {
        let row = &row[..N];
        for c in 0..N {
            acc[c] += tap * row[c] as i32;
        }
    }
    for c in 0..N {
        out[c] = (acc[c] >> 5).clamp(range.low, range.high) as i16;
    }
}

/// 1/4 화소 예측 16x16(MPEG-4 Visual 식): 반화소는 8탭, 1/4 화소는 가까운 두(또는 네) 격자값의 평균. 4:4:4 라 색 평면도 밝기와 같은
/// 해상도여서 같은 필터를 쓴다(값 범위만 다르다).
/// 격자는 정수 · 가로 반 · 세로 반 · 대각 반(가로 반 값에 세로 8탭) 넷이고, 이 블록의 위상에 필요한 것만 만든다.
/// 호출자가 벡터를 여백 안으로 묶었다(8탭이 양옆 3 · 4 화소를 더 읽는다).
pub(crate) fn interpolate_quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::interpolate_quarter_pel(p, x0, y0, mv, range, out) };
    }
    #[cfg(target_arch = "aarch64")]
    unsafe { neon::quarter_pel(p, x0, y0, mv, range, out) };
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    interpolation_simd128::quarter_pel(p, x0, y0, mv, range, out);
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "wasm32", target_feature = "simd128"))))]
    interpolate_quarter_pel_body(p, x0, y0, mv, range, out);
}

pub(crate) fn interpolate_luma_quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
    interpolate_quarter_pel(p, x0, y0, mv, LUMA_RANGE, out)
}

pub(crate) fn interpolate_chroma_quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
    interpolate_quarter_pel(p, x0, y0, mv, CHROMA_RANGE, out)
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn interpolate_quarter_pel_body(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
    let (fx, fy) = (mv[0] & 3, mv[1] & 3);
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    if fx == 0 && fy == 0 {
        return copy_macroblock_plane(p, ix, iy, out);
    }
    let (columns, rows) = (quarter_pel_taps(fx), quarter_pel_taps(fy));
    let half_columns = columns.contains(&QuarterPelTap::Half);
    let half_rows = rows.contains(&QuarterPelTap::Half);
    let integer_columns = columns.iter().any(|t| *t != QuarterPelTap::Half);
    // horizontal[r + 3] = 정수 행 r 의 가로 반화소(열 0..16). 대각이 필요하면 행 -3..20, 아니면 0..17
    let mut horizontal = [[0i16; 16]; 23];
    if half_columns {
        let (from, to) = if half_rows { (-3, 20) } else { (0, 17) };
        for r in from..to {
            let s: &[i16; 23] = p.row::<23>(ix - 3, iy + r);
            half_pel_row([&s[0..], &s[1..], &s[2..], &s[3..], &s[4..], &s[5..], &s[6..], &s[7..]], range, &mut horizontal[(r + 3) as usize]);
        }
    }
    let mut vertical = [[0i16; 17]; 16];
    if half_rows && integer_columns {
        for (y, row) in vertical.iter_mut().enumerate() {
            let s = |t: i32| -> &[i16] { p.row::<17>(ix, iy + y as i32 + t - 3) };
            half_pel_row([s(0), s(1), s(2), s(3), s(4), s(5), s(6), s(7)], range, row);
        }
    }
    let mut diagonal = [[0i16; 16]; 16];
    if half_rows && half_columns {
        for (y, row) in diagonal.iter_mut().enumerate() {
            let h = &horizontal[y..y + 8];
            half_pel_row([&h[0], &h[1], &h[2], &h[3], &h[4], &h[5], &h[6], &h[7]], range, row);
        }
    }
    let sample_row = |row: QuarterPelTap, column: QuarterPelTap, y: usize| -> &[i16] {
        match (row, column) {
            (QuarterPelTap::Integer(dy), QuarterPelTap::Integer(dx)) => p.row::<16>(ix + dx as i32, iy + (y + dy) as i32),
            (QuarterPelTap::Integer(dy), QuarterPelTap::Half) => &horizontal[y + dy + 3],
            (QuarterPelTap::Half, QuarterPelTap::Integer(dx)) => &vertical[y][dx..dx + 16],
            (QuarterPelTap::Half, QuarterPelTap::Half) => &diagonal[y],
        }
    };
    for (y, o) in out.chunks_exact_mut(16).enumerate() {
        let (a, b) = (&sample_row(rows[0], columns[0], y)[..16], &sample_row(rows[0], columns[1], y)[..16]);
        let (c, d) = (&sample_row(rows[1], columns[0], y)[..16], &sample_row(rows[1], columns[1], y)[..16]);
        for x in 0..16 {
            o[x] = ((a[x] as i32 + b[x] as i32 + c[x] as i32 + d[x] as i32 + 2) >> 2) as i16;
        }
    }
}

/// 쌍선형 1/4 화소 가중치(w00, w01, w10, w11) — 합이 16. 평면 값이 -512..=1020 이라 가중합이 i16 에 들어간다.
#[inline(always)]
fn bilinear_weights(mv: [i32; 2]) -> [i16; 4] {
    let (fx, fy) = ((mv[0] & 3) as i16, (mv[1] & 3) as i16);
    [(4 - fx) * (4 - fy), fx * (4 - fy), (4 - fx) * fy, fx * fy]
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn bilinear_row(a: &[i16; 17], b: &[i16; 17], w: [i16; 4]) -> [i16; 16] {
    let mut v = [0i16; 16];
    for x in 0..16 {
        v[x] = (w[0] * a[x] + w[1] * a[x + 1] + w[2] * b[x] + w[3] * b[x + 1] + 8) >> 4;
    }
    v
}

/// 쌍선형 1/4 화소 예측 16x16. 색의 부드러운 예측이다(밝기 탐색은 `bilinear_sum_of_absolute_differences`).
pub(crate) fn interpolate_bilinear(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::interpolate_bilinear(p, x0, y0, mv, out) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::bilinear(p, x0, y0, mv, out) };
    #[cfg(not(target_arch = "aarch64"))]
    interpolate_bilinear_body(p, x0, y0, mv, out)
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn interpolate_bilinear_body(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
        return copy_macroblock_plane(p, ix, iy, out);
    }
    let w = bilinear_weights(mv);
    for (y, o) in out.chunks_exact_mut(16).enumerate() {
        let y = iy + y as i32;
        o.copy_from_slice(&bilinear_row(p.row::<17>(ix, y), p.row::<17>(ix, y + 1), w));
    }
}

/// 쌍선형 1/4 화소 예측과 원본의 SAD — 예측을 쓰지 않고 바로 잰다(인코더 움직임 탐색).
pub(crate) fn bilinear_sum_of_absolute_differences(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], source: &MacroblockPlane) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::bilinear_sum_of_absolute_differences(p, x0, y0, mv, source) };
    }
    #[cfg(target_arch = "aarch64")]
    return unsafe { neon::bilinear_sad(p, x0, y0, mv, source) };
    #[cfg(not(target_arch = "aarch64"))]
    bilinear_sum_of_absolute_differences_body(p, x0, y0, mv, source)
}

#[cfg_attr(all(target_arch = "aarch64", not(test)), allow(dead_code))]
#[inline(always)]
fn bilinear_sum_of_absolute_differences_body(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], source: &MacroblockPlane) -> u32 {
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
        return sum_of_absolute_differences_at(p, ix, iy, source);
    }
    let w = bilinear_weights(mv);
    let mut sum = 0u32;
    for (y, s) in source.chunks_exact(16).enumerate() {
        let y = iy + y as i32;
        let v = bilinear_row(p.row::<17>(ix, y), p.row::<17>(ix, y + 1), w);
        for (a, b) in v.iter().zip(s) {
            sum += (*a as i32 - *b as i32).unsigned_abs();
        }
    }
    sum
}

/// 데드존 양자화 ⌊(|c| · 16 + 데드존) / 간격⌋ 을 나눗셈 없이: 분자 < 2^20, 간격 < 2^13 이면 ⌊n · ⌈2^33 / s⌉ / 2^33⌋ 이 정확하다(시험).
#[derive(Clone, Copy)]
pub(crate) struct DeadzoneQuantizer {
    pub(crate) step: i32,
    deadzone: u32,
    /// ⌈2^33 / 간격⌉ < 2^29 — u32 라 곱이 32x32→64 한 번이다
    reciprocal: u32,
    /// 수준값이 0 인 가장 큰 크기(4095 까지만 센다) — 블록 전체가 이 안이면 AVX2 양자화가 수준값 셈을 건너뛴다(같은 값)
    zero_magnitude_max: u32,
}

pub(crate) const LEVEL_MAX: u32 = 16383;

impl DeadzoneQuantizer {
    /// 화면내는 간격의 1/3, 인터는 1/6 을 올려 준다.
    pub(crate) fn new(step: i32, intra: bool) -> DeadzoneQuantizer {
        // 역수가 u32 에 들고(간격 ≥ 3) 위 정확성 조건이 서는(간격 < 2^13) 범위 — 변환층 간격 표는 32 ..= 7680 이다
        let step = step.clamp(3, (1 << 13) - 1);
        let mut q = DeadzoneQuantizer { step, deadzone: (if intra { step / 3 } else { step / 6 }) as u32, reciprocal: (1u64 << 33).div_ceil(step as u64) as u32, zero_magnitude_max: 0 };
        // 크기가 늘면 수준값도 줄지 않는다 — 0 인 끝을 반으로 나눠 찾는다(level(0) 은 늘 0: 데드존 < 간격)
        let (mut low, mut high) = (0u32, 4095u32);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if q.level(middle) == 0 {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        q.zero_magnitude_max = low;
        q
    }

    #[inline(always)]
    pub(crate) fn level(&self, magnitude: u32) -> u32 {
        let numerator = (magnitude.min(1 << 15) * 16 + self.deadzone).min((1 << 20) - 1);
        (((numerator as u64 * self.reciprocal as u64) >> 33) as u32).min(LEVEL_MAX)
    }
}

/// 수준값 하나를 되돌린 크기(x4 화소 영역 계수).
#[inline(always)]
pub(crate) fn dequantize_level(level: i32, step: i32) -> i32 {
    let a = ((level.unsigned_abs() as i64 * step as i64 + 8) >> 4).min(32767) as i32;
    if level < 0 {
        -a
    } else {
        a
    }
}

/// 블록 하나를 양자화한 결과의 비트 추정 재료.
#[derive(Clone, Copy, Default)]
pub(crate) struct QuantizedBlockStats {
    /// 계수 영역 제곱 오차(직교 변환이라 화소 SSE 와 같은 단위)
    pub(crate) distortion: i64,
    pub(crate) nonzero: u32,
    /// Σ bitlen(|수준값|)
    pub(crate) length_sum: u32,
    /// 마지막 0 아닌 계수의 지그재그 위치 + 1(없으면 0)
    pub(crate) end: u32,
}

/// 계수(행 우선, N = 64 · 256)를 양자화해 수준값(행 우선)과 추정 재료를 낸다. `zigzag_position[i]` = 행 우선 자리 i 의 지그재그 순번.
#[cfg(test)]
pub(crate) fn quantize_block<const N: usize>(coefficients: &[i32; N], levels: &mut [i32; N], zigzag_position: &[u8; N], quantizer: &DeadzoneQuantizer) -> QuantizedBlockStats {
    quantize_block_with_nonzero_mask(coefficients, levels, zigzag_position, quantizer, &mut [0; 4]).0
}

/// 0 아닌 수준값의 행 우선 자리: 자리 i = 낱말 i / 64 의 비트 i % 64(256칸까지).
pub(crate) type NonzeroMask = [u64; 4];

/// `quantize_block` 에 더해, AVX2 · NEON 길이면 0 아닌 수준값 자리를 `nonzero` 에 덤으로 내고 true 다. 스칼라 길은 false — 거기서 칸마다 비트를
/// 모으면 그 비트로 아끼는 계수 줄이기의 훑기보다 비싸다.
pub(crate) fn quantize_block_with_nonzero_mask<const N: usize>(
    coefficients: &[i32; N],
    levels: &mut [i32; N],
    zigzag_position: &[u8; N],
    quantizer: &DeadzoneQuantizer,
    nonzero: &mut NonzeroMask,
) -> (QuantizedBlockStats, bool) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return (unsafe { avx2::quantize_block(coefficients, levels, zigzag_position, quantizer, nonzero) }, true);
    }
    #[cfg(target_arch = "aarch64")]
    return (unsafe { neon::quantize_block(coefficients, levels, zigzag_position, quantizer, nonzero) }, true);
    #[allow(unreachable_code)]
    let _ = nonzero;
    (quantize_block_body(coefficients, levels, zigzag_position, quantizer), false)
}

/// 두 번 훑는다: 수준값 · 왜곡(갈래 없는 식이라 벡터화된다), 그다음 0 아닌 수 · 비트 길이(f32 지수 — 수준값 < 2^24 라 정확) · 끝 자리.
#[inline(always)]
fn quantize_block_body<const N: usize>(coefficients: &[i32; N], levels: &mut [i32; N], zigzag_position: &[u8; N], quantizer: &DeadzoneQuantizer) -> QuantizedBlockStats {
    let step = quantizer.step as u32;
    let mut magnitudes = [0u32; N];
    let mut distortion = 0i64;
    for i in 0..N {
        let c = coefficients[i];
        let magnitude = c.unsigned_abs().min(1 << 15);
        let l = quantizer.level(magnitude);
        let restored = ((l * step + 8) >> 4).min(32767);
        let e = magnitude as i32 - restored as i32;
        distortion += (e * e) as i64;
        magnitudes[i] = l;
        levels[i] = if c < 0 { -(l as i32) } else { l as i32 };
    }
    let (mut nonzero, mut length_sum, mut end) = (0u32, 0u32, 0u32);
    for i in 0..N {
        let l = magnitudes[i];
        let coded = l != 0;
        nonzero += coded as u32;
        length_sum += if coded { ((l as f32).to_bits() >> 23) - 126 } else { 0 };
        end = end.max(if coded { zigzag_position[i] as u32 + 1 } else { 0 });
    }
    QuantizedBlockStats { distortion, nonzero, length_sum, end }
}

/// H.263 Annex J(1998) 식 디블로킹의 한 경계 8칸: `lanes[0..4]` = 경계 양쪽 두 화소씩(a b | c d), 칸마다 같은 식을 쓴다(나눗셈은 0 쪽 버림).
pub(crate) fn deblock_eight(lanes: &mut [[i16; 8]; 4], strength: i32, lo: i32, hi: i32) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::deblock_eight(lanes, strength, lo, hi) };
    }
    deblock_eight_body(lanes, strength, lo, hi)
}

/// 세로 경계 하나: 경계를 사이에 둔 네 화소(`rows[y * stride + k]`, k = 0..4)를 8줄에서 모아 거르고 되돌린다.
pub(crate) fn deblock_vertical_edge(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    deblock_simd128::vertical_edge(rows, stride, strength, lo, hi);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    deblock_vertical_edge_body(rows, stride, strength, lo, hi);
}

#[inline(always)]
fn deblock_vertical_edge_body(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
    let mut lanes = [[0i16; 8]; 4];
    for y in 0..8 {
        for (k, lane) in lanes.iter_mut().enumerate() {
            lane[y] = rows[y * stride + k];
        }
    }
    deblock_eight(&mut lanes, strength, lo, hi);
    for y in 0..8 {
        for (k, lane) in lanes.iter().enumerate() {
            rows[y * stride + k] = lane[y];
        }
    }
}

/// 가로 경계 하나: 경계 위아래 네 줄(`rows[k * stride..][..8]`)이 각각 이어진 8화소다.
pub(crate) fn deblock_horizontal_edge(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    deblock_simd128::horizontal_edge(rows, stride, strength, lo, hi);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    deblock_horizontal_edge_body(rows, stride, strength, lo, hi);
}

#[inline(always)]
fn deblock_horizontal_edge_body(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
    let mut lanes: [[i16; 8]; 4] = std::array::from_fn(|k| rows[k * stride..k * stride + 8].try_into().expect("8 pixels"));
    deblock_eight(&mut lanes, strength, lo, hi);
    for (k, lane) in lanes.iter().enumerate() {
        rows[k * stride..k * stride + 8].copy_from_slice(lane);
    }
}

/// 뷰어(wasm simd128)의 경계 거르기: `deblock_eight_body` 의 식을 i32 네 칸 둘로 세고, 평면에서 바로 읽고 쓴다(세로 경계는 8줄 x 4화소를
/// 벡터 안에서 전치한다 — 칸마다 모으고 되돌리는 것이 거르기만큼 들었다). 0 쪽 버림 나눗셈은 음수에 (2^k − 1) 을 더한 뒤 시프트한다
/// (그냥 시프트하면 음수에서 내림이 되어 값이 다르다). 값은 본문과 같다(`kernel_self_check`).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod deblock_simd128 {
    use core::arch::wasm32::*;

    /// t / 2^k (0 쪽 버림).
    #[inline(always)]
    fn divide_toward_zero(t: v128, k: u32) -> v128 {
        i32x4_shr(i32x4_add(t, v128_and(i32x4_shr(t, 31), i32x4_splat((1 << k) - 1))), k)
    }

    /// 네 칸: [a, b, c, d] → 거른 [a, b, c, d](lo..=hi).
    #[inline(always)]
    fn four(a: v128, b: v128, c: v128, d: v128, strength: v128, lo: v128, hi: v128) -> [v128; 4] {
        let zero = i32x4_splat(0);
        let delta = divide_toward_zero(i32x4_sub(i32x4_add(i32x4_sub(a, i32x4_shl(b, 2)), i32x4_shl(c, 2)), d), 3);
        let magnitude = i32x4_abs(delta);
        let d1_magnitude = i32x4_max(i32x4_sub(magnitude, i32x4_shl(i32x4_max(i32x4_sub(magnitude, strength), zero), 1)), zero);
        let sign = i32x4_shr(delta, 31);
        let d1 = i32x4_sub(v128_xor(d1_magnitude, sign), sign);
        let half = i32x4_shr(d1_magnitude, 1);
        let d2 = i32x4_min(i32x4_max(divide_toward_zero(i32x4_sub(a, d), 2), i32x4_neg(half)), half);
        let clamp = |v: v128| i32x4_min(i32x4_max(v, lo), hi);
        [clamp(i32x4_sub(a, d2)), clamp(i32x4_add(b, d1)), clamp(i32x4_sub(c, d1)), clamp(i32x4_add(d, d2))]
    }

    /// i16 여덟 칸 넷(a b c d) → 거른 넷. 자른 값은 lo..=hi(i16 안)라 다시 묶을 때 포화가 일어나지 않는다.
    #[inline(always)]
    fn eight(lanes: [v128; 4], strength: i32, lo: i32, hi: i32) -> [v128; 4] {
        let (strength, lo, hi) = (i32x4_splat(strength), i32x4_splat(lo), i32x4_splat(hi));
        let low = four(i32x4_extend_low_i16x8(lanes[0]), i32x4_extend_low_i16x8(lanes[1]), i32x4_extend_low_i16x8(lanes[2]), i32x4_extend_low_i16x8(lanes[3]), strength, lo, hi);
        let high = four(i32x4_extend_high_i16x8(lanes[0]), i32x4_extend_high_i16x8(lanes[1]), i32x4_extend_high_i16x8(lanes[2]), i32x4_extend_high_i16x8(lanes[3]), strength, lo, hi);
        std::array::from_fn(|k| i16x8_narrow_i32x4(low[k], high[k]))
    }

    pub(super) fn horizontal_edge(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
        let rows = &mut rows[..3 * stride + 8];
        let lanes = std::array::from_fn(|k| {
            let row = &rows[k * stride..k * stride + 8];
            // SAFETY: 위에서 자른 i16 여덟 칸(16바이트)을 읽는다 — v128_load 는 정렬을 요구하지 않는다
            unsafe { v128_load(row.as_ptr() as *const v128) }
        });
        for (k, lane) in eight(lanes, strength, lo, hi).into_iter().enumerate() {
            let row = &mut rows[k * stride..k * stride + 8];
            // SAFETY: 위에서 자른 i16 여덟 칸에 쓴다
            unsafe { v128_store(row.as_mut_ptr() as *mut v128, lane) };
        }
    }

    pub(super) fn vertical_edge(rows: &mut [i16], stride: usize, strength: i32, lo: i32, hi: i32) {
        let rows = &mut rows[..7 * stride + 4];
        // 줄 y 의 네 화소(8바이트)를 줄 둘씩 한 벡터에: [a b c d | a b c d]
        let pairs: [v128; 4] = std::array::from_fn(|pair| {
            let [first, second] = [2 * pair, 2 * pair + 1].map(|y| {
                let row = &rows[y * stride..y * stride + 4];
                // SAFETY: 위에서 자른 i16 네 칸(8바이트)을 읽는다
                unsafe { v128_load64_zero(row.as_ptr() as *const u64) }
            });
            i64x2_shuffle::<0, 2>(first, second)
        });
        // 8줄 x 4화소 → 4칸 x 8줄: q = 줄 (0,2) · (1,3) 끼리 엮고, t = [줄 0..4 의 a | b], [c | d] …
        let q = [0, 1].map(|half| [i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(pairs[2 * half], pairs[2 * half + 1]), i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(pairs[2 * half], pairs[2 * half + 1])]);
        let t = q.map(|[even, odd]| [i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(even, odd), i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(even, odd)]);
        let lanes = [i64x2_shuffle::<0, 2>(t[0][0], t[1][0]), i64x2_shuffle::<1, 3>(t[0][0], t[1][0]), i64x2_shuffle::<0, 2>(t[0][1], t[1][1]), i64x2_shuffle::<1, 3>(t[0][1], t[1][1])];
        let [a, b, c, d] = eight(lanes, strength, lo, hi);
        // 되돌리기: 줄 0..4 의 [a | b] · [c | d], 줄 4..8 의 것 → 줄 둘씩 [a b c d | a b c d]
        for (half, (ab, cd)) in [(i64x2_shuffle::<0, 2>(a, b), i64x2_shuffle::<0, 2>(c, d)), (i64x2_shuffle::<1, 3>(a, b), i64x2_shuffle::<1, 3>(c, d))].into_iter().enumerate() {
            let pairs = [i16x8_shuffle::<0, 4, 8, 12, 1, 5, 9, 13>(ab, cd), i16x8_shuffle::<2, 6, 10, 14, 3, 7, 11, 15>(ab, cd)];
            for (p, pair) in pairs.into_iter().enumerate() {
                let y = half * 4 + 2 * p;
                let first = &mut rows[y * stride..y * stride + 4];
                // SAFETY(아래 둘): 위에서 자른 i16 네 칸(8바이트)에 쓴다
                unsafe { v128_store64_lane::<0>(pair, first.as_mut_ptr() as *mut u64) };
                let second = &mut rows[(y + 1) * stride..(y + 1) * stride + 4];
                unsafe { v128_store64_lane::<1>(pair, second.as_mut_ptr() as *mut u64) };
            }
        }
    }
}

#[inline(always)]
fn deblock_eight_body(lanes: &mut [[i16; 8]; 4], strength: i32, lo: i32, hi: i32) {
    let [a, b, c, d] = *lanes;
    let mut out = [[0i16; 8]; 4];
    for k in 0..8 {
        let (a, b, c, d) = (a[k] as i32, b[k] as i32, c[k] as i32, d[k] as i32);
        let delta = (a - 4 * b + 4 * c - d) / 8;
        let magnitude = delta.abs();
        let d1_magnitude = (magnitude - 2 * (magnitude - strength).max(0)).max(0);
        let d1 = if delta < 0 { -d1_magnitude } else { d1_magnitude };
        let d2 = ((a - d) / 4).clamp(-(d1_magnitude / 2), d1_magnitude / 2);
        out[0][k] = (a - d2).clamp(lo, hi) as i16;
        out[1][k] = (b + d1).clamp(lo, hi) as i16;
        out[2][k] = (c - d1).clamp(lo, hi) as i16;
        out[3][k] = (d + d2).clamp(lo, hi) as i16;
    }
    *lanes = out;
}

/// YCbCr(x4 정밀도) 한 줄 → RGB(0x00RRGGBB). `rgb_to_ycbcr` 의 역(BT.709, 정수).
pub(crate) fn ycbcr_row_to_rgb(luma: &[i16], cb: &[i16], cr: &[i16], out: &mut [u32]) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::ycbcr_row_to_rgb(luma, cb, cr, out) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    let (luma, cb, cr, out) = {
        let done = ycbcr_simd128::row_to_rgb(luma, cb, cr, out);
        (&luma[done..], &cb[done..], &cr[done..], &mut out[done..])
    };
    ycbcr_row_to_rgb_body(luma, cb, cr, out)
}

/// RGB 16화소 → YCbCr(x4 정밀도) 세 평면 — `rgb_to_ycbcr` 를 16칸 묶음으로(같은 정수식이라 값이 같다).
#[inline(always)]
pub(crate) fn rgb_row_to_ycbcr(rgb: &[u32; 16], out: [&mut [i16; 16]; 3]) {
    #[cfg(target_arch = "x86_64")]
    if avx2_available() {
        return unsafe { avx2::rgb_row_to_ycbcr(rgb, out) };
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    ycbcr_simd128::row_from_rgb(rgb, out);
    #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
    rgb_row_to_ycbcr_body(rgb, out);
}

#[inline(always)]
fn rgb_row_to_ycbcr_body(rgb: &[u32; 16], [luma, cb, cr]: [&mut [i16; 16]; 3]) {
    for k in 0..16 {
        let v = rgb[k];
        let (r, g, b) = (((v >> 16) & 255) as i32, ((v >> 8) & 255) as i32, (v & 255) as i32);
        let y = r * 3483 + g * 11718 + b * 1183;
        luma[k] = ((y + 2048) >> 12) as i16;
        cb[k] = (((((b << 14) - y) >> 7) * 35318 + (1 << 20)) >> 21) as i16;
        cr[k] = (((((r << 14) - y) >> 7) * 41615 + (1 << 20)) >> 21) as i16;
    }
}

#[inline(always)]
fn ycbcr_row_to_rgb_body(luma: &[i16], cb: &[i16], cr: &[i16], out: &mut [u32]) {
    for (((o, &luma), &cb), &cr) in out.iter_mut().zip(luma).zip(cb).zip(cr) {
        let (luma, cb, cr) = (luma as i32 * 4096 + 8192, cb as i32, cr as i32);
        let red = ((luma + cr * 6451) >> 14).clamp(0, 255) as u32;
        let green = ((luma - cb * 767 - cr * 1917) >> 14).clamp(0, 255) as u32;
        let blue = ((luma + cb * 7601) >> 14).clamp(0, 255) as u32;
        *o = (red << 16) | (green << 8) | blue;
    }
}

/// 뷰어(wasm simd128)의 색 변환. `ycbcr_row_to_rgb`: 8화소씩 같은 식을 i32 칸으로 세고, 0..=255 자르기는 i32 → i16 → u8 포화 묶기가
/// 한다(어느 i16 입력에서도 식이 i32 를 넘치지 않는다). 바이트 섞기로 0x00RRGGBB 를 만든다. `rgb_row_to_ycbcr`: 4화소씩 같은 식.
/// 값은 본문과 같다(`kernel_self_check`).
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod ycbcr_simd128 {
    use core::arch::wasm32::*;

    #[inline(always)]
    fn load8(s: &[i16]) -> v128 {
        let s = &s[..8];
        // SAFETY: 위에서 자른 i16 여덟 칸(16바이트)을 읽는다 — v128_load 는 정렬을 요구하지 않는다
        unsafe { v128_load(s.as_ptr() as *const v128) }
    }

    #[inline(always)]
    fn store4(v: v128, out: &mut [u32]) {
        let out = &mut out[..4];
        // SAFETY: 위에서 자른 u32 네 칸에 쓴다
        unsafe { v128_store(out.as_mut_ptr() as *mut v128, v) }
    }

    #[inline(always)]
    fn store8(v: v128, out: &mut [i16]) {
        let out = &mut out[..8];
        // SAFETY: 위에서 자른 i16 여덟 칸에 쓴다
        unsafe { v128_store(out.as_mut_ptr() as *mut v128, v) }
    }

    /// `rgb_row_to_ycbcr_body` 의 4화소 → (밝기, Cb, Cr) i32 넷씩. 어느 RGB 에서도 식이 i32 를 넘치지 않는다.
    #[inline(always)]
    fn from_rgb4(rgb: &[u32]) -> [v128; 3] {
        let rgb = &rgb[..4];
        // SAFETY: 위에서 자른 u32 네 칸(16바이트)을 읽는다
        let v = unsafe { v128_load(rgb.as_ptr() as *const v128) };
        let byte = i32x4_splat(255);
        let (r, g, b) = (v128_and(u32x4_shr(v, 16), byte), v128_and(u32x4_shr(v, 8), byte), v128_and(v, byte));
        let y = i32x4_add(i32x4_add(i32x4_mul(r, i32x4_splat(3483)), i32x4_mul(g, i32x4_splat(11718))), i32x4_mul(b, i32x4_splat(1183)));
        let rounding = i32x4_splat(1 << 20);
        let colour = |c: v128, k: i32| i32x4_shr(i32x4_add(i32x4_mul(i32x4_shr(i32x4_sub(i32x4_shl(c, 14), y), 7), i32x4_splat(k)), rounding), 21);
        [i32x4_shr(i32x4_add(y, i32x4_splat(2048)), 12), colour(b, 35318), colour(r, 41615)]
    }

    /// 결과는 밝기 0..=1020 · 색 -512..=512 라 i16 로 묶을 때 포화가 일어나지 않는다.
    #[inline(always)]
    pub(super) fn row_from_rgb(rgb: &[u32; 16], mut out: [&mut [i16; 16]; 3]) {
        for x in [0, 8] {
            let (low, high) = (from_rgb4(&rgb[x..]), from_rgb4(&rgb[x + 4..]));
            for (plane, (low, high)) in out.iter_mut().zip(low.into_iter().zip(high)) {
                store8(i16x8_narrow_i32x4(low, high), &mut plane[x..]);
            }
        }
    }

    /// 한 채널 8칸(i32 넷 둘) → u8 여덟(앞 8바이트).
    #[inline(always)]
    fn saturate_to_u8(lo: v128, hi: v128) -> v128 {
        let words = i16x8_narrow_i32x4(i32x4_shr(lo, 14), i32x4_shr(hi, 14));
        u8x16_narrow_i16x8(words, words)
    }

    /// 앞에서부터 8의 배수만큼 바꾸고 그 수를 돌려준다(나머지는 본문이 한다).
    #[inline(always)]
    pub(super) fn row_to_rgb(luma: &[i16], cb: &[i16], cr: &[i16], out: &mut [u32]) -> usize {
        let n = out.len().min(luma.len()).min(cb.len()).min(cr.len()) / 8 * 8;
        let rounding = i32x4_splat(8192);
        // 이웃한 두 칸에 거는 곱수 (a, b): x · a + y · b 를 한 번에 센다
        let pair = |a: i16, b: i16| i16x8(a, b, a, b, a, b, a, b);
        let (k_red, k_green_cb, k_green_cr, k_blue) = (pair(4096, 6451), pair(4096, -767), pair(-1917, 8192), pair(4096, 7601));
        let ones = i16x8_splat(1);
        for x in (0..n).step_by(8) {
            let (y, b, r) = (load8(&luma[x..]), load8(&cb[x..]), load8(&cr[x..]));
            let channels = |yr: v128, yb: v128, r1: v128| {
                let red = i32x4_add(i32x4_dot_i16x8(yr, k_red), rounding);
                let green = i32x4_add(i32x4_dot_i16x8(yb, k_green_cb), i32x4_dot_i16x8(r1, k_green_cr));
                let blue = i32x4_add(i32x4_dot_i16x8(yb, k_blue), rounding);
                (red, green, blue)
            };
            let low = |a: v128, b: v128| i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(a, b);
            let high = |a: v128, b: v128| i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(a, b);
            let (red_lo, green_lo, blue_lo) = channels(low(y, r), low(y, b), low(r, ones));
            let (red_hi, green_hi, blue_hi) = channels(high(y, r), high(y, b), high(r, ones));
            let (red, green, blue) = (saturate_to_u8(red_lo, red_hi), saturate_to_u8(green_lo, green_hi), saturate_to_u8(blue_lo, blue_hi));
            // 16비트 칸마다 B | G << 8, 그 옆 칸에 R | 0 << 8 → 32비트 칸 = 0x00RRGGBB
            let blue_green = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(blue, green);
            let red = u16x8_extend_low_u8x16(red);
            store4(i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(blue_green, red), &mut out[x..]);
            store4(i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(blue_green, red), &mut out[x + 4..]);
        }
        n
    }
}

/// `stc_kernel_self_check`(wasm_abi)의 몫: 디코더가 부르는 커널(디스패치)을 스칼라 본문과 결정적 의사 난수 입력으로 견준다.
/// 0 = 모두 같다, 아니면 처음 어긋난 커널 번호 — 1 보간(1/4 화소), 2 YCbCr → RGB, 3 · 4 디블로킹(세로 · 가로 경계), 5 RGB → YCbCr.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) fn kernel_self_check() -> u32 {
    let mut seed = 0x2545_F491u32;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    // 평면 값: 범위 끝값을 자주 섞는다
    let sample = |r: u32, range: SampleRange| -> i16 {
        match r % 8 {
            0 => range.low as i16,
            1 => range.high as i16,
            _ => (range.low + (r >> 8) as i32 % (range.high - range.low + 1)) as i16,
        }
    };
    for range in [LUMA_RANGE, CHROMA_RANGE] {
        let mut p = Plane::new(64, 48).expect("small plane");
        for v in p.data.iter_mut() {
            *v = sample(next(), range);
        }
        for round in 0..24 {
            for phase in 0..16 {
                let r = next();
                // 정수 부분 -20..=20 은 8탭이 여백(40) 안을 읽는 범위다
                let whole = [(r % 41) as i32 - 20, ((r >> 8) % 41) as i32 - 20];
                let mv = [whole[0] * 4 + (phase & 3), whole[1] * 4 + (phase >> 2)];
                let (x0, y0) = ((round % 4) * 16, (round / 4 % 3) * 16);
                let (mut fast, mut body) = ([0i16; 256], [0i16; 256]);
                interpolate_quarter_pel(&p, x0, y0, mv, range, &mut fast);
                interpolate_quarter_pel_body(&p, x0, y0, mv, range, &mut body);
                if fast != body {
                    return 1;
                }
            }
        }
    }
    // YCbCr → RGB: 화면 범위(끝값 포함)와 i16 끝값, 8의 배수가 아닌 길이
    let any = |r: u32| -> i16 {
        match r % 4 {
            0 => i16::MIN,
            1 => i16::MAX,
            _ => (r >> 16) as i16,
        }
    };
    for round in 0..64u32 {
        let n = 1 + round as usize % 41;
        let mut row = |range: SampleRange| -> Vec<i16> { (0..n).map(|_| next()).map(|r| if round % 4 == 3 { any(r) } else { sample(r, range) }).collect() };
        let (luma, cb, cr) = (row(LUMA_RANGE), row(CHROMA_RANGE), row(CHROMA_RANGE));
        let (mut fast, mut body) = (vec![0u32; n], vec![0u32; n]);
        ycbcr_row_to_rgb(&luma, &cb, &cr, &mut fast);
        ycbcr_row_to_rgb_body(&luma, &cb, &cr, &mut body);
        if fast != body {
            return 2;
        }
    }
    // RGB → YCbCr: 검정 · 흰색 · 위 바이트에 쓰레기가 든 화소
    for round in 0..256u32 {
        let rgb: [u32; 16] = std::array::from_fn(|k| match (round + k as u32) % 5 {
            0 => 0,
            1 => 0x00FF_FFFF,
            2 => next() | 0xFF00_0000,
            _ => next() & 0x00FF_FFFF,
        });
        let (mut fast, mut body) = ([[0i16; 16]; 3], [[0i16; 16]; 3]);
        let [a, b, c] = &mut fast;
        rgb_row_to_ycbcr(&rgb, [a, b, c]);
        let [a, b, c] = &mut body;
        rgb_row_to_ycbcr_body(&rgb, [a, b, c]);
        if fast != body {
            return 5;
        }
    }
    // 디블로킹: 화면 범위(끝값 포함 — 음수 쪽은 색 평면), 강도 1 · 경계 근처 · 큰 값
    for round in 0..4096u32 {
        let range = if round % 2 == 0 { LUMA_RANGE } else { CHROMA_RANGE };
        let strength = match round / 2 % 4 {
            0 => 1,
            1 => 2 + (next() % 8) as i32,
            2 => 1 + (next() % 1024) as i32,
            _ => 1 + (next() % 200) as i32,
        };
        // 평면 조각(줄 간격 11): 세로 경계는 8줄의 첫 네 칸, 가로 경계는 첫 네 줄의 여덟 칸
        let stride = 11;
        let mut fast = [0i16; 8 * 11];
        fast.iter_mut().for_each(|v| *v = sample(next(), range));
        let mut body = fast;
        deblock_vertical_edge(&mut fast, stride, strength, range.low, range.high);
        deblock_vertical_edge_body(&mut body, stride, strength, range.low, range.high);
        if fast != body {
            return 3;
        }
        deblock_horizontal_edge(&mut fast, stride, strength, range.low, range.high);
        deblock_horizontal_edge_body(&mut body, stride, strength, range.low, range.high);
        if fast != body {
            return 4;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_margins_of_changed_macroblocks_equal_a_whole_plane_extension() {
        let (width, height) = (64, 48);
        let (mut partial, mut whole) = (Plane::new(width, height).unwrap(), Plane::new(width, height).unwrap());
        let mut seed = 0x2468_ACE1u32;
        for round in 0..200 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let (mbx, mby) = ((seed % 4) as i32, ((seed >> 8) % 3) as i32);
            for y in mby * 16..mby * 16 + 16 {
                for x in mbx * 16..mbx * 16 + 16 {
                    let value = ((seed >> 16) as i32 + x * 3 + y * 7 + round) as i16;
                    let i = partial.index(x, y);
                    partial.data[i] = value;
                    whole.data[i] = value;
                }
            }
            partial.extend_edges_of_macroblock(mbx, mby);
            whole.extend_edges();
            assert!(partial.data == whole.data, "round {round}: macroblock ({mbx},{mby})");
        }
    }

    /// 동영상 프로필의 색 잔차 커널(내리기 · 올려 더하기)을 식 그대로 센 값과 견준다 — 범위 끝(원본 · 예측 ±512, 잔차 ±65536 근처) ·
    /// 음수 반올림(산술 시프트 = 내림) · 자르기를 자주 섞는다.
    #[test]
    fn chroma_residual_kernels_match_their_formulas_at_the_range_ends() {
        let mut seed = 0x2468_ACE1u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let sample = |r: u32| -> i16 {
            match r % 6 {
                0 => -512,
                1 => 512,
                2 => -1,
                _ => ((r >> 8) % 1025) as i16 - 512,
            }
        };
        for _ in 0..2000 {
            let source: [i16; 256] = std::array::from_fn(|_| sample(next()));
            let prediction: [i16; 256] = std::array::from_fn(|_| sample(next()));
            let mut half = [0i16; 256];
            downsample_chroma_residual(&source, &prediction, &mut half);
            for y in 0..8 {
                for x in 0..8 {
                    let sum: i32 = [(0, 0), (0, 1), (1, 0), (1, 1)].iter().map(|&(dy, dx)| source[(2 * y + dy) * 16 + 2 * x + dx] as i32 - prediction[(2 * y + dy) * 16 + 2 * x + dx] as i32).sum();
                    assert_eq!(half[y * 16 + x] as i32, (sum + 2).div_euclid(4), "downsample ({x},{y})");
                }
            }
            let residual: [i32; 256] = std::array::from_fn(|i| match next() % 5 {
                _ if i >= 64 => 0,
                0 => -65536,
                1 => 65535,
                2 => -1,
                _ => (next() % 2049) as i32 - 1024,
            });
            let mut out = [0i16; 256];
            add_upsampled_chroma_residual(&prediction, &residual, &mut out);
            for (i, &v) in out.iter().enumerate() {
                let d = residual[((i / 16) >> 1) * 8 + ((i % 16) >> 1)];
                assert_eq!(v as i32, (prediction[i] as i32 + d).clamp(-512, 512), "add upsampled at ({},{})", i % 16, i / 16);
            }
        }
        // 잔차 0 이면 예측 그대로
        let prediction: [i16; 256] = std::array::from_fn(|i| (i as i16 * 7) % 1025 - 512);
        let mut out = [0i16; 256];
        add_upsampled_chroma_residual(&prediction, &[0; 256], &mut out);
        assert_eq!(out, prediction);
    }

    /// 부호기 색 시험의 합친 길(x86_64 AVX2 — 이 기계에 있으면)이 따로 부른 길(내리기 → 정변환, 복호기처럼 역양자화 → 역변환 → 올려 더하기 → SSD)과
    /// 같은 값을 낸다. 내리기 입력은 i16 전 범위, 복원 쪽 예측 · 원본은 색 범위다(AVX2 올려 더하기의 전제 — `reconstruct_half_resolution_chroma_of_levels`).
    #[test]
    fn half_resolution_chroma_merged_paths_match_the_separate_calls() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let any = |r: u32| -> i16 {
            match r % 9 {
                0 => i16::MIN,
                1 => i16::MAX,
                2 => -512,
                3 => 512,
                4 => -1,
                5 => (r >> 16) as i16,
                _ => ((r >> 8) % 1025) as i16 - 512,
            }
        };
        let chroma = |r: u32| -> i16 {
            match r % 5 {
                0 => -512,
                1 => 512,
                _ => ((r >> 8) % 1025) as i16 - 512,
            }
        };
        for round in 0..4000 {
            let source: [i16; 256] = std::array::from_fn(|_| any(next()));
            let prediction: [i16; 256] = std::array::from_fn(|_| any(next()));
            let mut half = [0i16; 256];
            downsample_chroma_residual(&source, &prediction, &mut half);
            assert_eq!(forward_dct8_of_downsampled_chroma_residual(&source, &prediction), forward_dct8_of_residual(&half, None, 0, 0), "downsample + forward DCT 8x8, round {round}");

            // 수준값(행 우선): 모두 0 · DC 하나 · 왼쪽 위 작은 모서리(1 ~ 3줄 · 열 — DC 하나 길의 경계) · 아무 데나 · 끝값(±LEVEL_MAX), 간격은
            // 변환층 간격 표의 범위(32 ..= 7680)와 그 끝
            let (shape, rows, columns) = (next() % 4, 1 + next() as usize % 3, 1 + next() as usize % 3);
            let levels: [i32; 64] = std::array::from_fn(|i| {
                let r = next();
                let inside = match shape {
                    0 => false,
                    1 => i == 0,
                    2 => i / 8 < rows && i % 8 < columns,
                    _ => r % 3 == 0,
                };
                match (inside, r % 7) {
                    (false, _) => 0,
                    (true, 0) => LEVEL_MAX as i32,
                    (true, 1) => -(LEVEL_MAX as i32),
                    _ => (r >> 12) as i32 % 61 - 30,
                }
            });
            let step = match next() % 4 {
                0 => 32,
                1 => 7680,
                _ => 32 + (next() % 7649) as i32,
            };
            let prediction: [i16; 256] = std::array::from_fn(|_| chroma(next()));
            let source: [i16; 256] = std::array::from_fn(|_| chroma(next()));
            // 복호기처럼 지그재그 순으로 끝까지 역양자화한 계수
            let zigzag = &crate::transform_coefficients::ZIGZAG8;
            let end = (0..64).rev().find(|&k| levels[zigzag[k]] != 0).map_or(0, |k| k + 1);
            let mut coefficients = [0i32; 256];
            for &at in &zigzag[..end] {
                coefficients[at] = dequantize_level(levels[at], step);
            }
            let mut restored = [0i16; 256];
            add_upsampled_chroma_residual(&prediction, &inverse_dct(&coefficients, 8), &mut restored);
            assert_eq!(half_resolution_chroma_distortion(&levels, step, &prediction, &source), sum_of_squared_differences_body(&source, &restored), "dequantize + inverse DCT 8x8 + add upsampled + SSD, round {round}");
            let mut merged = [0i16; 256];
            reconstruct_half_resolution_chroma_of_levels(&levels, step, &prediction, &mut merged);
            assert_eq!(merged, restored, "reconstruction of levels, round {round}");
        }
    }

    fn matrix_forward<const N: usize>(x: &[i32], c: &Square<N>) -> [i32; 256] {
        let (mut t, mut y) = ([0i32; 256], [0i32; 256]);
        for i in 0..N {
            for col in 0..N {
                let s: i32 = (0..N).map(|k| c[i][k] * x[k * N + col]).sum();
                t[i * N + col] = (s + 256) >> 9;
            }
        }
        for r in 0..N {
            for k in 0..N {
                let s: i64 = (0..N).map(|j| c[k][j] as i64 * t[r * N + j] as i64).sum();
                y[r * N + k] = ((s + (1 << 14)) >> 15) as i32;
            }
        }
        y
    }

    /// 16x16 순방향의 좁은 갈래(i16 + pmaddwd)는 낼 때 스칼라 나비와 같은 값이고, 범위 밖이면 물러나 i32 갈래가 같은 값을 낸다.
    /// 잔차를 (치우침 + 잡음)으로 만들어 첫 패스 결과가 경계 4095 를 오가게 하고, i16 끝값 · 넘치는 뺄셈도 섞는다.
    #[test]
    fn transform_kernels_forward_dct16_narrow_path_matches_scalar() {
        let mut seed = 11u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        #[cfg(target_arch = "x86_64")]
        let (mut narrow, mut fallback) = (0, 0);
        let rounds = if cfg!(debug_assertions) { 3_000 } else { 30_000 };
        for round in 0..rounds {
            let (offset, noise) = match round % 6 {
                0 => (0, 8),
                1 => (next() as i32 % 160, 40),
                2 => (next() as i32 % 300, 6),
                3 => (next() as i32 % 1100, 1100),
                4 => (next() as i32 % 4200, 300),
                _ => (0, 0),
            };
            let (mut source, mut prediction) = ([0i16; 256], [0i16; 256]);
            for k in 0..256 {
                let r = next();
                if round % 6 == 5 {
                    // i16 끝값 · 아무 값: 뺄셈이 넘치는 블록
                    let any = |r: u32| [i16::MIN, i16::MAX, 0, -1, (r >> 3) as i16][(r >> 29) as usize % 5];
                    (source[k], prediction[k]) = (any(r), any(r.rotate_left(13)));
                } else {
                    let p = (r >> 4) as i32 % 2041 - 1020;
                    let d = offset + ((r >> 16) as i32 % (2 * noise + 1)) - noise;
                    (source[k], prediction[k]) = ((p + d).clamp(-32768, 32767) as i16, p as i16);
                }
            }
            let wanted = forward_dct_square(&residual_square::<16>(&source, Some(&prediction), 0, 0), &DCT16).concat();
            assert_eq!(&forward_dct16_of_residual(&source, Some(&prediction))[..], &wanted[..], "round {round}");
            #[cfg(target_arch = "x86_64")]
            if avx2_available() {
                let small = source.iter().zip(&prediction).all(|(&s, &p)| (s as i32 - p as i32).abs() <= 127);
                match unsafe { dct_avx2::forward16_of_residual_narrow(&source, &prediction) } {
                    Some(y) => {
                        assert_eq!(&y[..], &wanted[..], "narrow round {round}");
                        narrow += 1;
                    }
                    // |잔차| ≤ 127 이면 첫 패스 결과가 ≤ 32·127 이라 물러날 까닭이 없다
                    None => {
                        assert!(!small, "narrow path refused a small residual, round {round}");
                        fallback += 1;
                    }
                }
            }
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_available() {
            assert!(narrow > rounds / 4 && fallback > rounds / 4, "narrow {narrow} fallback {fallback}");
        }
    }

    /// 4x4 넷을 한 번에 하는 것(x86_64 는 AVX2 손 커널)이 블록마다의 스칼라 나비와 같다 — 8x8 자리 넷 모두, i16 끝값까지.
    #[test]
    fn transform_kernels_forward_dct4_quad_matches_single_blocks() {
        let mut seed = 5u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        for round in 0..if cfg!(debug_assertions) { 2_000 } else { 20_000 } {
            let sample = |r: u32| match round % 3 {
                0 => (r >> 8) as i16 % 1021,
                1 => (r >> 8) as i16 % 513,
                _ => [i16::MIN, i16::MAX, 0, -1, (r >> 3) as i16][(r >> 29) as usize % 5],
            };
            let source: [i16; 256] = std::array::from_fn(|_| sample(next()));
            let prediction: [i16; 256] = std::array::from_fn(|_| sample(next()));
            for (ox, oy) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                for p in [None, Some(&prediction)] {
                    let quad = forward_dct4_quad_of_residual(&source, p, ox, oy);
                    for (s, got) in quad.iter().enumerate() {
                        let (bx, by) = (ox + (s & 1) * 4, oy + (s >> 1) * 4);
                        let wanted: [i32; 16] = forward_dct_square(&residual_square::<4>(&source, p, bx, by), &DCT4).concat().try_into().expect("16");
                        assert_eq!(got, &wanted, "round {round} block {s} at {ox},{oy}");
                    }
                }
            }
        }
    }

    fn matrix_inverse<const N: usize>(y: &[i32], c: &Square<N>) -> [i32; 256] {
        let (mut t, mut x) = ([0i32; 256], [0i32; 256]);
        for i in 0..N {
            for col in 0..N {
                let s: i32 = (0..N).map(|k| c[k][i] * y[k * N + col]).sum();
                t[i * N + col] = (s + 256) >> 9;
            }
        }
        for r in 0..N {
            for i in 0..N {
                let s: i64 = (0..N).map(|k| c[k][i] as i64 * t[r * N + k] as i64).sum();
                x[r * N + i] = ((s + (1 << 14)) >> 15) as i32;
            }
        }
        x
    }

    #[test]
    fn butterfly_dct_equals_the_matrix_and_simd_equals_scalar() {
        let mut seed = 7u32;
        for it in 0..2000 {
            for n in [4usize, 8, 16] {
                let (mut x, mut y) = ([0i32; 256], [0i32; 256]);
                for i in 0..n * n {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    x[i] = (seed >> 16) as i32 % 2041 - 1020;
                    y[i] = if (seed >> 8) % 4 == 0 || i == 0 { (seed >> 3) as i32 % 4001 - 2000 } else { 0 };
                }
                let (f, i) = (forward_dct(&x, n), inverse_dct(&y, n));
                assert_eq!(f, forward_dct_scalar(&x, n));
                assert_eq!(i, inverse_dct_scalar(&y, n));
                let (mf, mi) = match n {
                    4 => (matrix_forward(&x, &DCT4), matrix_inverse(&y, &DCT4)),
                    8 => (matrix_forward(&x, &DCT8), matrix_inverse(&y, &DCT8)),
                    _ => (matrix_forward(&x, &DCT16), matrix_inverse(&y, &DCT16)),
                };
                assert_eq!(&f[..n * n], &mf[..n * n], "forward {n} it {it}");
                assert_eq!(&i[..n * n], &mi[..n * n], "inverse {n} it {it}");
                // 잔차에서 바로 하는 DCT 는 잔차를 배열에 쓴 뒤의 DCT 와 같다
                let source: [i16; 256] = std::array::from_fn(|k| (x[k] + 1020) as i16);
                let prediction: [i16; 256] = std::array::from_fn(|k| ((k * 37 + it) % 1021) as i16);
                for (ox, oy) in [(0, 0), (8 - n.min(8), 8 - n.min(8)), (4 * (n == 4) as usize, 0)] {
                    if ox + n > 16 || oy + n > 16 {
                        continue;
                    }
                    for p in [None, Some(&prediction)] {
                        let mut residual = [0i32; 256];
                        for yy in 0..n {
                            for xx in 0..n {
                                let i = (oy + yy) * 16 + ox + xx;
                                residual[yy * n + xx] = source[i] as i32 - p.map_or(0, |p| p[i] as i32);
                            }
                        }
                        let wanted = forward_dct_scalar(&residual, n);
                        let got: Vec<i32> = match n {
                            4 => forward_dct4_of_residual(&source, p, ox, oy).to_vec(),
                            8 => forward_dct8_of_residual(&source, p, ox, oy).to_vec(),
                            _ => forward_dct16_of_residual(&source, p).to_vec(),
                        };
                        assert_eq!(&wanted[..n * n], &got[..], "residual dct {n} at {ox},{oy}");
                        let scalar: Vec<i32> = match n {
                            4 => forward_dct_square(&residual_square::<4>(&source, p, ox, oy), &DCT4).concat(),
                            8 => forward_dct_square(&residual_square::<8>(&source, p, ox, oy), &DCT8).concat(),
                            _ => forward_dct_square(&residual_square::<16>(&source, p, 0, 0), &DCT16).concat(),
                        };
                        assert_eq!(&wanted[..n * n], &scalar[..], "scalar residual dct {n}");
                    }
                }
                let r = inverse_dct(&f, n);
                for k in 0..n * n {
                    assert!((r[k] - x[k]).abs() <= 2, "round trip {n} {} {}", r[k], x[k]);
                }
            }
        }
        // 왼위 r x c 칸에만 계수가 있는 블록: 0 인 줄 · 열을 건너뛰는 역DCT(SIMD · 스칼라)가 전부 계산한 것과 같다
        for _ in 0..4000 {
            for n in [4usize, 8, 16] {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let (rows, columns) = (1 + (seed >> 8) as usize % n, 1 + (seed >> 16) as usize % n);
                let mut y = [0i32; 256];
                for r in 0..rows {
                    for c in 0..columns {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        y[r * n + c] = if (seed >> 8) % 3 == 0 { (seed >> 3) as i32 % 4001 - 2000 } else { 0 };
                    }
                }
                let full = inverse_dct_scalar(&y, n);
                let used = used_rows_and_columns(&y, n);
                let skipping = match n {
                    4 => inverse_dct_n(&y, &DCT4, used),
                    8 => inverse_dct_n(&y, &DCT8, used),
                    _ => inverse_dct_n(&y, &DCT16, used),
                };
                assert_eq!(inverse_dct(&y, n), full);
                assert_eq!(skipping, full);
            }
        }
        // 손상된 입력은 32비트를 넘친다: 넘친 값까지 SIMD 와 스칼라가 같아야 플랫폼마다 화소가 같다
        for _ in 0..2000 {
            for n in [4usize, 8, 16] {
                let mut y = [0i32; 256];
                for v in y[..n * n].iter_mut() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *v = seed as i32;
                }
                assert_eq!(inverse_dct(&y, n), inverse_dct_scalar(&y, n));
                assert_eq!(forward_dct(&y, n), forward_dct_scalar(&y, n));
            }
        }
    }

    // 앞 판(시제품)의 일반 크기 보간 — 새 16x16 전용 커널이 화소까지 같은지 본다
    /// 1/4 화소 예측(MPEG-4 Visual 식): 반화소는 8탭, 1/4 화소는 가까운 두(또는 네) 반화소 격자값의 평균.
    /// 이 블록의 위상에 필요한 격자(정수 · 가로 반 · 세로 반 · 대각 반)만 계산한다. 호출자가 벡터를 여백 안으로 묶었다.
    #[allow(clippy::too_many_arguments)]
    fn reference_quarter_pel(p: &Plane, x0: i32, y0: i32, size: i32, mv: [i32; 2], range: SampleRange, out: &mut [i16], out_stride: usize, ox: i32, oy: i32) {
        let (fx, fy) = (mv[0] & 3, mv[1] & 3);
        let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
        if fx == 0 && fy == 0 {
            return reference_bilinear(p, x0, y0, size, mv, 2, out, out_stride, ox, oy);
        }
        let n = size as usize + 1;
        let need_even_columns = fx != 2;
        let need_odd_columns = fx != 0;
        let need_odd_rows = fy != 0;
        // horizontal: 행 -3..n+4 의 가로 반화소(대각이 필요할 때만 전부, 아니면 0..n)
        let mut horizontal = [[0i32; 17]; 24];
        let mut vertical = [[0i32; 17]; 17];
        let mut diagonal = [[0i32; 17]; 17];
        if need_odd_columns {
            let (r0, r1) = if need_odd_rows { (0, n + 7) } else { (3, n + 3) };
            for r in r0..r1 {
                let a = p.index(ix, iy + r as i32 - 3);
                for c in 0..n {
                    let mut v = 16;
                    for t in 0..8 {
                        v += HALF_PEL_TAPS[t] * p.data[a + c + t - 3] as i32;
                    }
                    horizontal[r][c] = (v >> 5).clamp(range.low, range.high);
                }
            }
            if need_odd_rows {
                for y in 0..n {
                    for c in 0..n {
                        let mut v = 16;
                        for t in 0..8 {
                            v += HALF_PEL_TAPS[t] * horizontal[y + t][c];
                        }
                        diagonal[y][c] = (v >> 5).clamp(range.low, range.high);
                    }
                }
            }
        }
        if need_even_columns && need_odd_rows {
            for y in 0..n {
                for c in 0..n {
                    let mut v = 16;
                    for t in 0..8 {
                        v += HALF_PEL_TAPS[t] * p.data[p.index(ix + c as i32, iy + y as i32 + t as i32 - 3)] as i32;
                    }
                    vertical[y][c] = (v >> 5).clamp(range.low, range.high);
                }
            }
        }
        let grid = |gy: usize, gx: usize| -> i32 {
            let (y, x) = (gy >> 1, gx >> 1);
            match (gy & 1, gx & 1) {
                (0, 0) => p.data[p.index(ix + x as i32, iy + y as i32)] as i32,
                (0, _) => horizontal[y + 3][x],
                (_, 0) => vertical[y][x],
                _ => diagonal[y][x],
            }
        };
        for y in 0..size as usize {
            for x in 0..size as usize {
                let (qx, qy) = (4 * x + fx as usize, 4 * y + fy as usize);
                let (x0, y0) = (qx >> 1, qy >> 1);
                let (x1, y1) = (x0 + (qx & 1), y0 + (qy & 1));
                let v = (grid(y0, x0) + grid(y0, x1) + grid(y1, x0) + grid(y1, x1) + 2) >> 2;
                out[(oy as usize + y) * out_stride + ox as usize + x] = v as i16;
            }
        }
    }

    /// 쌍선형 부화소(`fraction_bits` = 2 면 1/4 화소). 색의 부드러운 예측과 인코더의 빠른 탐색이 쓴다.
    #[allow(clippy::too_many_arguments)]
    fn reference_bilinear(p: &Plane, x0: i32, y0: i32, size: i32, mv: [i32; 2], fraction_bits: i32, out: &mut [i16], out_stride: usize, ox: i32, oy: i32) {
        let s = 1 << fraction_bits;
        let (fx, fy) = (mv[0] & (s - 1), mv[1] & (s - 1));
        let (ix, iy) = (x0 + (mv[0] >> fraction_bits), y0 + (mv[1] >> fraction_bits));
        let (w00, w01, w10, w11) = ((s - fx) * (s - fy), fx * (s - fy), (s - fx) * fy, fx * fy);
        let shift = 2 * fraction_bits;
        let rounding = 1 << (shift - 1);
        for y in 0..size {
            let a = p.index(ix, iy + y);
            let b = a + p.stride;
            let o = (oy + y) as usize * out_stride + ox as usize;
            if fx == 0 && fy == 0 {
                out[o..o + size as usize].copy_from_slice(&p.data[a..a + size as usize]);
                continue;
            }
            for x in 0..size as usize {
                let v = w00 * p.data[a + x] as i32 + w01 * p.data[a + x + 1] as i32 + w10 * p.data[b + x] as i32 + w11 * p.data[b + x + 1] as i32;
                out[o + x] = ((v + rounding) >> shift) as i16;
            }
        }
    }


    fn noise_plane(seed: &mut u32, width: i32, height: i32, chroma: bool) -> Plane {
        let mut p = Plane::new(width, height).unwrap();
        for v in p.data.iter_mut() {
            *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = if chroma { ((*seed >> 16) % 1025) as i16 - 512 } else { ((*seed >> 16) % 1021) as i16 };
        }
        p
    }

    #[test]
    fn transform_kernels_interpolation_matches_the_general_reference_and_simd_matches_scalar() {
        let mut seed = 11u32;
        for round in 0..400 {
            let chroma = round % 3 == 0;
            let p = noise_plane(&mut seed, 64, 48, chroma);
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let mv = [(seed >> 8) as i32 % 97 - 48, (seed >> 20) as i32 % 97 - 48];
            let (x0, y0) = (16 + (round % 3) * 8, 16);
            let mut reference = [0i16; 256];
            let (mut fast, mut simd) = ([0i16; 256], [0i16; 256]);
            let range = if chroma { CHROMA_RANGE } else { LUMA_RANGE };
            reference_quarter_pel(&p, x0, y0, 16, mv, range, &mut reference, 16, 0, 0);
            interpolate_quarter_pel_body(&p, x0, y0, mv, range, &mut fast);
            interpolate_quarter_pel(&p, x0, y0, mv, range, &mut simd);
            assert_eq!(reference, fast, "chroma {chroma} {mv:?}");
            assert_eq!(fast, simd, "simd chroma {chroma} {mv:?}");
            reference_bilinear(&p, x0, y0, 16, mv, 2, &mut reference, 16, 0, 0);
            interpolate_bilinear_body(&p, x0, y0, mv, &mut fast);
            interpolate_bilinear(&p, x0, y0, mv, &mut simd);
            assert_eq!(reference, fast, "bilinear {mv:?}");
            assert_eq!(fast, simd, "bilinear simd {mv:?}");
            let source: [i16; 256] = std::array::from_fn(|i| p.data[i * 7 % p.data.len()]);
            let sad: u32 = reference.iter().zip(&source).map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs()).sum();
            assert_eq!(sad, bilinear_sum_of_absolute_differences_body(&p, x0, y0, mv, &source));
            assert_eq!(sad, bilinear_sum_of_absolute_differences(&p, x0, y0, mv, &source));
            assert_eq!(sum_of_absolute_differences_body(&reference, &source), sum_of_absolute_differences(&reference, &source));
            let sse: i64 = reference.iter().zip(&source).map(|(a, b)| (*a as i64 - *b as i64).pow(2)).sum();
            assert_eq!(sse, sum_of_squared_differences_body(&reference, &source));
            assert_eq!(sse, sum_of_squared_differences(&reference, &source));
            // 손으로 옮긴 SIMD 는 범위 밖 i16(평면에 실제로는 없는 값)에서도 본문과 같다 — 넘침을 검사하는 빌드에서는 본문이 그 값에서 멈추므로
            // (평면 값은 -512..=1020 이라 제품에서는 넘치지 않는다) 넘침이 말리는 빌드에서만 본다
            if cfg!(debug_assertions) {
                continue;
            }
            let mut wild = p.clone();
            for v in wild.data.iter_mut() {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *v = (seed >> 16) as i16;
            }
            let wild_source: [i16; 256] = std::array::from_fn(|i| wild.data[i * 13 % wild.data.len()]);
            interpolate_quarter_pel_body(&wild, x0, y0, mv, range, &mut fast);
            interpolate_quarter_pel(&wild, x0, y0, mv, range, &mut simd);
            assert_eq!(fast, simd, "wild simd {mv:?}");
            interpolate_bilinear_body(&wild, x0, y0, mv, &mut fast);
            interpolate_bilinear(&wild, x0, y0, mv, &mut simd);
            assert_eq!(fast, simd, "wild bilinear {mv:?}");
            assert_eq!(bilinear_sum_of_absolute_differences_body(&wild, x0, y0, mv, &wild_source), bilinear_sum_of_absolute_differences(&wild, x0, y0, mv, &wild_source));
            assert_eq!(sum_of_absolute_differences_body(&fast, &wild_source), sum_of_absolute_differences(&fast, &wild_source));
        }
    }

    #[test]
    fn transform_kernels_satd_equals_the_hadamard_matrix_definition() {
        let h = [[1, 1, 1, 1], [1, 1, -1, -1], [1, -1, -1, 1], [1, -1, 1, -1]];
        let mut seed = 9u32;
        #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
        let (mut narrow, mut wide) = (0, 0);
        for round in 0..if cfg!(debug_assertions) { 600 } else { 6_000 } {
            // 화소 범위 · 좁은 갈래의 경계(|차이| 2047 · 2048) · i16 끝값
            let mut next = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                match round % 4 {
                    0 | 1 => ((seed >> 12) % 1021) as i16,
                    2 => ((seed >> 12) % 2049) as i16 - 1024 + (seed & 1) as i16,
                    _ => [i16::MIN, i16::MAX, 0, -1, (seed >> 3) as i16][(seed >> 29) as usize % 5],
                }
            };
            let (mut a, b): (MacroblockPlane, MacroblockPlane) = (std::array::from_fn(|_| next()), std::array::from_fn(|_| next()));
            // 문턱 바로 안 · 밖(차 ±2047 은 좁은 갈래, ±2048 은 물러남)은 무작위로는 거의 안 나와서 칸 하나를 맞춘다 — 문턱을 2048 로 옮겨도
            // 합은 같게 나와(±32768 이 u16 로 맞게 읽힌다) 이 칸이 없으면 아래 `within` 단언이 문턱을 보지 못했다
            if round % 8 == 6 {
                let at = round / 8 % 256;
                a[at] = (b[at] as i32 + [2047, -2047, 2048, -2048][round / 8 % 4]) as i16;
            }
            let mut wanted = 0u32;
            for block in 0..16 {
                let (bx, by) = (block % 4 * 4, block / 4 * 4);
                let d = |y: usize, x: usize| a[(by + y) * 16 + bx + x] as i32 - b[(by + y) * 16 + bx + x] as i32;
                for u in 0..4 {
                    for v in 0..4 {
                        let t: i32 = (0..4).flat_map(|y| (0..4).map(move |x| (y, x))).map(|(y, x)| h[u][y] * h[v][x] * d(y, x)).sum();
                        wanted += t.unsigned_abs();
                    }
                }
            }
            assert_eq!(sum_of_absolute_transformed_differences(&a, &b), wanted);
            assert_eq!(sum_of_absolute_transformed_differences_body(&a, &b), wanted);
            #[cfg(target_arch = "x86_64")]
            if avx2_available() {
                let within = a.iter().zip(&b).all(|(&x, &y)| (x as i32 - y as i32).abs() <= 2047);
                match unsafe { interpolation_avx2::satd_narrow(&a, &b) } {
                    Some(sum) => {
                        assert!(within);
                        assert_eq!(sum, wanted);
                        narrow += 1;
                    }
                    None => {
                        assert!(!within);
                        wide += 1;
                    }
                }
            }
            #[cfg(target_arch = "aarch64")]
            {
                let within = a.iter().zip(&b).all(|(&x, &y)| (x as i32 - y as i32).abs() <= 2047);
                match unsafe { neon::satd_narrow(&a, &b) } {
                    Some(sum) => {
                        assert!(within);
                        assert_eq!(sum, wanted);
                        narrow += 1;
                    }
                    None => {
                        assert!(!within);
                        wide += 1;
                    }
                }
            }
        }
        #[cfg(target_arch = "x86_64")]
        if avx2_available() {
            assert!(narrow > 0 && wide > 0, "narrow {narrow} wide {wide}");
        }
        #[cfg(target_arch = "aarch64")]
        assert!(narrow > 0 && wide > 0, "narrow {narrow} wide {wide}");
    }

    #[test]
    fn transform_kernels_deadzone_quantizer_equals_division() {
        for step in [3, 7, 31].into_iter().chain(crate::transform_layer::TRANSFORM_STEP) {
            for intra in [false, true] {
                let q = DeadzoneQuantizer::new(step, intra);
                let deadzone = if intra { step / 3 } else { step / 6 } as u64;
                for magnitude in (0..1u32 << 15).step_by(if cfg!(debug_assertions) { 13 } else { 1 }) {
                    let wanted = ((magnitude as u64 * 16 + deadzone) / step as u64).min(LEVEL_MAX as u64) as u32;
                    assert_eq!(q.level(magnitude), wanted, "step {step} magnitude {magnitude}");
                }
            }
        }
    }

    #[test]
    fn transform_kernels_quantize_block_simd_matches_scalar() {
        let position = crate::transform_coefficients::ZIGZAG_POSITION16;
        let mut seed = 5u32;
        for round in 0..300 {
            let c: [i32; 256] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if (seed >> 9) % 3 == 0 { (seed >> 12) as i32 % 6001 - 3000 } else { 0 }
            });
            let mut c = c;
            // 손으로 옮긴 AVX2 가 넘침 · 부호 끝값에서도 본문과 같은지
            if round % 5 == 0 {
                c[(round * 7) % 256] = i32::MIN;
                c[(round * 11 + 1) % 256] = i32::MAX;
                c[(round * 13 + 2) % 256] = -(1 << 20);
            }
            let q = DeadzoneQuantizer::new(crate::transform_layer::TRANSFORM_STEP[round % 64], round % 2 == 0);
            // 수준값이 0 인 끝 둘레: 셋에 하나는 전부 끝 안(AVX2 의 0 블록 갈래), 하나는 끝 + 1 이 섞인다
            if round % 3 != 0 {
                let edge = q.zero_magnitude_max as i32 + (round % 3 == 2) as i32;
                for (k, v) in c.iter_mut().enumerate() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *v = if k == round % 256 { edge } else { (seed >> 8) as i32 % (edge + 1) } * if seed & 1 == 0 { -1 } else { 1 };
                }
            }
            assert!(q.level(q.zero_magnitude_max) == 0 && (q.zero_magnitude_max == 4095 || q.level(q.zero_magnitude_max + 1) > 0));
            let (mut a, mut b) = ([0i32; 256], [0i32; 256]);
            let x = quantize_block_body(&c, &mut a, &position, &q);
            let y = quantize_block(&c, &mut b, &position, &q);
            assert_eq!(a, b);
            assert_eq!((x.distortion, x.nonzero, x.length_sum, x.end), (y.distortion, y.nonzero, y.length_sum, y.end));
            assert_nonzero_mask_matches(&c, &position, &q);
            let c8: [i32; 64] = c[..64].try_into().unwrap();
            let (mut a8, mut b8) = ([0i32; 64], [0i32; 64]);
            let x = quantize_block_body(&c8, &mut a8, &crate::transform_coefficients::ZIGZAG_POSITION8, &q);
            let y = quantize_block(&c8, &mut b8, &crate::transform_coefficients::ZIGZAG_POSITION8, &q);
            assert_eq!((a8, x.distortion, x.nonzero, x.length_sum, x.end), (b8, y.distortion, y.nonzero, y.length_sum, y.end));
            assert_nonzero_mask_matches(&c8, &crate::transform_coefficients::ZIGZAG_POSITION8, &q);
            let c4: [i32; 16] = c[..16].try_into().unwrap();
            let (mut a4, mut b4) = ([0i32; 16], [0i32; 16]);
            let x = quantize_block_body(&c4, &mut a4, &crate::transform_coefficients::ZIGZAG_POSITION4, &q);
            let y = quantize_block(&c4, &mut b4, &crate::transform_coefficients::ZIGZAG_POSITION4, &q);
            assert_eq!((a4, x.distortion, x.nonzero, x.length_sum, x.end), (b4, y.distortion, y.nonzero, y.length_sum, y.end));
            assert_nonzero_mask_matches(&c4, &crate::transform_coefficients::ZIGZAG_POSITION4, &q);
        }
    }

    /// 덤으로 낸 0 아닌 자리 비트가 수준값과 맞고(낸 길에서), 수준값 · 재료는 본문과 같다.
    fn assert_nonzero_mask_matches<const N: usize>(c: &[i32; N], position: &[u8; N], q: &DeadzoneQuantizer) {
        let (mut a, mut b) = ([0i32; N], [0i32; N]);
        let x = quantize_block_body(c, &mut a, position, q);
        let mut mask = [u64::MAX; 4];
        let (y, masked) = quantize_block_with_nonzero_mask(c, &mut b, position, q, &mut mask);
        assert_eq!((a, x.distortion, x.nonzero, x.length_sum, x.end), (b, y.distortion, y.nonzero, y.length_sum, y.end));
        #[cfg(target_arch = "x86_64")]
        assert_eq!(masked, avx2_available());
        #[cfg(target_arch = "aarch64")]
        assert!(masked);
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        assert!(!masked);
        if masked {
            let wanted: NonzeroMask = std::array::from_fn(|w| (0..64).filter(|&j| a.get(w * 64 + j).is_some_and(|&v| v != 0)).fold(0, |m, j| m | 1 << j));
            assert_eq!(mask, wanted);
        }
    }

    #[test]
    fn transform_kernels_deblocking_and_colour_rows_simd_match_the_per_pixel_formulas() {
        let mut seed = 77u32;
        let mut next = move |range: i32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as i32 % range
        };
        for round in 0..20_000 {
            let (lo, hi) = if round % 2 == 0 { (0, 1020) } else { (-512, 512) };
            let strength = 1 + next(120);
            let lanes: [[i16; 8]; 4] = std::array::from_fn(|_| std::array::from_fn(|_| (lo + next(hi - lo + 1)) as i16));
            let (mut simd, mut scalar) = (lanes, lanes);
            deblock_eight(&mut simd, strength, lo, hi);
            deblock_eight_body(&mut scalar, strength, lo, hi);
            assert_eq!(simd, scalar);
            for k in 0..8 {
                let (a, b, c, d) = (lanes[0][k] as i32, lanes[1][k] as i32, lanes[2][k] as i32, lanes[3][k] as i32);
                let delta = (a - 4 * b + 4 * c - d) / 8;
                let d1m = (delta.abs() - 2 * (delta.abs() - strength).max(0)).max(0);
                let d1 = delta.signum() * d1m;
                let d2 = ((a - d) / 4).clamp(-(d1m / 2), d1m / 2);
                let wanted = [a - d2, b + d1, c - d1, d + d2].map(|v| v.clamp(lo, hi) as i16);
                assert_eq!([scalar[0][k], scalar[1][k], scalar[2][k], scalar[3][k]], wanted);
            }
        }
        for _ in 0..200 {
            let n = 1 + next(40) as usize;
            let luma: Vec<i16> = (0..n).map(|_| next(1021) as i16).collect();
            let cb: Vec<i16> = (0..n).map(|_| (next(1025) - 512) as i16).collect();
            let cr: Vec<i16> = (0..n).map(|_| (next(1025) - 512) as i16).collect();
            let (mut simd, mut scalar) = (vec![0u32; n], vec![0u32; n]);
            ycbcr_row_to_rgb(&luma, &cb, &cr, &mut simd);
            ycbcr_row_to_rgb_body(&luma, &cb, &cr, &mut scalar);
            assert_eq!(simd, scalar);
        }
        for round in 0..2000 {
            let rgb: [u32; 16] = std::array::from_fn(|k| match (round, k) {
                (0, _) => 0,
                (1, _) => 0xFF_FFFF,
                _ => next(1 << 24) as u32,
            });
            let (mut simd, mut scalar) = ([[0i16; 16]; 3], [[0i16; 16]; 3]);
            let [a, b, c] = &mut simd;
            rgb_row_to_ycbcr(&rgb, [a, b, c]);
            let [a, b, c] = &mut scalar;
            rgb_row_to_ycbcr_body(&rgb, [a, b, c]);
            assert_eq!(simd, scalar);
            for k in 0..16 {
                assert_eq!([scalar[0][k], scalar[1][k], scalar[2][k]], crate::transform_layer::rgb_to_ycbcr(rgb[k]));
            }
        }
    }
}
