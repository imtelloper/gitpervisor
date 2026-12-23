//! aarch64(Apple Silicon · Linux ARM) NEON 손 커널: 움직임 탐색 쪽(1/4 화소 · 쌍선형 보간, SAD · SATD · SSD)과 변환 쪽(정수 DCT 4 · 8 · 16
//! 정방향, 8 · 16 역방향, 데드존 양자화, 동영상 프로필의 반 해상도 색 잔차 줄). 본문(`*_body`)의 자동 벡터화는 8탭 · 평균을 i32 칸으로 풀고
//! 줄마다 조각을 모아, 같은 장면의 decision 단계가 x86_64(AVX2 손 커널)의 두 배 넘게 걸렸다(CI 속도 탐침). 식은 이 크레이트의 본문과
//! x86_64 `interpolation_avx2` · `dct_avx2` · `avx2`, wasm32 `interpolation_simd128` 을 NEON(128비트 — AVX2 한 줄이 NEON 둘)으로 옮긴 것이고
//! 값은 본문과 비트까지 같다(`transform_kernels` 의 SIMD 대조 시험이 aarch64 에서 이 길을 본문과 견준다). DCT 는 전부 i32 wrapping 셈이라 더하는
//! 차례가 달라도 같다. 양자화는 AVX2 처럼 0 아닌 자리 비트를 덤으로 내고, 수준값이 모두 0 인 블록은 셈을 건너뛴다.
//! NEON 은 aarch64 타깃의 기본 기능이라 실행 중 탐지가 없다. 그래도 내장 함수를 안전하게 부르려면 함수마다 `#[target_feature(enable = "neon")]`
//! 을 적어야 해서(빌드 설정에 켜져 있는 것으로는 안 된다) 들어오는 자리(`transform_kernels` 의 고르는 자리)만 unsafe 로 부른다. 그 밖의 unsafe 는
//! 길이를 먼저 자른 슬라이스의 읽기 · 쓰기뿐이다.

use super::*;
use core::arch::aarch64::*;

#[inline]
#[target_feature(enable = "neon")]
fn load8(s: &[i16]) -> int16x8_t {
    let s = &s[..8];
    // SAFETY: 위에서 자른 i16 여덟 칸(16바이트)을 읽는다 — vld1q 는 정렬을 요구하지 않는다
    unsafe { vld1q_s16(s.as_ptr()) }
}

#[inline]
#[target_feature(enable = "neon")]
fn store8(v: int16x8_t, out: &mut [i16]) {
    let out = &mut out[..8];
    // SAFETY: 위에서 자른 i16 여덟 칸에 쓴다
    unsafe { vst1q_s16(out.as_mut_ptr(), v) }
}

/// `half_pel_row` 의 8칸: 탭마다 i16 → i32 넓혀 곱해 더한다(어떤 i16 에도 넘치지 않는다). (16 + Σ) >> 5 는 반올림 시프트(16 을 더한다)로,
/// i16 로 묶을 때의 포화는 범위가 i16 안이라 자른 값을 바꾸지 않는다.
#[inline]
#[target_feature(enable = "neon")]
fn half_pel_8(rows: [int16x8_t; 8], low: int16x8_t, high: int16x8_t) -> int16x8_t {
    let (mut lo, mut hi) = (vdupq_n_s32(0), vdupq_n_s32(0));
    for (row, tap) in rows.into_iter().zip(HALF_PEL_TAPS) {
        lo = vmlal_n_s16(lo, vget_low_s16(row), tap as i16);
        hi = vmlal_high_n_s16(hi, row, tap as i16);
    }
    let packed = vcombine_s16(vqrshrn_n_s32::<5>(lo), vqrshrn_n_s32::<5>(hi));
    vminq_s16(vmaxq_s16(packed, low), high)
}

/// 16칸 한 줄: `rows[t]` = t 번째 탭이 읽는 칸들의 시작(16칸 이상).
#[inline]
#[target_feature(enable = "neon")]
fn half_pel_16(rows: [&[i16]; 8], low: int16x8_t, high: int16x8_t, out: &mut [i16]) {
    for half in [0, 8] {
        let mut loaded = [vdupq_n_s16(0); 8];
        for (v, row) in loaded.iter_mut().zip(rows) {
            *v = load8(&row[half..]);
        }
        store8(half_pel_8(loaded, low, high), &mut out[half..]);
    }
}

#[target_feature(enable = "neon")]
pub(super) fn quarter_pel(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], range: SampleRange, out: &mut MacroblockPlane) {
    let (fx, fy) = (mv[0] & 3, mv[1] & 3);
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    if fx == 0 && fy == 0 {
        return copy_macroblock_plane(p, ix, iy, out);
    }
    let (low, high) = (vdupq_n_s16(range.low as i16), vdupq_n_s16(range.high as i16));
    let (columns, rows) = (quarter_pel_taps(fx), quarter_pel_taps(fy));
    let half_columns = columns.contains(&QuarterPelTap::Half);
    let half_rows = rows.contains(&QuarterPelTap::Half);
    let integer_columns = columns.iter().any(|t| *t != QuarterPelTap::Half);
    let mut horizontal = [[0i16; 16]; 23];
    if half_columns {
        let (from, to) = if half_rows { (-3, 20) } else { (0, 17) };
        for r in from..to {
            let s: &[i16; 23] = p.row::<23>(ix - 3, iy + r);
            half_pel_16(std::array::from_fn(|t| &s[t..]), low, high, &mut horizontal[(r + 3) as usize]);
        }
    }
    let mut vertical = [[0i16; 17]; 16];
    if half_rows && integer_columns {
        for (y, row) in vertical.iter_mut().enumerate() {
            let s: [&[i16; 17]; 8] = std::array::from_fn(|t| p.row::<17>(ix, iy + y as i32 + t as i32 - 3));
            half_pel_16(std::array::from_fn(|t| &s[t][..]), low, high, &mut row[..]);
            // 17번째 칸(1/4 화소 3 이 정수 자리 +1 을 읽는다)은 하나뿐이라 그냥 센다
            let acc = 16 + s.iter().zip(HALF_PEL_TAPS).map(|(r, tap)| tap * r[16] as i32).sum::<i32>();
            row[16] = (acc >> 5).clamp(range.low, range.high) as i16;
        }
    }
    let mut diagonal = [[0i16; 16]; 16];
    if half_rows && half_columns {
        for (y, row) in diagonal.iter_mut().enumerate() {
            half_pel_16(std::array::from_fn(|t| &horizontal[y + t][..]), low, high, row);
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
    // 넷의 평균 (a + b + c + d + 2) >> 2. 한 축의 두 탭이 같으면(분수 0 · 2) 표본이 둘씩 같아 (2a + 2c + 2) >> 2 = (a + c + 1) >> 1 이고
    // 반올림 반 덧셈(넘치지 않게 넓혀 센다)이 그 값이다. 두 축 다 같으면 (4a + 2) >> 2 = a. 1/4 화소 15 자리 가운데 11 자리가 이 짧은 길이다
    let (same_rows, same_columns) = (rows[0] == rows[1], columns[0] == columns[1]);
    for (y, o) in out.chunks_exact_mut(16).enumerate() {
        let a = sample_row(rows[0], columns[0], y);
        match (same_rows, same_columns) {
            (true, true) => o.copy_from_slice(&a[..16]),
            (true, false) | (false, true) => {
                let b = if same_rows { sample_row(rows[0], columns[1], y) } else { sample_row(rows[1], columns[0], y) };
                for half in [0, 8] {
                    store8(vrhaddq_s16(load8(&a[half..]), load8(&b[half..])), &mut o[half..]);
                }
            }
            (false, false) => {
                // 합을 i32 로 넓혀 센다(어떤 i16 에도 넘치지 않고, 결과는 i16 에 든다). 반올림 시프트가 2 를 더한다
                let (b, c, d) = (sample_row(rows[0], columns[1], y), sample_row(rows[1], columns[0], y), sample_row(rows[1], columns[1], y));
                for half in [0, 8] {
                    let (a, b, c, d) = (load8(&a[half..]), load8(&b[half..]), load8(&c[half..]), load8(&d[half..]));
                    let lo = vaddq_s32(vaddl_s16(vget_low_s16(a), vget_low_s16(b)), vaddl_s16(vget_low_s16(c), vget_low_s16(d)));
                    let hi = vaddq_s32(vaddl_high_s16(a, b), vaddl_high_s16(c, d));
                    store8(vcombine_s16(vrshrn_n_s32::<2>(lo), vrshrn_n_s32::<2>(hi)), &mut o[half..]);
                }
            }
        }
    }
}

/// 쌍선형이 한 줄(17칸)에서 읽는 넷: 칸 0..8 · 1..9 · 8..16 · 9..17. 아래 줄의 넷은 다음 줄의 위 줄로 다시 쓴다.
#[inline]
#[target_feature(enable = "neon")]
fn bilinear_row_loads(row: &[i16; 17]) -> [int16x8_t; 4] {
    [load8(&row[0..]), load8(&row[1..]), load8(&row[8..]), load8(&row[9..])]
}

/// `bilinear_row` 의 8칸(i16 감싸는 곱 · 합 — 순서가 달라도 2^16 나머지라 같다). 본문의 + 8 은 처음 값으로 둔다: 감싸는 덧셈이라 같고,
/// 반올림 시프트는 넓혀서 더해 i16 끝값에서 본문과 갈린다.
#[inline]
#[target_feature(enable = "neon")]
fn bilinear_8(a: int16x8_t, a1: int16x8_t, b: int16x8_t, b1: int16x8_t, w: [i16; 4]) -> int16x8_t {
    let sum = vmlaq_n_s16(vmlaq_n_s16(vmlaq_n_s16(vmlaq_n_s16(vdupq_n_s16(8), a, w[0]), a1, w[1]), b, w[2]), b1, w[3]);
    vshrq_n_s16::<4>(sum)
}

#[target_feature(enable = "neon")]
pub(super) fn bilinear(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], out: &mut MacroblockPlane) {
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
        return copy_macroblock_plane(p, ix, iy, out);
    }
    let w = bilinear_weights(mv);
    let mut top = bilinear_row_loads(p.row::<17>(ix, iy));
    for (y, o) in out.chunks_exact_mut(16).enumerate() {
        let bottom = bilinear_row_loads(p.row::<17>(ix, iy + y as i32 + 1));
        store8(bilinear_8(top[0], top[1], bottom[0], bottom[1], w), &mut o[..]);
        store8(bilinear_8(top[2], top[3], bottom[2], bottom[3], w), &mut o[8..]);
        top = bottom;
    }
}

/// |a − b| 8칸을 u32 넷에 더한다. 절대 차는 u16 으로 읽으면 어떤 i16 짝에도 맞다(≤ 65535).
#[inline]
#[target_feature(enable = "neon")]
fn add_absolute_differences(sum: uint32x4_t, a: int16x8_t, b: int16x8_t) -> uint32x4_t {
    vpadalq_u16(sum, vreinterpretq_u16_s16(vabdq_s16(a, b)))
}

#[target_feature(enable = "neon")]
pub(super) fn bilinear_sad(p: &Plane, x0: i32, y0: i32, mv: [i32; 2], source: &MacroblockPlane) -> u32 {
    let (ix, iy) = (x0 + (mv[0] >> 2), y0 + (mv[1] >> 2));
    let mut sum = vdupq_n_u32(0);
    if mv[0] & 3 == 0 && mv[1] & 3 == 0 {
        for (r, s) in source.chunks_exact(16).enumerate() {
            let a = p.row::<16>(ix, iy + r as i32);
            for half in [0, 8] {
                sum = add_absolute_differences(sum, load8(&a[half..]), load8(&s[half..]));
            }
        }
        return vaddvq_u32(sum);
    }
    let w = bilinear_weights(mv);
    let mut top = bilinear_row_loads(p.row::<17>(ix, iy));
    for (r, s) in source.chunks_exact(16).enumerate() {
        let bottom = bilinear_row_loads(p.row::<17>(ix, iy + r as i32 + 1));
        sum = add_absolute_differences(sum, bilinear_8(top[0], top[1], bottom[0], bottom[1], w), load8(&s[..]));
        sum = add_absolute_differences(sum, bilinear_8(top[2], top[3], bottom[2], bottom[3], w), load8(&s[8..]));
        top = bottom;
    }
    vaddvq_u32(sum)
}

#[target_feature(enable = "neon")]
pub(super) fn sad(a: &MacroblockPlane, b: &MacroblockPlane) -> u32 {
    let mut sum = vdupq_n_u32(0);
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        sum = add_absolute_differences(sum, load8(x), load8(y));
    }
    vaddvq_u32(sum)
}

/// 본문은 i32 로 d² 를 더한다(넘치면 감싼다). |d|² 를 u32 로 감싸 더한 것과 2^32 나머지가 같아 i32 로 읽으면 같은 값이다.
#[target_feature(enable = "neon")]
pub(super) fn ssd(a: &MacroblockPlane, b: &MacroblockPlane) -> i64 {
    let mut sum = vdupq_n_u32(0);
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        let d = vreinterpretq_u16_s16(vabdq_s16(load8(x), load8(y)));
        sum = vmlal_u16(sum, vget_low_u16(d), vget_low_u16(d));
        sum = vmlal_high_u16(sum, d, d);
    }
    vaddvq_u32(sum) as i32 as i64
}

/// 16x16 SATD(4x4 아다마르) 를 i16 칸에서 — `interpolation_avx2::satd_narrow` 와 같은 범위 논증: 차이가 |d| ≤ 2047 이면 아다마르 값이
/// |·| ≤ 32752 라 i16 에 들어 본문과 같고, 아니면 None(부르는 쪽이 i32 본문으로 간다). 차는 포화 뺄셈이라 i16 밖이면 끝값이 되어 검사에 걸린다.
/// 가로 4점은 짝 바꾸기(i16 · i32 단위)로 합 · 차를 만들고 trn1 으로 엮는다 — (x0, x1, x2, x3) → (x0 + x1, x0 − x1, x2 + x3, x2 − x3) →
/// (y0 + y2, y1 + y3, y0 − y2, y1 − y3) 이 그 4x4 블록 한 줄의 아다마르 넷이다.
#[target_feature(enable = "neon")]
pub(super) fn satd_narrow(a: &MacroblockPlane, b: &MacroblockPlane) -> Option<u32> {
    let (mut largest, mut smallest) = (vdupq_n_s16(0), vdupq_n_s16(0));
    let mut sum = vdupq_n_u32(0);
    for (ga, gb) in a.chunks_exact(64).zip(b.chunks_exact(64)) {
        for half in [0, 8] {
            let mut d = [vdupq_n_s16(0); 4];
            for (r, row) in d.iter_mut().enumerate() {
                *row = vqsubq_s16(load8(&ga[r * 16 + half..]), load8(&gb[r * 16 + half..]));
            }
            for row in d {
                largest = vmaxq_s16(largest, row);
                smallest = vminq_s16(smallest, row);
            }
            let (s0, s1) = (vaddq_s16(d[0], d[1]), vaddq_s16(d[2], d[3]));
            let (d0, d1) = (vsubq_s16(d[0], d[1]), vsubq_s16(d[2], d[3]));
            for row in [vaddq_s16(s0, s1), vsubq_s16(s0, s1), vaddq_s16(d0, d1), vsubq_s16(d0, d1)] {
                let swapped = vrev32q_s16(row);
                let y = vtrn1q_s16(vaddq_s16(row, swapped), vsubq_s16(row, swapped));
                let swapped = vreinterpretq_s16_s32(vrev64q_s32(vreinterpretq_s32_s16(y)));
                let z = vtrn1q_s32(vreinterpretq_s32_s16(vaddq_s16(y, swapped)), vreinterpretq_s32_s16(vsubq_s16(y, swapped)));
                sum = vpadalq_u16(sum, vreinterpretq_u16_s16(vabsq_s16(vreinterpretq_s16_s32(z))));
            }
        }
    }
    if vmaxvq_s16(largest) > 2047 || vminvq_s16(smallest) < -2047 {
        return None;
    }
    Some(vaddvq_u32(sum))
}

// ---- 변환 쪽 ----

type Rows<const N: usize, const L: usize> = [[int32x4_t; L]; N];

#[inline]
#[target_feature(enable = "neon")]
fn load4(s: &[i32]) -> int32x4_t {
    let s = &s[..4];
    // SAFETY: 위에서 자른 i32 네 칸을 읽는다 — vld1q 는 정렬을 요구하지 않는다
    unsafe { vld1q_s32(s.as_ptr()) }
}

#[inline]
#[target_feature(enable = "neon")]
fn store4(v: int32x4_t, out: &mut [i32]) {
    let out = &mut out[..4];
    // SAFETY: 위에서 자른 i32 네 칸에 쓴다
    unsafe { vst1q_s32(out.as_mut_ptr(), v) }
}

/// i16 네 칸을 i32 로 넓혀 읽는다.
#[inline]
#[target_feature(enable = "neon")]
fn widen4(plane: &[i16; 256], at: usize) -> int32x4_t {
    let s = &plane[at..at + 4];
    // SAFETY: 위에서 자른 i16 네 칸(8바이트)을 읽는다
    vmovl_s16(unsafe { vld1_s16(s.as_ptr()) })
}

/// `forward_pass` 의 나비를 i32 네 칸 묶음 L 개로. 반올림 값은 누적의 처음 값으로 둔다 — wrapping 덧셈이라 끝에 더한 것과 같다.
/// `vshlq_s32` 에 음수 시프트를 주면 산술 오른쪽 시프트(버림)라 본문의 `>>` 와 같다.
#[inline]
#[target_feature(enable = "neon")]
fn forward_pass<const N: usize, const L: usize>(x: &Rows<N, L>, c: &Square<N>, rounding: i32, shift: i32) -> Rows<N, L> {
    let zero = vdupq_n_s32(0);
    let (rounding, shift) = (vdupq_n_s32(rounding), vdupq_n_s32(-shift));
    let mut y = [[zero; L]; N];
    let mut v = *x;
    let (mut size, mut level) = (N, 0);
    while size > 1 {
        let half = size / 2;
        let mut odd = [[zero; L]; N];
        for i in 0..half {
            for j in 0..L {
                odd[i][j] = vsubq_s32(v[i][j], v[size - 1 - i][j]);
                v[i][j] = vaddq_s32(v[i][j], v[size - 1 - i][j]);
            }
        }
        for m in 0..half {
            let k = (2 * m + 1) << level;
            let mut acc = [rounding; L];
            for i in 0..half {
                for j in 0..L {
                    acc[j] = vmlaq_n_s32(acc[j], odd[i][j], c[k][i]);
                }
            }
            for j in 0..L {
                y[k][j] = vshlq_s32(acc[j], shift);
            }
        }
        size = half;
        level += 1;
    }
    for j in 0..L {
        y[0][j] = vshlq_s32(vmlaq_n_s32(rounding, v[0][j], c[0][0]), shift);
    }
    y
}

/// `inverse_pass` 의 나비. 출력 칸마다 DC 항(v[0])이 정확히 한 번 더해지므로 반올림 값을 v[0] 에 미리 더해 둔다(wrapping 이라 같다).
#[inline]
#[target_feature(enable = "neon")]
fn inverse_pass<const N: usize, const L: usize>(y: &Rows<N, L>, c: &Square<N>, rounding: i32, shift: i32, used: usize) -> Rows<N, L> {
    let zero = vdupq_n_s32(0);
    let (rounding, shift) = (vdupq_n_s32(rounding), vdupq_n_s32(-shift));
    let mut v = [[zero; L]; N];
    for j in 0..L {
        v[0][j] = vmlaq_n_s32(rounding, y[0][j], c[0][0]);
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
                for j in 0..L {
                    odd[j] = vmlaq_n_s32(odd[j], y[k][j], c[k][i]);
                }
            }
        }
        for i in 0..half {
            for j in 0..L {
                let even = v[i][j];
                v[size - 1 - i][j] = vsubq_s32(even, odd[i][j]);
                v[i][j] = vaddq_s32(even, odd[i][j]);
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
            *value = vshlq_s32(*value, shift);
        }
    }
    v
}

#[inline]
#[target_feature(enable = "neon")]
fn transpose4(r: [int32x4_t; 4]) -> [int32x4_t; 4] {
    // (a0 b0 a2 b2) · (a1 b1 a3 b3) · (c0 d0 c2 d2) · (c1 d1 c3 d3) 을 64비트 짝으로 다시 엮는다
    let t0 = vreinterpretq_s64_s32(vtrn1q_s32(r[0], r[1]));
    let t1 = vreinterpretq_s64_s32(vtrn2q_s32(r[0], r[1]));
    let t2 = vreinterpretq_s64_s32(vtrn1q_s32(r[2], r[3]));
    let t3 = vreinterpretq_s64_s32(vtrn2q_s32(r[2], r[3]));
    [
        vreinterpretq_s32_s64(vtrn1q_s64(t0, t2)),
        vreinterpretq_s32_s64(vtrn1q_s64(t1, t3)),
        vreinterpretq_s32_s64(vtrn2q_s64(t0, t2)),
        vreinterpretq_s32_s64(vtrn2q_s64(t1, t3)),
    ]
}

#[inline]
#[target_feature(enable = "neon")]
fn transpose<const N: usize, const L: usize>(a: &Rows<N, L>) -> Rows<N, L> {
    let mut b = [[vdupq_n_s32(0); L]; N];
    for rb in 0..L {
        for cb in 0..L {
            let block = transpose4([a[cb * 4][rb], a[cb * 4 + 1][rb], a[cb * 4 + 2][rb], a[cb * 4 + 3][rb]]);
            for (i, row) in block.into_iter().enumerate() {
                b[rb * 4 + i][cb] = row;
            }
        }
    }
    b
}

#[inline]
#[target_feature(enable = "neon")]
fn load<const N: usize, const L: usize>(x: &[i32; 256]) -> Rows<N, L> {
    let mut rows = [[vdupq_n_s32(0); L]; N];
    for (r, row) in rows.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = load4(&x[r * N + j * 4..]);
        }
    }
    rows
}

#[inline]
#[target_feature(enable = "neon")]
fn store<const N: usize, const L: usize, const S: usize>(rows: &Rows<N, L>) -> [i32; S] {
    let mut out = [0i32; S];
    for (r, row) in rows.iter().enumerate() {
        for (j, v) in row.iter().enumerate() {
            store4(*v, &mut out[r * N + j * 4..]);
        }
    }
    out
}

/// 원본 − 예측의 블록을 MB 평면에서 바로 행 벡터로 읽는다(잔차를 256칸 배열에 썼다가 다시 읽지 않는다).
#[inline]
#[target_feature(enable = "neon")]
fn load_residual<const N: usize, const L: usize>(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> Rows<N, L> {
    let mut rows = [[vdupq_n_s32(0); L]; N];
    for (r, row) in rows.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let at = (oy + r) * 16 + ox + j * 4;
            *v = match prediction {
                Some(p) => vsubq_s32(widen4(source, at), widen4(p, at)),
                None => widen4(source, at),
            };
        }
    }
    rows
}

#[inline]
#[target_feature(enable = "neon")]
fn forward_square<const N: usize, const L: usize>(rows: &Rows<N, L>, c: &Square<N>) -> Rows<N, L> {
    let a = forward_pass::<N, L>(rows, c, 256, 9);
    transpose(&forward_pass::<N, L>(&transpose(&a), c, 1 << 14, 15))
}

#[inline]
#[target_feature(enable = "neon")]
fn inverse_square<const N: usize, const L: usize>(rows: &Rows<N, L>, c: &Square<N>, (rows_used, columns_used): (usize, usize)) -> Rows<N, L> {
    let a = inverse_pass::<N, L>(rows, c, 256, 9, rows_used);
    transpose(&inverse_pass::<N, L>(&transpose(&a), c, 1 << 14, 15, columns_used))
}

#[cfg(test)]
#[target_feature(enable = "neon")]
pub(super) fn forward8(x: &[i32; 256]) -> [i32; 256] {
    store::<8, 2, 256>(&forward_square::<8, 2>(&load::<8, 2>(x), &DCT8))
}

#[cfg(test)]
#[target_feature(enable = "neon")]
pub(super) fn forward16(x: &[i32; 256]) -> [i32; 256] {
    store::<16, 4, 256>(&forward_square::<16, 4>(&load::<16, 4>(x), &DCT16))
}

#[target_feature(enable = "neon")]
pub(super) fn forward8_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [i32; 64] {
    store::<8, 2, 64>(&forward_square::<8, 2>(&load_residual::<8, 2>(source, prediction, ox, oy), &DCT8))
}

#[target_feature(enable = "neon")]
pub(super) fn forward16_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>) -> [i32; 256] {
    store::<16, 4, 256>(&forward_square::<16, 4>(&load_residual::<16, 4>(source, prediction, 0, 0), &DCT16))
}

/// 8x8 자리의 4x4 넷: 4x4 블록의 한 행이 i32 네 칸 벡터 하나라 블록마다 나비 둘과 4x4 전치 둘이다. 반환 [s] 는 블록 (s & 1, s >> 1) 의 행 우선 16칸.
#[target_feature(enable = "neon")]
pub(super) fn forward4_quad_of_residual(source: &[i16; 256], prediction: Option<&[i16; 256]>, ox: usize, oy: usize) -> [[i32; 16]; 4] {
    let mut out = [[0i32; 16]; 4];
    for (s, block) in out.iter_mut().enumerate() {
        let rows = load_residual::<4, 1>(source, prediction, ox + (s & 1) * 4, oy + (s >> 1) * 4);
        *block = store::<4, 1, 16>(&forward_square::<4, 1>(&rows, &DCT4));
    }
    out
}

#[target_feature(enable = "neon")]
pub(super) fn inverse8(y: &[i32; 256], used: (usize, usize)) -> [i32; 256] {
    store::<8, 2, 256>(&inverse_square::<8, 2>(&load::<8, 2>(y), &DCT8, used))
}

#[target_feature(enable = "neon")]
pub(super) fn inverse16(y: &[i32; 256], used: (usize, usize)) -> [i32; 256] {
    store::<16, 4, 256>(&inverse_square::<16, 4>(&load::<16, 4>(y), &DCT16, used))
}

/// 반 해상도 색 잔차의 줄 y(0..8): 2x2 합을 i32 칸에서 센 (합 + 2) >> 2 여덟 칸. 이웃 둘의 합은 짝 덧셈(넓히며 더하기)으로, 원본 합 − 예측 합은
/// 본문의 Σ(원본 − 예측)과 i32 에서 같다(넘치지 않는다). 본문의 `as i16` 으로 줄이는 것은 부르는 쪽이 한다.
#[inline]
#[target_feature(enable = "neon")]
fn downsampled_chroma_row(source: &MacroblockPlane, prediction: &MacroblockPlane, y: usize) -> [int32x4_t; 2] {
    let (upper, lower) = (2 * y * 16, (2 * y + 1) * 16);
    let two = vdupq_n_s32(2);
    let mut row = [two; 2];
    for (h, v) in row.iter_mut().enumerate() {
        let s = vpadalq_s16(vpaddlq_s16(load8(&source[upper + h * 8..])), load8(&source[lower + h * 8..]));
        let p = vpadalq_s16(vpaddlq_s16(load8(&prediction[upper + h * 8..])), load8(&prediction[lower + h * 8..]));
        *v = vshrq_n_s32::<2>(vaddq_s32(vsubq_s32(s, p), two));
    }
    row
}

/// `forward8_of_residual(내리기(원본, 예측))` 을 내리기 줄에서 바로: 줄 값을 i16 로 줄였다 늘리는 것(좁히기 · 넓히기)이 내리기 본문의 `as i16` 과
/// `load_residual` 의 넓히기와 같다.
#[target_feature(enable = "neon")]
pub(super) fn forward8_of_downsampled_residual(source: &[i16; 256], prediction: &[i16; 256]) -> [i32; 64] {
    let mut rows: Rows<8, 2> = [[vdupq_n_s32(0); 2]; 8];
    for (y, row) in rows.iter_mut().enumerate() {
        let d = downsampled_chroma_row(source, prediction, y);
        *row = [vmovl_s16(vmovn_s32(d[0])), vmovl_s16(vmovn_s32(d[1]))];
    }
    store::<8, 2, 64>(&forward_square::<8, 2>(&rows, &DCT8))
}

/// 동영상 프로필 색 블록의 반 해상도 잔차 d(8x8): 역양자화(`dequantize_level` 을 네 칸씩) → `inverse_dct(c, 8)`(계수가 DC 하나면 그 값 하나,
/// 아니면 두 패스). 역양자화의 곱은 i32 칸에서 센다: |수준값| ≤ `LEVEL_MAX` · 간격 < 2^13 이라 곱이 2^31 안이다(본문은 i64) — AVX2 와 같은 전제.
#[inline]
#[target_feature(enable = "neon")]
fn half_resolution_chroma_residual(levels: &[i32; 64], step: i32) -> Rows<8, 2> {
    let (step, eight, cap) = (vdupq_n_s32(step), vdupq_n_u32(8), vdupq_n_u32(32767));
    let mut c: Rows<8, 2> = [[vdupq_n_s32(0); 2]; 8];
    let (mut rows, mut any_column) = (0, [vdupq_n_s32(0); 2]);
    for (r, row) in c.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let level = load4(&levels[r * 8 + j * 4..]);
            let product = vreinterpretq_u32_s32(vmulq_s32(vabsq_s32(level), step));
            let magnitude = vreinterpretq_s32_u32(vminq_u32(vshrq_n_u32::<4>(vaddq_u32(product, eight)), cap));
            let sign = vshrq_n_s32::<31>(level);
            *v = vsubq_s32(veorq_s32(magnitude, sign), sign);
            any_column[j] = vorrq_s32(any_column[j], *v);
        }
        if vmaxvq_u32(vreinterpretq_u32_s32(vorrq_s32(row[0], row[1]))) != 0 {
            rows = r + 1;
        }
    }
    // 0 아닌 열의 끝(`used_rows_and_columns` 와 같은 값)
    let mut column_bits = [0i32; 8];
    store4(any_column[0], &mut column_bits[..4]);
    store4(any_column[1], &mut column_bits[4..]);
    let columns = column_bits.iter().rposition(|&v| v != 0).map_or(0, |c| c + 1);
    if rows <= 1 && columns <= 1 {
        return [[vdupq_n_s32(inverse_dct_of_dc(vgetq_lane_s32::<0>(c[0][0]), 8)); 2]; 8];
    }
    inverse_square::<8, 2>(&c, &DCT8, (rows, columns))
}

/// 올려 더하기(`add_upsampled_chroma_residual`)의 반 해상도 줄 하나를 i16 칸에서: d 줄(i32 여덟 칸)을 ±1024 로 잘라 두 칸씩 되풀이하고 예측 줄
/// 2y · 2y+1 에 더해 색 범위로 자른 복원 두 줄([줄][왼 · 오른 여덟 칸]). 예측이 색 범위(±512) 안일 때만 본문과 같다(AVX2 와 같은 전제 —
/// `reconstruct_half_resolution_chroma_of_levels` 위 주석).
#[inline]
#[target_feature(enable = "neon")]
fn upsampled_chroma_rows(prediction: &MacroblockPlane, d: [int32x4_t; 2], half_y: usize) -> [[int16x8_t; 2]; 2] {
    let (cap_low, cap_high) = (vdupq_n_s32(-1024), vdupq_n_s32(1024));
    // ±1024 로 자른 뒤라 좁히기(아래 16비트)가 값을 바꾸지 않는다
    let packed = vcombine_s16(vmovn_s32(vminq_s32(vmaxq_s32(d[0], cap_low), cap_high)), vmovn_s32(vminq_s32(vmaxq_s32(d[1], cap_low), cap_high)));
    let repeated = [vzip1q_s16(packed, packed), vzip2q_s16(packed, packed)];
    let (low, high) = (vdupq_n_s16(CHROMA_RANGE.low as i16), vdupq_n_s16(CHROMA_RANGE.high as i16));
    let mut rows = [[vdupq_n_s16(0); 2]; 2];
    for (k, row) in rows.iter_mut().enumerate() {
        for (h, v) in row.iter_mut().enumerate() {
            let p = load8(&prediction[(2 * half_y + k) * 16 + h * 8..]);
            *v = vminq_s16(vmaxq_s16(vaddq_s16(p, repeated[h]), low), high);
        }
    }
    rows
}

/// 색 시험의 왜곡: 잔차 → 올려 더하기 → 원본과의 SSD 를 레지스터에서 잇는다. 차는 i16 칸에서 센다: 원본 · 복원이 색 범위 안이라 차는 ±1024,
/// 제곱의 합은 칸마다 64개라 i32 안이다.
#[target_feature(enable = "neon")]
pub(super) fn half_resolution_chroma_distortion(levels: &[i32; 64], step: i32, prediction: &[i16; 256], source: &[i16; 256]) -> i64 {
    let d = half_resolution_chroma_residual(levels, step);
    let mut sum = vdupq_n_s32(0);
    for (half_y, row) in d.iter().enumerate() {
        for (k, restored) in upsampled_chroma_rows(prediction, *row, half_y).into_iter().enumerate() {
            for (h, restored) in restored.into_iter().enumerate() {
                let e = vsubq_s16(load8(&source[(2 * half_y + k) * 16 + h * 8..]), restored);
                sum = vmlal_s16(sum, vget_low_s16(e), vget_low_s16(e));
                sum = vmlal_high_s16(sum, e, e);
            }
        }
    }
    vaddvq_s32(sum) as i64
}

/// 같은 복원을 `out` 에 쓴다(부호기의 정해진 색 블록).
#[target_feature(enable = "neon")]
pub(super) fn reconstruct_half_resolution_chroma_of_levels(levels: &[i32; 64], step: i32, prediction: &[i16; 256], out: &mut [i16; 256]) {
    let d = half_resolution_chroma_residual(levels, step);
    for (half_y, row) in d.iter().enumerate() {
        for (k, restored) in upsampled_chroma_rows(prediction, *row, half_y).into_iter().enumerate() {
            for (h, restored) in restored.into_iter().enumerate() {
                store8(restored, &mut out[(2 * half_y + k) * 16 + h * 8..]);
            }
        }
    }
}

/// `quantize_block_body` 를 네 칸씩(AVX2 `avx2::quantize_block` 의 짝): 32x32→64 곱은 넓히는 곱으로, 왜곡 제곱은 i64 로 더한다(|e| ≤ 2^15 이라
/// 본문의 i32 제곱과 같다). 0 아닌 칸은 `nonzero` 비트로도 낸다. 수준값이 모두 0 인 블록은 왜곡 = Σ 크기² 뿐이다(크기 ≤ 4095, 칸마다 N / 4 개라
/// i32 칸 합이 넘치지 않는다).
#[target_feature(enable = "neon")]
pub(super) fn quantize_block<const N: usize>(
    coefficients: &[i32; N],
    levels: &mut [i32; N],
    zigzag_position: &[u8; N],
    quantizer: &DeadzoneQuantizer,
    nonzero: &mut NonzeroMask,
) -> QuantizedBlockStats {
    const { assert!(N % 8 == 0) };
    *nonzero = [0; 4];
    let mut largest = vdupq_n_u32(0);
    for i in (0..N).step_by(4) {
        largest = vmaxq_u32(largest, vreinterpretq_u32_s32(vabsq_s32(load4(&coefficients[i..]))));
    }
    if vmaxvq_u32(largest) <= quantizer.zero_magnitude_max {
        let mut squares = vdupq_n_s32(0);
        for i in (0..N).step_by(4) {
            let magnitude = vabsq_s32(load4(&coefficients[i..]));
            squares = vmlaq_s32(squares, magnitude, magnitude);
        }
        levels.fill(0);
        return QuantizedBlockStats { distortion: vaddlvq_s32(squares), nonzero: 0, length_sum: 0, end: 0 };
    }
    let (step, deadzone, reciprocal) = (vdupq_n_u32(quantizer.step as u32), vdupq_n_u32(quantizer.deadzone), vdupq_n_u32(quantizer.reciprocal));
    let (cap, numerator_max, level_max) = (vdupq_n_u32(1 << 15), vdupq_n_u32((1 << 20) - 1), vdupq_n_u32(LEVEL_MAX));
    let (eight, restored_max, exponent_bias, one) = (vdupq_n_u32(8), vdupq_n_u32(32767), vdupq_n_u32(126), vdupq_n_u32(1));
    let lane_bits = {
        let bits = [1u32, 2, 4, 8];
        // SAFETY: 네 칸 배열을 읽는다
        unsafe { vld1q_u32(bits.as_ptr()) }
    };
    let (mut distortion, mut coded_count, mut length_sum, mut end) = (vdupq_n_s64(0), vdupq_n_u32(0), vdupq_n_u32(0), vdupq_n_u32(0));
    for i in (0..N).step_by(8) {
        let positions = {
            let p = &zigzag_position[i..i + 8];
            // SAFETY: 위에서 자른 u8 여덟 칸을 읽는다
            vmovl_u8(unsafe { vld1_u8(p.as_ptr()) })
        };
        let mut bits = 0u32;
        for (h, position) in [vmovl_u16(vget_low_u16(positions)), vmovl_high_u16(positions)].into_iter().enumerate() {
            let at = i + 4 * h;
            let c = load4(&coefficients[at..]);
            let magnitude = vminq_u32(vreinterpretq_u32_s32(vabsq_s32(c)), cap);
            let numerator = vminq_u32(vaddq_u32(vshlq_n_u32::<4>(magnitude), deadzone), numerator_max);
            let low = vshrq_n_u64::<33>(vmull_u32(vget_low_u32(numerator), vget_low_u32(reciprocal)));
            let high = vshrq_n_u64::<33>(vmull_high_u32(numerator, reciprocal));
            let level = vminq_u32(vmovn_high_u64(vmovn_u64(low), high), level_max);
            let restored = vminq_u32(vshrq_n_u32::<4>(vmlaq_u32(eight, level, step)), restored_max);
            let e = vreinterpretq_s32_u32(vsubq_u32(magnitude, restored));
            distortion = vmlal_s32(distortion, vget_low_s32(e), vget_low_s32(e));
            distortion = vmlal_high_s32(distortion, e, e);
            let sign = vshrq_n_s32::<31>(c);
            store4(vsubq_s32(veorq_s32(vreinterpretq_s32_u32(level), sign), sign), &mut levels[at..]);
            let coded = vtstq_u32(level, level);
            coded_count = vsubq_u32(coded_count, coded);
            bits |= vaddvq_u32(vandq_u32(coded, lane_bits)) << (4 * h);
            // 비트 길이 = f32 지수 − 126(수준값 < 2^24 라 정확)
            let length = vsubq_u32(vshrq_n_u32::<23>(vreinterpretq_u32_f32(vcvtq_f32_u32(level))), exponent_bias);
            length_sum = vaddq_u32(length_sum, vandq_u32(length, coded));
            end = vmaxq_u32(end, vandq_u32(vaddq_u32(position, one), coded));
        }
        nonzero[i >> 6] |= (bits as u64) << (i & 63);
    }
    QuantizedBlockStats { distortion: vaddvq_s64(distortion), nonzero: vaddvq_u32(coded_count), length_sum: vaddvq_u32(length_sum), end: vmaxvq_u32(end) }
}
