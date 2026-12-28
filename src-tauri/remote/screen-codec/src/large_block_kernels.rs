//! 큰 블록 변환층의 셈: 정수 DCT, 반화소 보간, 어긋남(SAD · SATD) 재기, 양자화, 고리 안 거르기의 8×8 변환.
//! 본문은 벡터 연산(`large_block_lanes`)으로 한 번만 쓴다. 비트열이 정하는 셈(역변환 · 보간 · 거르기)은 모든 명령 집합에서 비트까지 같다.
//!
//! 화소는 ×4 눈금의 i16(0 ..= `SAMPLE_MAX`)이고, 부호기의 탐색만 8비트 사본을 본다.

use crate::large_block_lanes::{large_block_kernel, Isa, Lanes};
use crate::large_block_tables::{DCT16, DCT32, DCT4, DCT8, HALF_PEL_TAPS};

pub(crate) const SAMPLE_MAX: i16 = 1023;

// ---------------------------------------------------------------- 정수 DCT

/// 짝 · 홀 접기(Chen · Smith · Fralick 1977)의 곱수: 단마다 홀수 절반만 행렬로 곱한다. 이웃한 두 입력의 곱을 한 번에 더하게 둘씩 묶어 둔다.
struct Folds {
    ends: [[i16; 2]; 2],
    inverse4: [[[i16; 2]; 1]; 2],
    inverse8: [[[i16; 2]; 2]; 4],
    inverse16: [[[i16; 2]; 4]; 8],
    inverse32: [[[i16; 2]; 8]; 16],
    forward4: [[[i16; 2]; 1]; 2],
    forward8: [[[i16; 2]; 2]; 4],
    forward16: [[[i16; 2]; 4]; 8],
    forward32: [[[i16; 2]; 8]; 16],
}

/// 2·HALF 점 단의 역방향: 출력 i 마다 홀수 번째 입력 (4p + 1, 4p + 3) 의 곱수.
const fn inverse_fold<const N: usize, const HALF: usize, const QUARTER: usize>(m: &[[i16; N]; N]) -> [[[i16; 2]; QUARTER]; HALF] {
    let mut table = [[[0; 2]; QUARTER]; HALF];
    let step = N / (2 * HALF);
    let mut i = 0;
    while i < HALF && step > 0 {
        let mut p = 0;
        while p < QUARTER {
            table[i][p] = [m[step * (4 * p + 1)][i], m[step * (4 * p + 3)][i]];
            p += 1;
        }
        i += 1;
    }
    table
}

/// 정방향: 홀수 번째 출력 2j + 1 마다 앞 절반 자리 (2p, 2p + 1) 의 곱수.
const fn forward_fold<const N: usize, const HALF: usize, const QUARTER: usize>(m: &[[i16; N]; N]) -> [[[i16; 2]; QUARTER]; HALF] {
    let mut table = [[[0; 2]; QUARTER]; HALF];
    let step = N / (2 * HALF);
    let mut j = 0;
    while j < HALF && step > 0 {
        let mut p = 0;
        while p < QUARTER {
            table[j][p] = [m[step * (2 * j + 1)][2 * p], m[step * (2 * j + 1)][2 * p + 1]];
            p += 1;
        }
        j += 1;
    }
    table
}

const fn folds<const N: usize>(m: &[[i16; N]; N]) -> Folds {
    Folds {
        ends: [[m[0][0], m[0][0]], [m[0][0], -m[0][0]]],
        inverse4: inverse_fold(m),
        inverse8: inverse_fold(m),
        inverse16: inverse_fold(m),
        inverse32: inverse_fold(m),
        forward4: forward_fold(m),
        forward8: forward_fold(m),
        forward16: forward_fold(m),
        forward32: forward_fold(m),
    }
}

static FOLDS4: Folds = folds(&DCT4);
static FOLDS8: Folds = folds(&DCT8);
static FOLDS16: Folds = folds(&DCT16);
static FOLDS32: Folds = folds(&DCT32);

#[inline(always)]
const fn folds_of(n: usize) -> &'static Folds {
    match n {
        4 => &FOLDS4,
        8 => &FOLDS8,
        16 => &FOLDS16,
        _ => &FOLDS32,
    }
}

type Twin<V> = (<V as Lanes>::Long, <V as Lanes>::Long);

#[inline(always)]
unsafe fn twin_add<V: Lanes>(a: Twin<V>, b: Twin<V>) -> Twin<V> {
    unsafe { (V::long_add(a.0, b.0), V::long_add(a.1, b.1)) }
}

#[inline(always)]
unsafe fn twin_sub<V: Lanes>(a: Twin<V>, b: Twin<V>) -> Twin<V> {
    unsafe { (V::long_sub(a.0, b.0), V::long_sub(a.1, b.1)) }
}

/// 역방향 한 단: 짝수 절반 `e[..HALF]` 에 홀수 절반을 더하고 빼 2·HALF 점을 낸다. `USED` 번째부터의 입력은 0 이다.
#[inline(always)]
unsafe fn inverse_level<V: Lanes, const N: usize, const USED: usize, const HALF: usize, const QUARTER: usize>(table: &[[[i16; 2]; QUARTER]; HALF], input: &[V; N], e: &mut [Twin<V>; N]) {
    unsafe {
        let step = N / (2 * HALF);
        if step >= USED {
            for i in 0..HALF {
                e[2 * HALF - 1 - i] = e[i];
            }
            return;
        }
        let zero = V::splat(0);
        let mut couples = [zero.couple(zero); QUARTER];
        let mut filled = 0;
        while filled < QUARTER && step * (4 * filled + 1) < USED {
            let second = step * (4 * filled + 3);
            couples[filled] = input[step * (4 * filled + 1)].couple(if second < USED { input[second] } else { zero });
            filled += 1;
        }
        for i in 0..HALF {
            let mut odd = V::multiply(couples[0], V::pair(&table[i][0]));
            for p in 1..filled {
                odd = twin_add::<V>(odd, V::multiply(couples[p], V::pair(&table[i][p])));
            }
            let even = e[i];
            e[i] = twin_add::<V>(even, odd);
            e[2 * HALF - 1 - i] = twin_sub::<V>(even, odd);
        }
    }
}

/// N 점 역 DCT(칸마다 하나씩): (Σ + 2^(SHIFT - 1)) >> SHIFT 를 i16 으로 포화한다.
#[inline(always)]
unsafe fn inverse_points<V: Lanes, const N: usize, const USED: usize, const SHIFT: i32>(input: &[V; N]) -> [V; N] {
    unsafe {
        let folds = folds_of(N);
        let round = V::long_splat(1 << (SHIFT - 1));
        let mut e = [(round, round); N];
        let ends = input[0].couple(if N / 2 < USED { input[N / 2] } else { V::splat(0) });
        for i in 0..2 {
            e[i] = twin_add::<V>(e[i], V::multiply(ends, V::pair(&folds.ends[i])));
        }
        inverse_level::<V, N, USED, 2, 1>(&folds.inverse4, input, &mut e);
        if N >= 8 {
            inverse_level::<V, N, USED, 4, 2>(&folds.inverse8, input, &mut e);
        }
        if N >= 16 {
            inverse_level::<V, N, USED, 8, 4>(&folds.inverse16, input, &mut e);
        }
        if N >= 32 {
            inverse_level::<V, N, USED, 16, 8>(&folds.inverse32, input, &mut e);
        }
        let mut out = [V::splat(0); N];
        for i in 0..N {
            out[i] = V::narrow(V::long_shift_right::<SHIFT>(e[i].0), V::long_shift_right::<SHIFT>(e[i].1));
        }
        out
    }
}

const FIRST_SHIFT: i32 = 10;
const SECOND_SHIFT: i32 = 14;

/// 첫 단계(가로): 뒤집힌 계수(줄 = 가로 주파수)를 칸 = 세로 주파수로 읽어 줄 = 가로 자리로 적는다.
#[inline(always)]
unsafe fn inverse_first<V: Lanes, const N: usize, const USED: usize>(from: *const i16, down: usize, to: *mut i16) {
    unsafe {
        for at in (0..down).step_by(V::WORDS) {
            let mut input = [V::splat(0); N];
            for u in 0..USED {
                input[u] = V::load(from.add(u * N + at));
            }
            let out = inverse_points::<V, N, USED, FIRST_SHIFT>(&input);
            for x in 0..N {
                out[x].store(to.add(x * N + at));
            }
        }
    }
}

/// 둘째 단계(세로): 뒤집어 읽어 잔차를 낸다.
#[inline(always)]
unsafe fn inverse_second<V: Lanes, const N: usize, const USED: usize>(from: *const i16, to: *mut i16) {
    unsafe {
        for at in (0..N).step_by(V::WORDS) {
            let mut input = [V::splat(0); N];
            for v in (0..USED).step_by(8) {
                let rows = std::array::from_fn(|r| V::load_groups(from.add((at + r) * N + v), 8 * N));
                input[v..v + 8].copy_from_slice(&V::transpose8(rows));
            }
            let out = inverse_points::<V, N, USED, SECOND_SHIFT>(&input);
            for y in 0..N {
                out[y].store(to.add(y * N + at));
            }
        }
    }
}

#[inline(always)]
unsafe fn transpose4<V: Lanes>(r: [V; 4]) -> [V; 4] {
    unsafe {
        let (a, b) = (r[0].interleave16(r[1]).0, r[2].interleave16(r[3]).0);
        let (low, high) = a.interleave32(b);
        [low, low.interleave64(low).1, high, high.interleave64(high).1]
    }
}

#[inline(always)]
unsafe fn inverse_transform_body<I: Isa>(coefficients: &[i16], size_log2: usize, across: usize, down: usize, residual: &mut [i16]) {
    let n = 1 << size_log2;
    assert!(coefficients.len() >= n * n && residual.len() >= n * n && (1..=n).contains(&across) && (1..=n).contains(&down));
    let (from, to) = (coefficients.as_ptr(), residual.as_mut_ptr());
    // SAFETY: 읽고 쓰는 자리는 모두 n × n 안이다(위에서 확인했다)
    unsafe {
        match size_log2 {
            2 => {
                let rows: [I::Narrow; 4] = std::array::from_fn(|r| I::Narrow::load_half(from.add(4 * r)));
                let rows = transpose4(inverse_points::<I::Narrow, 4, 4, FIRST_SHIFT>(&rows));
                let rows = inverse_points::<I::Narrow, 4, 4, SECOND_SHIFT>(&rows);
                for (y, row) in rows.into_iter().enumerate() {
                    row.store_half(to.add(4 * y));
                }
            }
            3 => {
                let rows: [I::Narrow; 8] = std::array::from_fn(|r| I::Narrow::load(from.add(8 * r)));
                let rows = if across > 4 { inverse_points::<I::Narrow, 8, 8, FIRST_SHIFT>(&rows) } else { inverse_points::<I::Narrow, 8, 4, FIRST_SHIFT>(&rows) };
                let rows = I::Narrow::transpose8(rows);
                let rows = if down > 4 { inverse_points::<I::Narrow, 8, 8, SECOND_SHIFT>(&rows) } else { inverse_points::<I::Narrow, 8, 4, SECOND_SHIFT>(&rows) };
                for (y, row) in rows.into_iter().enumerate() {
                    row.store(to.add(8 * y));
                }
            }
            4 => {
                let mut middle = std::mem::MaybeUninit::<[i16; 256]>::uninit();
                let half = middle.as_mut_ptr() as *mut i16;
                if across > 8 {
                    inverse_first::<I::Wide, 16, 16>(from, down, half);
                } else {
                    inverse_first::<I::Wide, 16, 8>(from, down, half);
                }
                if down > 8 {
                    inverse_second::<I::Wide, 16, 16>(half, to);
                } else {
                    inverse_second::<I::Wide, 16, 8>(half, to);
                }
            }
            _ => {
                let mut middle = std::mem::MaybeUninit::<[i16; 1024]>::uninit();
                let half = middle.as_mut_ptr() as *mut i16;
                // 둘째 단계는 8 · 16 · 32 칸을 읽는다 — 여덟 칸짜리 벡터도 그만큼 채우게 한다(17 ~ 24 면 스물네 칸에서 멈춘다)
                let down = if down > 16 { 32 } else { down };
                match across {
                    0..=8 => inverse_first::<I::Wide, 32, 8>(from, down, half),
                    9..=16 => inverse_first::<I::Wide, 32, 16>(from, down, half),
                    _ => inverse_first::<I::Wide, 32, 32>(from, down, half),
                }
                match down {
                    0..=8 => inverse_second::<I::Wide, 32, 8>(half, to),
                    9..=16 => inverse_second::<I::Wide, 32, 16>(half, to),
                    _ => inverse_second::<I::Wide, 32, 32>(half, to),
                }
            }
        }
    }
}
large_block_kernel! {
    /// 역 DCT(n = 4 · 8 · 16 · 32). `coefficients` 는 뒤집혀 있다 — 줄이 가로 주파수, 칸이 세로 주파수다. 가로 주파수 `across` 번째, 세로 주파수
    /// `down` 번째부터는 모두 0 이어야 한다(셈할 곳을 줄인다). 첫 단계는 >> 10, 둘째 단계는 >> 14 로 반올림하고 둘 다 i16 으로 포화한다.
    fn inverse_transform(coefficients: &[i16], size_log2: usize, across: usize, down: usize, residual: &mut [i16]) = inverse_transform_body;
}

/// 정방향 한 단: 앞 절반과 뒤 절반의 차로 홀수 번째 출력을 내고, 합을 다음 단에 남긴다.
#[inline(always)]
unsafe fn forward_level<V: Lanes, const N: usize, const HALF: usize, const QUARTER: usize>(table: &[[[i16; 2]; QUARTER]; HALF], x: &mut [V; N], round: V::Long, shift: u32, out: &mut [V; N]) {
    unsafe {
        let step = N / (2 * HALF);
        let mut differences = [V::splat(0); HALF];
        for i in 0..HALF {
            let (a, b) = (x[i], x[2 * HALF - 1 - i]);
            differences[i] = a.sub(b);
            x[i] = a.add(b);
        }
        let mut couples = [differences[0].couple(differences[1]); QUARTER];
        for p in 1..QUARTER {
            couples[p] = differences[2 * p].couple(differences[2 * p + 1]);
        }
        for j in 0..HALF {
            let mut sum = (round, round);
            for p in 0..QUARTER {
                sum = twin_add::<V>(sum, V::multiply(couples[p], V::pair(&table[j][p])));
            }
            out[step * (2 * j + 1)] = V::narrow(V::long_shift_right_by(sum.0, shift), V::long_shift_right_by(sum.1, shift));
        }
    }
}

/// N 점 정 DCT. 합이 i16 을 넘지 않게 입력의 크기를 부르는 쪽이 맞춘다.
#[inline(always)]
unsafe fn forward_points<V: Lanes, const N: usize>(mut x: [V; N], shift: u32) -> [V; N] {
    unsafe {
        let folds = folds_of(N);
        let round = V::long_splat(1 << (shift - 1));
        let mut out = [V::splat(0); N];
        if N >= 32 {
            forward_level::<V, N, 16, 8>(&folds.forward32, &mut x, round, shift, &mut out);
        }
        if N >= 16 {
            forward_level::<V, N, 8, 4>(&folds.forward16, &mut x, round, shift, &mut out);
        }
        if N >= 8 {
            forward_level::<V, N, 4, 2>(&folds.forward8, &mut x, round, shift, &mut out);
        }
        forward_level::<V, N, 2, 1>(&folds.forward4, &mut x, round, shift, &mut out);
        let ends = x[0].couple(x[1]);
        for i in 0..2 {
            let sum = twin_add::<V>((round, round), V::multiply(ends, V::pair(&folds.ends[i])));
            out[i * N / 2] = V::narrow(V::long_shift_right_by(sum.0, shift), V::long_shift_right_by(sum.1, shift));
        }
        out
    }
}

#[inline(always)]
unsafe fn forward_square<V: Lanes, const N: usize>(from: *const i16, stride: usize, first: u32, second: u32, to: *mut i16) {
    unsafe {
        let mut middle = std::mem::MaybeUninit::<[i16; 1024]>::uninit();
        let half = middle.as_mut_ptr() as *mut i16;
        for at in (0..N).step_by(V::WORDS) {
            let mut rows = [V::splat(0); N];
            for y in 0..N {
                rows[y] = V::load(from.add(y * stride + at));
            }
            let rows = forward_points::<V, N>(rows, first);
            for v in 0..N {
                rows[v].store(half.add(v * N + at));
            }
        }
        for at in (0..N).step_by(V::WORDS) {
            let mut input = [V::splat(0); N];
            for x in (0..N).step_by(8) {
                let rows = std::array::from_fn(|r| V::load_groups(half.add((at + r) * N + x), 8 * N));
                input[x..x + 8].copy_from_slice(&V::transpose8(rows));
            }
            let out = forward_points::<V, N>(input, second);
            for u in 0..N {
                out[u].store(to.add(u * N + at));
            }
        }
    }
}

#[inline(always)]
unsafe fn forward_transform_body<I: Isa>(residual: &[i16], stride: usize, size_log2: usize, magnitude_bits: u32, coefficients: &mut [i16]) {
    let n = 1 << size_log2;
    assert!(stride >= n && residual.len() >= (n - 1) * stride + n && coefficients.len() >= n * n);
    // 둘째 단계에서 n 개의 합이 i16 을 넘지 않는 가장 촘촘한 눈금: |잔차| < 2^b 이면 첫 단계의 출력은 √n · 2^(b + a) 아래다
    let finer = (15 - magnitude_bits as i32 - (3 * size_log2 as i32 + 1) / 2).min(5);
    let (first, second) = ((12 - finer) as u32, (12 + finer) as u32);
    let (from, to) = (residual.as_ptr(), coefficients.as_mut_ptr());
    // SAFETY: 읽고 쓰는 자리는 위에서 확인한 n × n 안이다
    unsafe {
        match size_log2 {
            2 => {
                let rows: [I::Narrow; 4] = std::array::from_fn(|r| I::Narrow::load_half(from.add(stride * r)));
                let rows = forward_points::<I::Narrow, 4>(transpose4(forward_points::<I::Narrow, 4>(rows, first)), second);
                for (u, row) in rows.into_iter().enumerate() {
                    row.store_half(to.add(4 * u));
                }
            }
            3 => {
                let rows: [I::Narrow; 8] = std::array::from_fn(|r| I::Narrow::load(from.add(stride * r)));
                let rows = forward_points::<I::Narrow, 8>(I::Narrow::transpose8(forward_points::<I::Narrow, 8>(rows, first)), second);
                for (u, row) in rows.into_iter().enumerate() {
                    row.store(to.add(8 * u));
                }
            }
            4 => forward_square::<I::Wide, 16>(from, stride, first, second, to),
            _ => forward_square::<I::Wide, 32>(from, stride, first, second, to),
        }
    }
}
large_block_kernel! {
    /// 정 DCT(부호기만 쓴다). 출력은 `inverse_transform` 이 받는 꼴(줄 = 가로 주파수)이다. |잔차| < 2^`magnitude_bits` 여야 한다.
    fn forward_transform(residual: &[i16], stride: usize, size_log2: usize, magnitude_bits: u32, coefficients: &mut [i16]) = forward_transform_body;
}

// ---------------------------------------------------------------- 양자화

/// 평면 하나의 양자화 눈금: 수준값 = ⌊|c| / Δ + 데드존⌋.
#[derive(Clone, Copy)]
pub(crate) struct Quantizer {
    /// Δ 의 역수: 2^(16 + shift) · 16 / step 을 [2^15, 2^16) 에 맞춘 것
    reciprocal: u16,
    shift: u32,
    /// 화면간 · 화면내의 반올림 몫(Δ/6 · Δ/3, ×4 화소)
    pub(crate) rounding: [i16; 2],
    /// Δ(×4 화소, 1/16 단위)
    pub(crate) step: u16,
}

impl Quantizer {
    /// `step` 은 32(Δ = 2) 이상이다 — 간격 표의 하한이 지킨다.
    pub(crate) fn new(step: u16) -> Quantizer {
        debug_assert!(step >= 32);
        let wide = (16u64 << 40) / step as u64;
        // wide = 2^40 · 16 / step. 위 16비트만 남긴다
        let bits = 64 - wide.leading_zeros();
        let reciprocal = (wide >> (bits - 16)) as u16;
        // 역수 = reciprocal · 2^(bits - 16 - 40), 곱의 위 16비트를 쓰므로 밀기는 40 - bits
        Quantizer { reciprocal, shift: 40 - bits, rounding: [(step / 96) as i16, (step / 48) as i16], step }
    }

    /// 되돌리기: (크기 + 1/8) · Δ 를 ×4 화소로 반올림하고 i16 으로 자른 뒤 부호를 붙인다(수준값은 14비트라 곱이 u32 안이다).
    #[inline(always)]
    pub(crate) fn restore(&self, level: i32) -> i16 {
        let magnitude = ((level.unsigned_abs() * self.step as u32 + self.step as u32 / 8 + 8) >> 4).min(i16::MAX as u32) as i16;
        if level < 0 { -magnitude } else { magnitude }
    }
}

#[inline(always)]
unsafe fn quantize_body<I: Isa>(coefficients: &[i16], n: usize, quantizer: &Quantizer, rounding: i16, ranks: &[u16], by_rank: &mut [i16; 1024], filled: &mut [u64; 16]) -> usize {
    let count = n * n;
    assert!(coefficients.len() >= count && ranks.len() >= count && count % 16 == 0 && count <= 1024);
    let mut found = 0;
    // SAFETY: 벡터 하나씩 count 칸 안을 읽는다
    unsafe {
        let (rounding, reciprocal) = (I::Wide::splat(rounding), I::Wide::splat(quantizer.reciprocal as i16));
        for at in (0..count).step_by(I::Wide::WORDS) {
            let c = I::Wide::load(coefficients.as_ptr().add(at));
            let levels = c.abs().add(rounding).multiply_high(reciprocal).shift_right_unsigned(quantizer.shift);
            let mut mask = levels.nonzero();
            if mask == 0 {
                continue;
            }
            let sign = c.shift_right::<15>();
            let mut signed = [0i16; 16];
            levels.xor(sign).sub(sign).store(signed.as_mut_ptr());
            found += mask.count_ones() as usize;
            while mask != 0 {
                let k = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let rank = ranks[at + k] as usize & 1023;
                filled[rank / 64] |= 1 << (rank % 64);
                by_rank[rank] = signed[k];
            }
        }
    }
    found
}
large_block_kernel! {
    /// n×n 계수를 양자화해 0 아닌 수준값만 스캔 순번 자리에 적는다(`filled` 는 그 순번의 비트 지도, 비워서 넘긴다). 돌려주는 값은 0 아닌 수준값의 수.
    fn quantize(coefficients: &[i16], n: usize, quantizer: &Quantizer, rounding: i16, ranks: &[u16], by_rank: &mut [i16; 1024], filled: &mut [u64; 16]) -> usize = quantize_body;
}

// ---------------------------------------------------------------- 잔차

#[inline(always)]
unsafe fn subtract_body<I: Isa>(source: &[i16], source_stride: usize, prediction: &[i16], prediction_stride: usize, n: usize, residual: &mut [i16], residual_stride: usize) -> (u32, u32) {
    assert!(n % 8 == 0 && n <= 64);
    let last = n - 1;
    assert!(source.len() >= last * source_stride + n && prediction.len() >= last * prediction_stride + n && residual.len() >= last * residual_stride + n);
    #[inline(always)]
    unsafe fn run<V: Lanes>(s: *const i16, ss: usize, p: *const i16, ps: usize, n: usize, r: *mut i16, rs: usize) -> (u32, u32) {
        unsafe {
            let (mut energy, mut peak) = (V::long_splat(0), V::splat(0));
            for y in 0..n {
                for x in (0..n).step_by(V::WORDS) {
                    let d = V::load(s.add(y * ss + x)).sub(V::load(p.add(y * ps + x)));
                    d.store(r.add(y * rs + x));
                    energy = V::long_add(energy, d.dot(d));
                    peak = peak.max(d.abs());
                }
            }
            let mut lanes = [0i16; 16];
            peak.store(lanes.as_mut_ptr());
            let sums = V::long_sums(energy);
            // 64×64 의 합도 4096 · 1023² < 2^32 라 부호 없이 읽으면 맞다
            ((sums[0] as u32).wrapping_add(sums[1] as u32), 16 - lanes.iter().fold(0u16, |a, &v| a | v as u16).leading_zeros())
        }
    }
    // SAFETY: 줄마다 n 칸이 위에서 확인한 길이 안이다
    unsafe {
        let (s, p, r) = (source.as_ptr(), prediction.as_ptr(), residual.as_mut_ptr());
        if n % I::Wide::WORDS == 0 {
            run::<I::Wide>(s, source_stride, p, prediction_stride, n, r, residual_stride)
        } else {
            run::<I::Narrow>(s, source_stride, p, prediction_stride, n, r, residual_stride)
        }
    }
}
large_block_kernel! {
    /// 잔차 = 원본 - 예측(n×n, n 은 8 의 배수). (제곱합, 크기의 비트 수) — |잔차| < 2^비트 수.
    fn subtract(source: &[i16], source_stride: usize, prediction: &[i16], prediction_stride: usize, n: usize, residual: &mut [i16], residual_stride: usize) -> (u32, u32) = subtract_body;
}

#[inline(always)]
unsafe fn squared_error_body<I: Isa>(a: &[i16], a_stride: usize, b: &[i16], b_stride: usize, width: usize, height: usize) -> u32 {
    assert!(width % 8 == 0 && width * height <= 4096 && a.len() >= (height - 1) * a_stride + width && b.len() >= (height - 1) * b_stride + width);
    #[inline(always)]
    unsafe fn run<V: Lanes>(a: *const i16, sa: usize, b: *const i16, sb: usize, width: usize, height: usize) -> u32 {
        unsafe {
            let mut energy = V::long_splat(0);
            for y in 0..height {
                for x in (0..width).step_by(V::WORDS) {
                    let d = V::load(a.add(y * sa + x)).sub(V::load(b.add(y * sb + x)));
                    energy = V::long_add(energy, d.dot(d));
                }
            }
            let sums = V::long_sums(energy);
            (sums[0] as u32).wrapping_add(sums[1] as u32)
        }
    }
    // SAFETY: 줄마다 width 칸이 위에서 확인한 길이 안이다
    unsafe {
        if width % I::Wide::WORDS == 0 {
            run::<I::Wide>(a.as_ptr(), a_stride, b.as_ptr(), b_stride, width, height)
        } else {
            run::<I::Narrow>(a.as_ptr(), a_stride, b.as_ptr(), b_stride, width, height)
        }
    }
}
large_block_kernel! {
    /// ×4 화소 두 블록의 제곱 오차 합(화소 4096 개까지).
    fn squared_error(a: &[i16], a_stride: usize, b: &[i16], b_stride: usize, width: usize, height: usize) -> u32 = squared_error_body;
}

#[inline(always)]
unsafe fn halve_residual_body<I: Isa>(residual: &[i16], stride: usize, n: usize, halved: &mut [i16]) -> (u32, u32) {
    let half = n / 2;
    assert!(n % 8 == 0 && residual.len() >= (n - 1) * stride + n && halved.len() >= half * half);
    // SAFETY: 줄마다 n 칸을 읽고 n/2 칸을 적는다. 여덟 칸씩 읽어 네 칸을 낸다
    unsafe {
        type V<I> = <I as Isa>::Narrow;
        let ones = V::<I>::splat(1);
        let two = V::<I>::long_splat(2);
        let (mut energy, mut peak) = (V::<I>::long_splat(0), V::<I>::splat(0));
        for y in 0..half {
            let (a, b) = (residual.as_ptr().add(2 * y * stride), residual.as_ptr().add((2 * y + 1) * stride));
            for x in (0..n).step_by(8) {
                let sum = V::<I>::load(a.add(x)).add(V::<I>::load(b.add(x)));
                let mean = V::<I>::long_shift_right::<2>(V::<I>::long_add(sum.dot(ones), two));
                let mean = V::<I>::narrow(mean, V::<I>::long_splat(0));
                mean.store_half(halved.as_mut_ptr().add(y * half + x / 2));
                energy = V::<I>::long_add(energy, mean.dot(mean));
                peak = peak.max(mean.abs());
            }
        }
        let mut lanes = [0i16; 16];
        peak.store(lanes.as_mut_ptr());
        let sums = V::<I>::long_sums(energy);
        (sums[0] as u32, 16 - lanes.iter().fold(0u16, |a, &v| a | v as u16).leading_zeros())
    }
}
large_block_kernel! {
    /// 색 잔차 n×n 을 2×2 평균으로 줄인다(반올림). (제곱합, 크기의 비트 수).
    fn halve_residual(residual: &[i16], stride: usize, n: usize, halved: &mut [i16]) -> (u32, u32) = halve_residual_body;
}

#[inline(always)]
unsafe fn add_residual_body<I: Isa>(residual: &[i16], n: usize, plane: &mut [i16], stride: usize) {
    assert!(n >= 4 && residual.len() >= n * n && plane.len() >= (n - 1) * stride + n);
    // SAFETY: 줄마다 n 칸이 위에서 확인한 길이 안이다
    unsafe {
        #[inline(always)]
        unsafe fn run<V: Lanes>(residual: *const i16, n: usize, plane: *mut i16, stride: usize) {
            unsafe {
                let (low, high) = (V::splat(0), V::splat(SAMPLE_MAX));
                for y in 0..n {
                    for x in (0..n).step_by(V::WORDS) {
                        let to = plane.add(y * stride + x);
                        V::load(to).add(V::load(residual.add(y * n + x))).max(low).min(high).store(to);
                    }
                }
            }
        }
        if n == 4 {
            let (low, high) = (I::Narrow::splat(0), I::Narrow::splat(SAMPLE_MAX));
            for y in 0..4 {
                let to = plane.as_mut_ptr().add(y * stride);
                I::Narrow::load_half(to).add(I::Narrow::load_half(residual.as_ptr().add(4 * y))).max(low).min(high).store_half(to);
            }
        } else if n % I::Wide::WORDS == 0 {
            run::<I::Wide>(residual.as_ptr(), n, plane.as_mut_ptr(), stride);
        } else {
            run::<I::Narrow>(residual.as_ptr(), n, plane.as_mut_ptr(), stride);
        }
    }
}
large_block_kernel! {
    /// 예측이 든 자리에 n×n 잔차를 더하고 0 ..= `SAMPLE_MAX` 로 자른다.
    fn add_residual(residual: &[i16], n: usize, plane: &mut [i16], stride: usize) = add_residual_body;
}

#[inline(always)]
unsafe fn add_doubled_residual_body<I: Isa>(residual: &[i16], n: usize, plane: &mut [i16], stride: usize) {
    assert!(n >= 4 && residual.len() >= n * n && plane.len() >= (2 * n - 1) * stride + 2 * n);
    // SAFETY: 줄마다 2n 칸이 위에서 확인한 길이 안이다
    unsafe {
        let (low, high) = (I::Narrow::splat(0), I::Narrow::splat(SAMPLE_MAX));
        for y in 0..n {
            for x in (0..n).step_by(4) {
                let half = I::Narrow::load_half(residual.as_ptr().add(y * n + x));
                let doubled = half.interleave16(half).0;
                for row in 0..2 {
                    let to = plane.as_mut_ptr().add((2 * y + row) * stride + 2 * x);
                    I::Narrow::load(to).add(doubled).max(low).min(high).store(to);
                }
            }
        }
    }
}
large_block_kernel! {
    /// 반 해상도 색 잔차 n×n 을 2×2 되풀이로 올려 2n×2n 예측에 더하고 자른다.
    fn add_doubled_residual(residual: &[i16], n: usize, plane: &mut [i16], stride: usize) = add_doubled_residual_body;
}

// ---------------------------------------------------------------- 보간

#[inline(always)]
unsafe fn half_pel<V: Lanes>(at: impl Fn(isize) -> V) -> V {
    unsafe {
        // 대칭이라 마주 보는 둘을 먼저 더한다(2046 까지라 i16 안이다)
        let sums = |i: isize| at(i).add(at(7 - i));
        let outer = V::multiply(sums(0).couple(sums(1)), V::pair(&[HALF_PEL_TAPS[0], HALF_PEL_TAPS[1]]));
        let inner = V::multiply(sums(2).couple(sums(3)), V::pair(&[HALF_PEL_TAPS[2], HALF_PEL_TAPS[3]]));
        let round = V::long_splat(128);
        let sum = twin_add::<V>(twin_add::<V>(outer, inner), (round, round));
        V::narrow(V::long_shift_right::<8>(sum.0), V::long_shift_right::<8>(sum.1)).max(V::splat(0)).min(V::splat(SAMPLE_MAX))
    }
}

/// 한 방향의 1/4 자리 하나. 반화소는 필터로 만들어 화소 정밀도로 끝내고, 1/4 · 3/4 은 가까운 정수 자리와 만든 반화소의 평균이다.
#[inline(always)]
unsafe fn along<V: Lanes>(phase: usize, at: impl Fn(isize) -> V) -> V {
    unsafe {
        match phase {
            0 => at(3),
            1 => half_pel(&at).average(at(3)),
            2 => half_pel(&at),
            _ => half_pel(&at).average(at(4)),
        }
    }
}

#[inline(always)]
unsafe fn interpolate_body<I: Isa>(plane: &[i16], at: usize, stride: usize, phase: [usize; 2], width: usize, height: usize, out: &mut [i16], out_stride: usize) {
    const TALL: usize = 64 + 7;
    assert!(width % 8 == 0 && width <= 64 && (1..=64).contains(&height) && out.len() >= (height - 1) * out_stride + width);
    assert!(at >= 3 * stride + 3 && at + (height + 3) * stride + width + 4 <= plane.len() && phase[0] < 4 && phase[1] < 4);
    #[inline(always)]
    unsafe fn run<V: Lanes>(from: *const i16, stride: usize, phase: [usize; 2], width: usize, height: usize, out: *mut i16, out_stride: usize) {
        unsafe {
            if phase[1] == 0 {
                for y in 0..height {
                    for x in (0..width).step_by(V::WORDS) {
                        let p = from.add(y * stride + x);
                        along(phase[0], |i| V::load(p.offset(i - 3))).store(out.add(y * out_stride + x));
                    }
                }
                return;
            }
            // 가로를 먼저 화소 정밀도로 끝낸 줄들에 세로를 건다
            let mut rows = std::mem::MaybeUninit::<[i16; TALL * 64]>::uninit();
            let rows = rows.as_mut_ptr() as *mut i16;
            let (middle, middle_stride) = if phase[0] == 0 {
                (from.sub(3 * stride), stride)
            } else {
                for y in 0..height + 7 {
                    for x in (0..width).step_by(V::WORDS) {
                        let p = from.offset((y as isize - 3) * stride as isize + x as isize);
                        along(phase[0], |i| V::load(p.offset(i - 3))).store(rows.add(y * 64 + x));
                    }
                }
                (rows as *const i16, 64)
            };
            for y in 0..height {
                for x in (0..width).step_by(V::WORDS) {
                    let p = middle.add(y * middle_stride + x);
                    along(phase[1], |i| V::load(p.offset(i * middle_stride as isize))).store(out.add(y * out_stride + x));
                }
            }
        }
    }
    // SAFETY: 읽는 자리(왼쪽 · 위 3, 오른쪽 · 아래 4 까지)와 쓰는 자리를 위에서 확인했다
    unsafe {
        let from = plane.as_ptr().add(at);
        if width % I::Wide::WORDS == 0 {
            run::<I::Wide>(from, stride, phase, width, height, out.as_mut_ptr(), out_stride);
        } else {
            run::<I::Narrow>(from, stride, phase, width, height, out.as_mut_ptr(), out_stride);
        }
    }
}
large_block_kernel! {
    /// `plane[at]` 에서 (가로, 세로) 1/4 화소 `phase` 만큼 떨어진 width×height 블록. 가로를 화소 정밀도로 끝낸 뒤 세로를 건다.
    fn interpolate(plane: &[i16], at: usize, stride: usize, phase: [usize; 2], width: usize, height: usize, out: &mut [i16], out_stride: usize) = interpolate_body;
}

#[inline(always)]
unsafe fn interpolate_linear_body<I: Isa>(plane: &[i16], at: usize, stride: usize, phase: [usize; 2], width: usize, height: usize, out: &mut [i16], out_stride: usize) {
    assert!(width % 8 == 0 && width <= 64 && (1..=64).contains(&height) && out.len() >= (height - 1) * out_stride + width);
    assert!(at + height * stride + width + 1 <= plane.len() && phase[0] < 4 && phase[1] < 4);
    #[inline(always)]
    unsafe fn run<V: Lanes>(from: *const i16, stride: usize, phase: [usize; 2], width: usize, height: usize, out: *mut i16, out_stride: usize) {
        unsafe {
            let [right, below] = phase.map(|phase| V::splat(phase as i16));
            let [left, above] = phase.map(|phase| V::splat(4 - phase as i16));
            for x in (0..width).step_by(V::WORDS) {
                let line = |y: usize| {
                    let p = from.add(y * stride + x);
                    if phase[0] == 0 { V::load(p).multiply_low(left) } else { V::load(p).multiply_low(left).add(V::load(p.add(1)).multiply_low(right)) }
                };
                let mut top = line(0);
                for y in 0..height {
                    let value = if phase[1] == 0 {
                        let value = top.multiply_low(above);
                        if y + 1 < height { top = line(y + 1); }
                        value
                    } else {
                        let bottom = line(y + 1);
                        let value = top.multiply_low(above).add(bottom.multiply_low(below));
                        top = bottom;
                        value
                    };
                    value.add(V::splat(8)).shift_right::<4>().store(out.add(y * out_stride + x));
                }
            }
        }
    }
    // SAFETY: 읽는 자리(오른쪽 · 아래 1 까지)와 쓰는 자리를 위에서 확인했다
    unsafe {
        let from = plane.as_ptr().add(at);
        if width % I::Wide::WORDS == 0 {
            run::<I::Wide>(from, stride, phase, width, height, out.as_mut_ptr(), out_stride);
        } else {
            run::<I::Narrow>(from, stride, phase, width, height, out.as_mut_ptr(), out_stride);
        }
    }
}
large_block_kernel! {
    /// `interpolate` 의 쌍선형 판(색 평면): 이웃한 네 화소의 무게 평균을 마지막에 한 번 반올림한다(MPEG-1 1993 의 반화소 평균을 1/4 자리로).
    fn interpolate_linear(plane: &[i16], at: usize, stride: usize, phase: [usize; 2], width: usize, height: usize, out: &mut [i16], out_stride: usize) = interpolate_linear_body;
}

#[inline(always)]
unsafe fn average_blocks_body<I: Isa>(a: &mut [i16], b: &[i16], count: usize) {
    assert!(count % 16 == 0 && a.len() >= count && b.len() >= count);
    // SAFETY: count 칸 안이다
    unsafe {
        for at in (0..count).step_by(I::Wide::WORDS) {
            let to = a.as_mut_ptr().add(at);
            I::Wide::load(to).average(I::Wide::load(b.as_ptr().add(at))).store(to);
        }
    }
}
large_block_kernel! {
    /// 두 예측의 반반 평균 (a + b + 1) >> 1. 두 입력은 저마다 반올림과 자르기까지 끝난 화소 정밀도여야 한다 — 비트를 남긴 중간값을 넣지 않는다.
    fn average_blocks(a: &mut [i16], b: &[i16], count: usize) = average_blocks_body;
}

#[inline(always)]
unsafe fn scale_block_body<I: Isa>(block: &mut [i16], count: usize, scale: i16, add: i16) {
    assert!(count % 16 == 0 && block.len() >= count);
    // SAFETY: count 칸 안이다
    unsafe {
        let ones = I::Wide::splat(1);
        let by = I::Wide::pair(&[scale, add]);
        let (low, high) = (I::Wide::splat(0), I::Wide::splat(SAMPLE_MAX));
        for at in (0..count).step_by(I::Wide::WORDS) {
            let to = block.as_mut_ptr().add(at);
            let (a, b) = I::Wide::multiply(I::Wide::load(to).couple(ones), by);
            I::Wide::narrow(I::Wide::long_shift_right::<6>(a), I::Wide::long_shift_right::<6>(b)).max(low).min(high).store(to);
        }
    }
}
large_block_kernel! {
    /// 밝기 보상: (화소 · scale + add) >> 6 을 0 ..= `SAMPLE_MAX` 로 자른다.
    fn scale_block(block: &mut [i16], count: usize, scale: i16, add: i16) = scale_block_body;
}

// ---------------------------------------------------------------- 거르기

/// cos(kπ / 16) 의 2^15 배.
const COSINES: [i16; 8] = [0, 32138, 30274, 27246, 23170, 18205, 12540, 6393];

/// (a · cos + b · sin, a · sin − b · cos). `by` 는 `COSINES` 의 번호 둘이다.
#[inline(always)]
unsafe fn turn<V: Lanes>(a: V, b: V, by: [usize; 2]) -> (V, V) {
    unsafe {
        let [cos, sin] = by.map(|k| V::splat(COSINES[k]));
        (a.multiply_rounded(cos).add_saturated(b.multiply_rounded(sin)), a.multiply_rounded(sin).sub_saturated(b.multiply_rounded(cos)))
    }
}

/// 8점 DCT. 주파수 0 · 1 · 4 · 7 은 정규 직교의 2√2 배, 2 · 3 · 5 · 6 은 2 배로 낸다 — 그러면 곱셈이 회전 셋에만 남는다
/// (홀수 쪽을 회전 둘과 나비로 나누는 꼴은 Loeffler · Ligtenberg · Moschytz 1989). −512 ..= 511 을 두 번 거쳐도 i16 안이다.
#[inline(always)]
unsafe fn filter_forward<V: Lanes>(x: [V; 8]) -> [V; 8] {
    unsafe {
        let s: [V; 4] = std::array::from_fn(|i| x[i].add(x[7 - i]));
        let t: [V; 4] = std::array::from_fn(|i| x[i].sub(x[7 - i]));
        let (a, b) = (s[0].add(s[3]), s[1].add(s[2]));
        let (y2, y6) = turn(s[0].sub(s[3]), s[1].sub(s[2]), [2, 6]);
        let (q, p) = turn(t[0], t[3], [5, 3]);
        let (u, r) = turn(t[1], t[2], [7, 1]);
        let (m, n) = (p.add(u), q.add(r));
        [a.add(b), m.add(n), y2, p.sub(u), a.sub(b), q.sub(r), y6, m.sub(n)]
    }
}

/// `filter_forward` 를 되돌린다(전치). 2 배로 낸 주파수를 두 배로 넣어, 두 번 거치면 어느 주파수든 여덟 배다. 큰 간격에서 외딴 점을 통째로 지우면
/// i16 을 넘을 수 있어 포화로 더한다 — 더하는 차례가 정해져 있으니 어느 구현이든 값이 같다.
#[inline(always)]
unsafe fn filter_inverse<V: Lanes>(z: [V; 8]) -> [V; 8] {
    unsafe {
        let both = |x: V, y: V| (x.add_saturated(y), x.sub_saturated(y));
        let twice = |k: usize| z[k].add_saturated(z[k]);
        let ((a, b), (m, n)) = (both(z[0], z[4]), both(z[1], z[7]));
        let (c, d) = turn(twice(2), twice(6), [2, 6]);
        let ((p, u), (q, r)) = (both(m, twice(3)), both(n, twice(5)));
        let (t0, t3) = turn(q, p, [5, 3]);
        let (t1, t2) = turn(u, r, [7, 1]);
        let ((s0, s3), (s1, s2)) = (both(a, c), both(b, d));
        let ((x0, x7), (x1, x6), (x2, x5), (x3, x4)) = (both(s0, t0), both(s1, t1), both(s2, t2), both(s3, t3));
        [x0, x1, x2, x3, x4, x5, x6, x7]
    }
}

/// 거르기 칸 한 변과, 옮긴 8×8 블록이 넘쳐 닿는 칸까지의 한 변.
pub(crate) const FILTER_CELL: usize = 32;
const FILTER_SPAN: usize = FILTER_CELL + 16;
/// 옮긴 격자의 자리(밝기 · 색): 세로로 옮긴 만큼마다 가로로 옮긴 만큼들. 색은 둘만 본다 — 셈하는 값이 넷 가운데 하나로 줄고 크기는 1% 안에서 는다.
const FILTER_SHIFTS: [&[(usize, &[usize])]; 2] = [&[(1, &[2, 6]), (3, &[3, 7]), (5, &[0, 4]), (7, &[1, 5])], &[(2, &[3]), (6, &[7])]];

/// 문턱 `limits` 는 정규 직교 계수의 여덟 배 눈금(×4 화소)이다. 정방향 변환은 한 번만 하고 문턱마다 따로 지운다. `blocks`(칸 안 줄 · 4 + 칸)를 덮는
/// 네모만 셈한다 — `out` 의 나머지 칸은 뜻이 없다.
///
/// 남길 것을 되돌리지 않고 **지울 것**(크기가 문턱 이하인 계수)을 되돌려 원래 화소에서 뺀다: 지울 것이 없으면 화소가 그대로다. 지울 것의 합은 포화로
/// 더하므로 한 화소에서 지우는 폭은 511(×4 화소)에서 막힌다.
/// 세로 변환은 같은 줄을 쓰는 자리들이 나눠 쓴다.
#[inline(always)]
unsafe fn filter_limits<I: Isa, const N: usize>(chroma: bool, plane: &[i16], at: usize, stride: usize, limits: [i16; N], blocks: u16, out: [&mut [i16; FILTER_CELL * FILTER_CELL]; N]) {
    // 칸의 왼쪽 · 위로 8 줄, 오른쪽 · 아래로 8 줄까지 읽는다
    assert!(at >= 8 * stride + 8 && at + (FILTER_CELL + 7) * stride + FILTER_CELL + 8 <= plane.len());
    let touched = |mask: u16| (0..4).filter(move |k| blocks & mask << k * if mask == 15 { 4 } else { 1 } != 0);
    let (Some(top), Some(left)) = (touched(15).next(), touched(0x1111).next()) else { return };
    let (bottom, right) = (touched(15).next_back().unwrap_or(top) + 1, touched(0x1111).next_back().unwrap_or(left) + 1);
    // SAFETY: 읽는 자리는 위에서 확인했고, 벡터 배열의 자리(FILTER_SPAN)와 합의 자리(위아래로 네 줄씩 남는다)는 아래의 고정된 범위 안이다
    unsafe {
        let from = plane.as_ptr().add(at);
        // 문턱보다 1 큰 값. 두 방향의 배율이 자리마다 달라(2√2 · 2) 셋으로 나뉜다. DC 는 지우지 않는다: 어떤 크기보다도 크지 않은 값
        let limits = limits.map(|limit| {
            let [whole, root, half] = [limit, ((limit as i32 * COSINES[4] as i32 + (1 << 14)) >> 15) as i16, limit >> 1].map(|limit| limit + 1);
            let lanes = |first: i16, large: i16, small: i16| {
                let one = [first, large, small, small, large, small, small, large];
                let two: [i16; 16] = std::array::from_fn(|k| one[k % 8]);
                I::Wide::load(two.as_ptr())
            };
            let (dc, large, small) = (lanes(i16::MIN, whole, root), lanes(whole, whole, root), lanes(root, root, half));
            [dc, large, small, small, large, small, small, large]
        });
        let mut sums = [[0i16; FILTER_CELL * FILTER_SPAN]; N];
        for &(down, across) in FILTER_SHIFTS[chroma as usize] {
            let moved = usize::from(down > 0);
            // 네모에 걸치는 블록 줄의 수. 옮겼으면 위로 하나 더 걸친다
            let (rows, mut row) = (bottom - top + moved, 0);
            while row < rows {
                // 묶음이 둘이면 이웃한 두 블록 줄을 한꺼번에 — 짝이 없는 마지막 줄은 제 자리를 두 번 읽고 한 번만 더한다
                let paired = I::Wide::GROUPS == 2 && row + 1 < rows;
                // 합의 줄 번호(칸의 첫 줄이 8)
                let y = 8 * (top + row) + if moved == 0 { 8 } else { down };
                let lines = from.offset((y as isize - 8) * stride as isize - 8);
                // 세로로 바꾼 것을 칸(열)마다 한 벡터로 세워 둔다
                let mut columns = [I::Wide::splat(0); FILTER_SPAN];
                for x in (8 * left..8 * right + 16).step_by(8) {
                    let samples = std::array::from_fn(|r| I::Wide::load_groups(lines.add(r * stride + x), if paired { 8 * stride } else { 0 }).sub(I::Wide::splat(512)));
                    columns[x..x + 8].copy_from_slice(&I::Wide::transpose8(filter_forward(samples)));
                }
                let mut removed = [[I::Wide::splat(0); FILTER_SPAN]; N];
                for &shift in across {
                    let first = 8 * left + if shift == 0 { 8 } else { shift };
                    for x in (first..8 * right + 8).step_by(8) {
                        let c = filter_forward(std::array::from_fn(|k| columns[x + k]));
                        for (limits, removed) in limits.iter().zip(&mut removed) {
                            let back = filter_inverse(std::array::from_fn(|k| c[k].and(limits[k].greater(c[k].abs()))));
                            for (to, value) in removed[x..x + 8].iter_mut().zip(back) {
                                *to = to.add_saturated(value);
                            }
                        }
                    }
                }
                for (removed, sums) in removed.iter().zip(&mut sums) {
                    for x in (8 * left..8 * right).step_by(8) {
                        let spectrum = std::array::from_fn(|k| removed[8 + x + k].add_saturated(I::Wide::splat(4)).shift_right::<3>());
                        for (r, value) in filter_inverse(I::Wide::transpose8(spectrum)).into_iter().enumerate() {
                            let to = sums.as_mut_ptr().add((y + r) * FILTER_CELL + x);
                            if I::Wide::GROUPS == 1 || paired {
                                I::Wide::load_groups(to, 8 * FILTER_CELL).add_saturated(value).store_groups(to, 8 * FILTER_CELL);
                            } else {
                                let mut lanes = [0i16; 16];
                                value.store(lanes.as_mut_ptr());
                                I::Narrow::load(to).add_saturated(I::Narrow::load(lanes.as_ptr())).store(to);
                            }
                        }
                    }
                }
                row += if paired { 2 } else { 1 };
            }
        }
        let (low, high, round) = (I::Wide::splat(0), I::Wide::splat(SAMPLE_MAX), I::Wide::splat(if chroma { 8 } else { 32 }));
        for (sums, out) in sums.iter().zip(out) {
            for y in 8 * top..8 * bottom {
                for x in (0..FILTER_CELL).step_by(I::Wide::WORDS) {
                    let removed = I::Wide::load(sums.as_ptr().add((y + 8) * FILTER_CELL + x)).add_saturated(round);
                    // 합은 한 자리마다 여덟 배다
                    let removed = if chroma { removed.shift_right::<4>() } else { removed.shift_right::<6>() };
                    I::Wide::load(from.add(y * stride + x)).sub(removed).max(low).min(high).store(out.as_mut_ptr().add(y * FILTER_CELL + x));
                }
            }
        }
    }
}
#[inline(always)]
unsafe fn filter_cell_body<I: Isa>(chroma: bool, plane: &[i16], at: usize, stride: usize, limit: i16, blocks: u16, out: &mut [i16; FILTER_CELL * FILTER_CELL]) {
    // SAFETY: 부른 쪽이 그 명령 집합을 확인했다
    unsafe { filter_limits::<I, 1>(chroma, plane, at, stride, [limit], blocks, [out]) }
}
large_block_kernel! {
    /// 32×32 칸 하나의 고리 안 거르기(Nosratinia 2001 · Guleryuz 2005 의 옮긴 변환): 옮긴 자리마다 8×8 DCT 로 바꿔 크기가 `limit` 을 넘지 않는 계수를
    /// 지우고 되돌린 뒤, 그 결과들을 고르게 평균한다. DC 는 지우지 않는다. 둘레 8 줄까지 읽는다. `blocks` 의 8×8 만 채운다.
    fn filter_cell(chroma: bool, plane: &[i16], at: usize, stride: usize, limit: i16, blocks: u16, out: &mut [i16; FILTER_CELL * FILTER_CELL]) = filter_cell_body;
}
#[inline(always)]
unsafe fn filter_cell_strengths_body<I: Isa>(chroma: bool, plane: &[i16], at: usize, stride: usize, limits: &[i16; 7], blocks: u16, out: &mut [[i16; FILTER_CELL * FILTER_CELL]; 7]) {
    // SAFETY: 부른 쪽이 그 명령 집합을 확인했다
    unsafe { filter_limits::<I, 7>(chroma, plane, at, stride, *limits, blocks, out.each_mut()) }
}
large_block_kernel! {
    /// 같은 칸을 문턱 일곱으로 한꺼번에 거른다(부호기가 세기를 고를 때). 하나하나는 `filter_cell` 과 같다.
    fn filter_cell_strengths(chroma: bool, plane: &[i16], at: usize, stride: usize, limits: &[i16; 7], blocks: u16, out: &mut [[i16; FILTER_CELL * FILTER_CELL]; 7]) = filter_cell_strengths_body;
}

// ---------------------------------------------------------------- 부호기의 탐색(8비트)

#[inline(always)]
unsafe fn narrow_plane_body<I: Isa>(from: &[i16], to: &mut [u8]) {
    let count = from.len();
    assert!(to.len() == count && count % 16 == 0);
    // SAFETY: count 칸 안이다
    unsafe {
        let two = I::Wide::splat(2);
        for at in (0..count).step_by(I::Wide::WORDS) {
            I::Wide::load(from.as_ptr().add(at)).add(two).shift_right::<2>().store_bytes(to.as_mut_ptr().add(at));
        }
    }
}
large_block_kernel! {
    /// ×4 화소를 8비트로 반올림한다.
    fn narrow_samples(from: &[i16], to: &mut [u8]) = narrow_plane_body;
}

/// 반화소 격자의 평면 셋을 줄 하나만큼 만든다.
#[inline(always)]
unsafe fn half_pel_rows_body<I: Isa>(plane: &[i16], at: usize, stride: usize, width: usize, rows: usize, across: &mut [u8], down: &mut [u8], both: &mut [u8]) {
    assert!(width % 16 == 0 && at >= 3 * stride + 3 && at + (rows + 3) * stride + width + 4 <= plane.len());
    let last = (rows - 1) * stride + width;
    assert!(across.len() >= last && down.len() >= last && both.len() >= last);
    // SAFETY: 읽고 쓰는 자리를 위에서 확인했다. 열 묶음 하나씩 위에서 아래로 가며 가로 반화소 여덟 줄을 돌려 쓴다
    unsafe {
        type V<I> = <I as Isa>::Wide;
        let from = plane.as_ptr().add(at);
        let two = V::<I>::splat(2);
        let bytes = |v: V<I>, to: *mut u8| v.add(two).shift_right::<2>().store_bytes(to);
        for x in (0..width).step_by(V::<I>::WORDS) {
            let row = |y: isize| {
                let p = from.offset(y * stride as isize + x as isize);
                half_pel(|i| V::<I>::load(p.offset(i - 3)))
            };
            let mut window = [V::<I>::splat(0); 8];
            for (k, line) in window.iter_mut().enumerate().skip(1) {
                *line = row(k as isize - 4);
            }
            for y in 0..rows {
                window.rotate_left(1);
                window[7] = row(y as isize + 4);
                let p = from.add(y * stride + x);
                let to = y * stride + x;
                bytes(window[3], across.as_mut_ptr().add(to));
                bytes(half_pel(|i| V::<I>::load(p.offset((i - 3) * stride as isize))), down.as_mut_ptr().add(to));
                bytes(half_pel(|i| window[i as usize]), both.as_mut_ptr().add(to));
            }
        }
    }
}
large_block_kernel! {
    /// `plane[at]` 부터 width × rows 화소마다 오른쪽 · 아래 · 오른쪽 아래 반 화소 자리의 값(8비트). 세 평면의 줄 간격은 `plane` 과 같다.
    fn half_pel_rows(plane: &[i16], at: usize, stride: usize, width: usize, rows: usize, across: &mut [u8], down: &mut [u8], both: &mut [u8]) = half_pel_rows_body;
}

#[inline(always)]
unsafe fn byte_distance_16_body<I: Isa>(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize) -> [u32; 4] {
    assert!(a.len() >= 15 * a_stride + 16 && b.len() >= 15 * b_stride + 16);
    // SAFETY: 열여섯 줄의 열여섯 바이트가 위에서 확인한 길이 안이다
    unsafe {
        let half = |first: usize| {
            let mut sum = I::Narrow::long_splat(0);
            for y in first..first + 8 {
                sum = I::Narrow::long_add(sum, I::Narrow::byte_distances(a.as_ptr().add(y * a_stride), b.as_ptr().add(y * b_stride)));
            }
            let [left, right, ..] = I::Narrow::long_pairs(sum);
            [left as u32, right as u32]
        };
        let (top, bottom) = (half(0), half(8));
        [top[0], top[1], bottom[0], bottom[1]]
    }
}
large_block_kernel! {
    /// 16×16 의 차 절대값 합을 8×8 넷으로 나눠.
    fn byte_distance_16(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize) -> [u32; 4] = byte_distance_16_body;
}

/// 32×32 블록을 8×8 칸마다 잰다. 결과는 줄 차례 열여섯 칸이다.
#[inline(always)]
fn each_cell_pair(mut cell_pair: impl FnMut(usize, usize) -> [u32; 2], out: &mut [u32; 16]) {
    for y in (0..32).step_by(8) {
        for x in [0, 16] {
            out[(y + x) / 8 + y / 8 * 3..][..2].copy_from_slice(&cell_pair(x, y));
        }
    }
}

#[inline(always)]
unsafe fn block_distances_body<I: Isa>(source: &[u8], source_stride: usize, prediction: &[u8], prediction_stride: usize, out: &mut [u32; 16]) {
    assert!(source.len() >= 31 * source_stride + 32 && prediction.len() >= 31 * prediction_stride + 32);
    // SAFETY: 칸마다 여덟 줄의 열여섯 바이트가 위에서 확인한 길이 안이다
    unsafe {
        each_cell_pair(|x, y| {
            let mut sum = I::Narrow::long_splat(0);
            for r in y..y + 8 {
                sum = I::Narrow::long_add(sum, I::Narrow::byte_distances(source.as_ptr().add(r * source_stride + x), prediction.as_ptr().add(r * prediction_stride + x)));
            }
            let [left, right, ..] = I::Narrow::long_pairs(sum);
            [left as u32, right as u32]
        }, out);
    }
}
large_block_kernel! {
    /// 32×32 블록의 8×8 칸마다 차 절대값 합.
    fn block_distances(source: &[u8], source_stride: usize, prediction: &[u8], prediction_stride: usize, out: &mut [u32; 16]) = block_distances_body;
}

#[inline(always)]
unsafe fn brightness_sums_body<I: Isa>(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize) -> [i32; 4] {
    assert!(a.len() >= 15 * a_stride + 16 && b.len() >= 15 * b_stride + 16);
    // SAFETY: 열여섯 줄의 열여섯 바이트가 위에서 확인한 길이 안이다
    unsafe {
        let ones = I::Wide::splat(1);
        let mut sums = [I::Wide::long_splat(0); 4];
        for y in 0..16 {
            for x in (0..16).step_by(I::Wide::WORDS) {
                let (a, b) = (I::Wide::load_bytes(a.as_ptr().add(y * a_stride + x)), I::Wide::load_bytes(b.as_ptr().add(y * b_stride + x)));
                for (sum, part) in sums.iter_mut().zip([a.dot(ones), b.dot(ones), a.dot(a), a.dot(b)]) {
                    *sum = I::Wide::long_add(*sum, part);
                }
            }
        }
        sums.map(|sum| I::Wide::long_sums(sum).iter().sum())
    }
}
large_block_kernel! {
    /// 16×16 바이트의 Σa · Σb · Σa² · Σab(밝기 보상을 맞출 때).
    fn brightness_sums(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize) -> [i32; 4] = brightness_sums_body;
}

#[inline(always)]
unsafe fn scale_bytes_body<I: Isa>(from: &[u8], scale: i16, add: i16, to: &mut [u8]) {
    assert!(from.len() == to.len() && from.len() % 16 == 0);
    // SAFETY: 같은 길이의 칸 안이다
    unsafe {
        let (scale, add) = (I::Wide::splat(scale), I::Wide::splat(add));
        for at in (0..from.len()).step_by(I::Wide::WORDS) {
            I::Wide::load_bytes(from.as_ptr().add(at)).multiply_low(scale).add(add).shift_right::<6>().store_bytes(to.as_mut_ptr().add(at));
        }
    }
}
large_block_kernel! {
    /// (바이트 · scale + add) >> 6 을 0 ..= 255 로 자른다(부호기의 어림). 곱과 합이 i16 안이어야 한다.
    fn scale_bytes(from: &[u8], scale: i16, add: i16, to: &mut [u8]) = scale_bytes_body;
}

/// 여덟 점 아다마르의 나비 세 단.
#[inline(always)]
unsafe fn hadamard<V: Lanes, const STAGES: usize>(mut d: [V; 8]) -> [V; 8] {
    unsafe {
        let mut half = 4;
        for _ in 0..STAGES {
            for i in 0..8 {
                if i & half == 0 {
                    let (a, b) = (d[i], d[i + half]);
                    (d[i], d[i + half]) = (a.add(b), a.sub(b));
                }
            }
            half /= 2;
        }
        d
    }
}

/// 차 여덟 줄의 아다마르 절대값 합 / 8(정규 직교 배율). 묶음마다 하나.
#[inline(always)]
unsafe fn hadamard_sums<V: Lanes>(rows: [V; 8]) -> [u32; 2] {
    unsafe {
        // 마지막 단은 |a + b| + |a - b| = 2 · max(|a|, |b|) 로 접는다
        let d = hadamard::<V, 2>(V::transpose8(hadamard::<V, 3>(rows)));
        let ones = V::splat(1);
        let mut sum = V::long_splat(0);
        for i in [0, 2, 4, 6] {
            sum = V::long_add(sum, d[i].abs().max(d[i + 1].abs()).dot(ones));
        }
        V::long_sums(sum).map(|v| (v as u32 + 2) / 4)
    }
}

#[inline(always)]
unsafe fn square_hadamards_body<I: Isa>(source: &[u8], source_stride: usize, prediction: &[u8], prediction_stride: usize, size: usize, out: &mut [u32; 16]) {
    assert!(matches!(size, 8 | 16 | 32) && source.len() >= (size - 1) * source_stride + size && prediction.len() >= (size - 1) * prediction_stride + size);
    // SAFETY: 줄마다 size 바이트가 위에서 확인한 길이 안이다
    unsafe {
        #[inline(always)]
        unsafe fn cell<V: Lanes>(source: *const u8, source_stride: usize, prediction: *const u8, prediction_stride: usize) -> [u32; 2] {
            unsafe { hadamard_sums::<V>(std::array::from_fn(|r| V::load_bytes(source.add(r * source_stride)).sub(V::load_bytes(prediction.add(r * prediction_stride))))) }
        }
        let across = size / 8;
        for by in 0..across {
            let at = |bx: usize| (source.as_ptr().add(8 * (by * source_stride + bx)), prediction.as_ptr().add(8 * (by * prediction_stride + bx)));
            if across >= 2 && I::Wide::GROUPS == 2 {
                for bx in (0..across).step_by(2) {
                    out[by * across + bx..][..2].copy_from_slice(&cell::<I::Wide>(at(bx).0, source_stride, at(bx).1, prediction_stride));
                }
            } else {
                for bx in 0..across {
                    out[by * across + bx] = cell::<I::Narrow>(at(bx).0, source_stride, at(bx).1, prediction_stride)[0];
                }
            }
        }
    }
}
large_block_kernel! {
    /// 정사각형(8 · 16 · 32)의 8×8 마다 아다마르 변환한 차의 절대값 합(SATD, 정규 직교 배율). 줄 차례로 앞에서부터 적는다.
    fn square_hadamards(source: &[u8], source_stride: usize, prediction: &[u8], prediction_stride: usize, size: usize, out: &mut [u32; 16]) = square_hadamards_body;
}

#[inline(always)]
unsafe fn mean_bytes_body<I: Isa>(planes: [&[u8]; 4], at: [usize; 4], stride: usize, size: usize, out: &mut [u8], out_stride: usize) {
    assert!(matches!(size, 8 | 16 | 32 | 64) && out.len() >= (size - 1) * out_stride + size);
    // SAFETY: 줄마다 size 바이트가 격자 넷과 `out` 의 길이 안이다(바로 여기서 확인한다)
    unsafe {
        let corners: [*const u8; 4] = std::array::from_fn(|k| {
            assert!(planes[k].len() >= at[k] + (size - 1) * stride + size);
            planes[k].as_ptr().add(at[k])
        });
        for y in 0..size {
            let (rows, to) = (corners.map(|p| p.add(y * stride)), out.as_mut_ptr().add(y * out_stride));
            if size == 8 {
                let [a, b, c, d] = rows.map(|p| I::Narrow::load_bytes(p));
                a.average(b).average(c.average(d)).store_bytes(to);
            } else if size == 16 {
                I::Narrow::average_bytes(rows, to);
            } else {
                for x in (0..size).step_by(2 * I::Wide::WORDS) {
                    I::Wide::average_bytes(rows.map(|p| p.add(x)), to.add(x));
                }
            }
        }
    }
}
large_block_kernel! {
    /// 격자값 넷((왼, 오른) × (위, 아래))의 평균으로 만든 정사각형 블록. 분수가 없는 방향은 두 자리가 같다.
    fn mean_bytes(planes: [&[u8]; 4], at: [usize; 4], stride: usize, size: usize, out: &mut [u8], out_stride: usize) = mean_bytes_body;
}

/// 두 블록의 평균(부호기의 어림).
pub(crate) fn mean_of_two(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize, size: usize, out: &mut [u8], out_stride: usize) {
    let last = |stride: usize| (size - 1) * stride + size;
    mean_two(&a[..last(a_stride)], a_stride, &b[..last(b_stride)], b_stride, size, out, out_stride);
}
#[inline(always)]
unsafe fn mean_two_body<I: Isa>(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize, size: usize, out: &mut [u8], out_stride: usize) {
    assert!(matches!(size, 8 | 16 | 32 | 64) && out.len() >= (size - 1) * out_stride + size && a.len() >= (size - 1) * a_stride + size && b.len() >= (size - 1) * b_stride + size);
    // SAFETY: 줄마다 size 바이트가 위에서 확인한 길이 안이다
    unsafe {
        for y in 0..size {
            let (p, q, to) = (a.as_ptr().add(y * a_stride), b.as_ptr().add(y * b_stride), out.as_mut_ptr().add(y * out_stride));
            if size == 8 {
                I::Narrow::load_bytes(p).average(I::Narrow::load_bytes(q)).store_bytes(to);
            } else if size == 16 {
                I::Narrow::average_bytes([p, p, q, q], to);
            } else {
                for x in (0..size).step_by(2 * I::Wide::WORDS) {
                    I::Wide::average_bytes([p.add(x), p.add(x), q.add(x), q.add(x)], to.add(x));
                }
            }
        }
    }
}
large_block_kernel! {
    fn mean_two(a: &[u8], a_stride: usize, b: &[u8], b_stride: usize, size: usize, out: &mut [u8], out_stride: usize) = mean_two_body;
}

/// 넓은 탐색의 한 변(1/4 해상도 자리 수).
pub(crate) const WIDE_SPAN: usize = 32;

#[inline(always)]
unsafe fn wide_distances_body<I: Isa>(block: &[u8; 64], reference: &[u8], at: usize, stride: usize, distances: &mut [u16; WIDE_SPAN * WIDE_SPAN]) {
    assert!(at + (WIDE_SPAN + 6) * stride + WIDE_SPAN + 7 <= reference.len());
    // SAFETY: 읽는 자리(가로 WIDE_SPAN + 7, 세로 WIDE_SPAN + 7)를 위에서 확인했다
    unsafe {
        type V<I> = <I as Isa>::Wide;
        for dy in 0..WIDE_SPAN {
            for dx in (0..WIDE_SPAN).step_by(V::<I>::WORDS) {
                let from = reference.as_ptr().add(at + dy * stride + dx);
                let mut sum = V::<I>::splat(0);
                for (k, &pixel) in block.iter().enumerate() {
                    sum = sum.add(V::<I>::load_bytes(from.add(k / 8 * stride + k % 8)).sub(V::<I>::splat(pixel as i16)).abs());
                }
                sum.store(distances.as_mut_ptr().add(dy * WIDE_SPAN + dx) as *mut i16);
            }
        }
    }
}
large_block_kernel! {
    /// 8×8 하나를 32×32 자리에서 모두 견준 차 절대값 합. `reference[at]` 이 첫 자리의 왼쪽 위다.
    fn wide_distances(block: &[u8; 64], reference: &[u8], at: usize, stride: usize, distances: &mut [u16; WIDE_SPAN * WIDE_SPAN]) = wide_distances_body;
}

/// `stc_kernel_self_check`(wasm_abi)의 몫: 디코더가 부르는 커널이 배열로 쓴 본문과 같은가. 네이티브 시험은 wasm 의 손 커널을 보지 못한다.
#[cfg(any(test, all(target_arch = "wasm32", target_feature = "simd128")))]
pub(crate) fn decoder_kernels_agree() -> bool {
    use crate::large_block_lanes::Portable;
    const STRIDE: usize = 96;
    let mut seed = 0x2545_F491u32;
    let mut between = move |low: i32, high: i32| {
        (seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5);
        // 끝값을 자주 섞는다
        match seed % 8 {
            0 => low as i16,
            1 => high as i16,
            _ => (low + ((seed >> 8) % (high - low + 1) as u32) as i32) as i16,
        }
    };
    (0..64usize).all(|round| {
        // 넷에 하나는 드문 점뿐인 그림 — 거르기의 합이 포화한다
        let plane: Vec<i16> = (0..STRIDE * 64).map(|_| if round % 4 == 3 { (between(0, 40) == 40) as i16 * SAMPLE_MAX } else { between(0, SAMPLE_MAX as i32) }).collect();
        let at = 8 * STRIDE + 16 + round % 8;
        let n = 4 << (round % 4);
        let mut same = true;
        let mut check = |kernel: &dyn Fn(&mut [i16]), body: &dyn Fn(&mut [i16])| {
            let (mut a, mut b) = (plane.clone(), plane.clone());
            kernel(&mut a);
            body(&mut b);
            same &= a == b;
        };
        // 역변환: 값의 범위와 채운 칸 수를 바꿔 가며
        let peak = [200, 3000, i16::MAX as i32][round % 3];
        let (across, down) = (1 + between(0, n as i32 - 1) as usize, 1 + between(0, n as i32 - 1) as usize);
        let coefficients: Vec<i16> = (0..n * n).map(|i| if i % n < across && i / n < down { between(-peak - 1, peak) } else { 0 }).collect();
        let log2 = n.trailing_zeros() as usize;
        // SAFETY: 배열 구현은 어디서나 돌고, 조각들은 위에서 잡은 크기 안에 있다(아래도 같다)
        check(&|out| inverse_transform(&coefficients, log2, across, down, &mut out[..n * n]), &|out| unsafe { inverse_transform_body::<Portable>(&coefficients, log2, across, down, &mut out[..n * n]) });
        let (phase, size) = ([round % 4, round / 4 % 4], 8 << (round % 3));
        check(&|out| interpolate(&plane, at, STRIDE, phase, size, size, out, STRIDE), &|out| unsafe { interpolate_body::<Portable>(&plane, at, STRIDE, phase, size, size, out, STRIDE) });
        check(&|out| interpolate_linear(&plane, at, STRIDE, phase, size, size, out, STRIDE), &|out| unsafe { interpolate_linear_body::<Portable>(&plane, at, STRIDE, phase, size, size, out, STRIDE) });
        check(&|out| average_blocks(out, &plane[STRIDE..], 1024), &|out| unsafe { average_blocks_body::<Portable>(out, &plane[STRIDE..], 1024) });
        let (scale, add) = (between(32, 96), between(-255 * 64, 255 * 64));
        check(&|out| scale_block(out, 1024, scale, add), &|out| unsafe { scale_block_body::<Portable>(out, 1024, scale, add) });
        let residual: Vec<i16> = (0..n * n).map(|_| between(-1500, 1500)).collect();
        check(&|out| add_residual(&residual, n, &mut out[at..], STRIDE), &|out| unsafe { add_residual_body::<Portable>(&residual, n, &mut out[at..], STRIDE) });
        let half = n.min(16);
        check(&|out| add_doubled_residual(&residual[..half * half], half, &mut out[at..], STRIDE), &|out| unsafe { add_doubled_residual_body::<Portable>(&residual[..half * half], half, &mut out[at..], STRIDE) });
        let (limit, blocks) = (between(0, 2800), between(i16::MIN as i32, i16::MAX as i32) as u16);
        same && [false, true].into_iter().all(|chroma| {
            let (mut a, mut b) = ([0; FILTER_CELL * FILTER_CELL], [0; FILTER_CELL * FILTER_CELL]);
            filter_cell(chroma, &plane, at, STRIDE, limit, blocks, &mut a);
            unsafe { filter_cell_body::<Portable>(chroma, &plane, at, STRIDE, limit, blocks, &mut b) };
            (0..FILTER_CELL * FILTER_CELL).all(|i| blocks >> (i / 256 * 4 + i % 32 / 8) & 1 == 0 || a[i] == b[i])
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::large_block_lanes::Portable;

    #[test]
    fn the_viewer_self_check_passes_here_too() {
        assert!(decoder_kernels_agree());
    }

    struct Noise(u32);
    impl Noise {
        fn next(&mut self, n: u32) -> u32 {
            (self.0 ^= self.0 << 13, self.0 ^= self.0 >> 17, self.0 ^= self.0 << 5);
            self.0 % n
        }
        fn between(&mut self, low: i32, high: i32) -> i16 {
            (low + self.next((high - low + 1) as u32) as i32) as i16
        }
        fn block(&mut self, count: usize, low: i32, high: i32) -> Vec<i16> {
            (0..count).map(|_| self.between(low, high)).collect()
        }
    }

    /// 정의 그대로의 역변환: 두 단계 모두 행렬 곱, 반올림, i16 포화.
    fn inverse_by_definition(matrix: &dyn Fn(usize, usize) -> i64, n: usize, coefficients: &[i16]) -> Vec<i16> {
        let saturate = |v: i64| v.clamp(i16::MIN as i64, i16::MAX as i64);
        let mut half = vec![0i64; n * n];
        for x in 0..n {
            for v in 0..n {
                half[x * n + v] = saturate(((0..n).map(|u| matrix(u, x) * coefficients[u * n + v] as i64).sum::<i64>() + 512) >> 10);
            }
        }
        let mut out = vec![0; n * n];
        for y in 0..n {
            for x in 0..n {
                out[y * n + x] = saturate(((0..n).map(|v| matrix(v, y) * half[x * n + v]).sum::<i64>() + 8192) >> 14) as i16;
            }
        }
        out
    }

    fn matrix_of(n: usize) -> Box<dyn Fn(usize, usize) -> i64> {
        match n {
            4 => Box::new(|k, i| DCT4[k][i] as i64),
            8 => Box::new(|k, i| DCT8[k][i] as i64),
            16 => Box::new(|k, i| DCT16[k][i] as i64),
            _ => Box::new(|k, i| DCT32[k][i] as i64),
        }
    }

    /// 표의 값이 식 그대로다.
    #[test]
    fn transform_tables_match_their_formula() {
        for n in [4usize, 8, 16, 32] {
            let matrix = matrix_of(n);
            for k in 0..n {
                for i in 0..n {
                    let scale = (if k == 0 { 1.0 } else { 2.0 } / n as f64).sqrt();
                    let exact = 4096.0 * scale * ((2 * i + 1) as f64 * k as f64 * std::f64::consts::PI / (2 * n) as f64).cos();
                    assert_eq!(matrix(k, i), exact.round() as i64, "{n} 점 {k} {i}");
                }
            }
        }
    }

    /// 역변환은 어느 구현이든, 0 인 곳을 건너뛰든 정의와 같다 — 넘칠 만큼 큰 계수에서도.
    #[test]
    fn inverse_transform_matches_its_definition() {
        let mut noise = Noise(7);
        for size_log2 in 2..=5 {
            let n = 1 << size_log2;
            let matrix = matrix_of(n);
            for round in 0..200 {
                let (across, down) = (1 + noise.next(n as u32) as usize, 1 + noise.next(n as u32) as usize);
                let large = [40, 2000, 32767][round % 3];
                let mut coefficients = vec![0i16; n * n];
                for u in 0..across {
                    for v in 0..down {
                        if noise.next(1 + round as u32 % 5) == 0 {
                            coefficients[u * n + v] = noise.between(-large - (large == 32767) as i32, large);
                        }
                    }
                }
                let expected = inverse_by_definition(&matrix, n, &coefficients);
                let (mut fast, mut portable) = (vec![0; n * n], vec![0; n * n]);
                inverse_transform(&coefficients, size_log2, across, down, &mut fast);
                // SAFETY: 배열 구현은 어디서나 돈다
                unsafe { inverse_transform_body::<Portable>(&coefficients, size_log2, across, down, &mut portable) };
                assert!(portable == expected, "{n} 점 배열 구현 ({across}, {down})");
                assert!(fast == expected, "{n} 점 ({across}, {down})");
            }
        }
    }

    /// 정변환 뒤 역변환은 잔차를 반올림 잡음 안에서 되돌리고, 정변환은 구현끼리 같다.
    #[test]
    fn forward_transform_round_trips() {
        let mut noise = Noise(11);
        for size_log2 in 2..=5 {
            let n = 1 << size_log2;
            for bits in 1..=10u32 {
                for kind in 0..6 {
                    let peak = (1 << bits) - 1;
                    let residual: Vec<i16> = (0..n * n)
                        .map(|i| match kind {
                            0 => peak as i16,
                            1 => if (i % n + i / n) % 2 == 0 { peak as i16 } else { -peak as i16 },
                            2 => if i % n < n / 2 { peak as i16 } else { -peak as i16 },
                            _ => noise.between(-peak, peak),
                        })
                        .collect();
                    let (mut fast, mut portable) = (vec![0; n * n], vec![0; n * n]);
                    forward_transform(&residual, n, size_log2, bits, &mut fast);
                    // SAFETY: 배열 구현은 어디서나 돈다
                    unsafe { forward_transform_body::<Portable>(&residual, n, size_log2, bits, &mut portable) };
                    assert!(fast == portable, "{n} 점 {bits}비트 {kind}");
                    let mut back = vec![0; n * n];
                    inverse_transform(&fast, size_log2, n, n, &mut back);
                    let error = back.iter().zip(&residual).map(|(a, b)| ((a - b) as f64).powi(2)).sum::<f64>() / (n * n) as f64;
                    // 잔차가 클수록 첫 단계의 눈금이 성겨진다(i16 안에서 셈하려고)
                    let unit = 2f64.powi((bits as i32 + (3 * size_log2 as i32 + 1) / 2 - 15).max(0));
                    assert!(error <= 1.0 + 0.2 * unit * unit, "{n} 점 {bits}비트 {kind}: {error}");
                }
            }
        }
    }

    #[test]
    fn quantizer_matches_division() {
        let mut noise = Noise(3);
        for step in [32u16, 33, 45, 91, 128, 1000, 2047, 4096, 7845] {
            let quantizer = Quantizer::new(step);
            let coefficients = noise.block(1024, -8000, 8000);
            let ranks: Vec<u16> = (0..1024).collect();
            for intra in 0..2 {
                let (mut levels, mut filled) = ([0i16; 1024], [0u64; 16]);
                let found = quantize(&coefficients, 32, &quantizer, quantizer.rounding[intra], &ranks, &mut levels, &mut filled);
                assert_eq!(found, levels.iter().filter(|&&l| l != 0).count());
                assert_eq!(found as u32, filled.iter().map(|w| w.count_ones()).sum::<u32>());
                for (c, l) in coefficients.iter().zip(levels) {
                    let exact = ((c.unsigned_abs() as i32 + quantizer.rounding[intra] as i32) * 16) as f64 / step as f64;
                    // 역수가 16비트라 몫이 2^-15 만큼 작을 수 있다
                    let left = exact - l.unsigned_abs() as f64;
                    assert!(left > -1e-9 && left < 1.001 + exact / 32768.0, "{c} / {step}: {l} {exact}");
                    assert!(l == 0 || (l > 0) == (*c > 0));
                }
            }
        }
    }

    /// 구현마다 같은 값을 내는지, 정의대로인지.
    #[test]
    fn sample_kernels_match_their_definition() {
        let mut noise = Noise(5);
        let stride = 160;
        for round in 0..60 {
            // 고른 잡음과 넘치기 쉬운 0/1023 무늬를 섞는다
            let plane: Vec<i16> = (0..stride * 140).map(|_| if round % 3 == 0 { [0, 1023][noise.next(2) as usize] } else { noise.between(0, 1023) }).collect();
            let taps: [i32; 8] = std::array::from_fn(|i| HALF_PEL_TAPS[i.min(7 - i)] as i32);
            let half = |at: &dyn Fn(isize) -> i32| ((0..8).map(|i| taps[i as usize] * at(i as isize - 3)).sum::<i32>() + 128 >> 8).clamp(0, 1023);
            let quarter = |phase: usize, at: &dyn Fn(isize) -> i32| match phase {
                0 => at(0),
                1 => (half(at) + at(0) + 1) >> 1,
                2 => half(at),
                _ => (half(at) + at(1) + 1) >> 1,
            };
            let (width, height) = ([8, 16, 32, 64][round % 4], [8, 16, 32, 64][noise.next(4) as usize]);
            let phase = [noise.next(4) as usize, noise.next(4) as usize];
            let at = 20 * stride + 24 + noise.next(8) as usize;
            let (mut fast, mut portable) = (vec![0; 64 * 64], vec![0; 64 * 64]);
            interpolate(&plane, at, stride, phase, width, height, &mut fast, 64);
            // SAFETY: 배열 구현은 어디서나 돈다
            unsafe { interpolate_body::<Portable>(&plane, at, stride, phase, width, height, &mut portable, 64) };
            assert!(fast == portable);
            for y in 0..height {
                for x in 0..width {
                    let across = |dy: isize| quarter(phase[0], &|i| plane[((at + y * stride + x) as isize + dy * stride as isize + i) as usize] as i32);
                    assert_eq!(fast[y * 64 + x] as i32, quarter(phase[1], &across), "{phase:?} {x} {y}");
                }
            }
            interpolate_linear(&plane, at, stride, phase, width, height, &mut fast, 64);
            unsafe { interpolate_linear_body::<Portable>(&plane, at, stride, phase, width, height, &mut portable, 64) };
            assert!(fast == portable);
            for (y, x) in (0..height * width).map(|k| (k / width, k % width)) {
                let [right, below] = phase.map(|phase| phase as i32);
                let near = |dy: usize, dx: usize| plane[at + (y + dy) * stride + x + dx] as i32;
                let sum = (4 - below) * ((4 - right) * near(0, 0) + right * near(0, 1)) + below * ((4 - right) * near(1, 0) + right * near(1, 1));
                assert_eq!(fast[y * 64 + x] as i32, (sum + 8) >> 4, "{phase:?} {x} {y}");
            }

            let (mut fast, mut portable) = (vec![0u8; plane.len()], vec![0u8; plane.len()]);
            narrow_samples(&plane, &mut fast);
            unsafe { narrow_plane_body::<Portable>(&plane, &mut portable) };
            assert!(fast == portable && fast.iter().zip(&plane).all(|(&b, &v)| b as i16 == ((v + 2) >> 2).min(255)));

            let mut planes = [vec![0u8; plane.len()], vec![0u8; plane.len()], vec![0u8; plane.len()]];
            let mut others = planes.clone();
            let [a, b, c] = &mut planes;
            half_pel_rows(&plane, at, stride, 64, 40, a, b, c);
            let [a, b, c] = &mut others;
            unsafe { half_pel_rows_body::<Portable>(&plane, at, stride, 64, 40, a, b, c) };
            assert!(planes == others);
            for (k, phase) in [[2, 0], [0, 2], [2, 2]].into_iter().enumerate() {
                let mut exact = vec![0; 64 * 40];
                interpolate(&plane, at, stride, phase, 64, 40, &mut exact, 64);
                for y in 0..40 {
                    for x in 0..64 {
                        // 2차원 반화소는 가로 → 세로 차례가 규범과 같아야 한다
                        assert_eq!(planes[k][y * stride + x] as i16, ((exact[y * 64 + x] + 2) >> 2).min(255), "{phase:?}");
                    }
                }
            }

            let (mut a, b) = (plane[..1024].to_vec(), &plane[2000..3024]);
            let mut other = a.clone();
            average_blocks(&mut a, b, 1024);
            unsafe { average_blocks_body::<Portable>(&mut other, b, 1024) };
            assert!(a == other && (0..1024).all(|i| a[i] == (plane[i] + b[i] + 1) >> 1));
            let (scale, add) = (noise.between(32, 96), noise.between(-255 * 64, 255 * 64));
            let mut other = a.clone();
            let before = a.clone();
            scale_block(&mut a, 1024, scale, add);
            unsafe { scale_block_body::<Portable>(&mut other, 1024, scale, add) };
            assert!(a == other && (0..1024).all(|i| a[i] as i32 == ((before[i] as i32 * scale as i32 + add as i32) >> 6).clamp(0, 1023)));

            let (limit, chroma) = (noise.between(0, 1800), round % 2 == 1);
            let (mut fast, mut portable) = ([0; 1024], [0; 1024]);
            filter_cell(chroma, &plane, at, stride, limit, u16::MAX, &mut fast);
            unsafe { filter_cell_body::<Portable>(chroma, &plane, at, stride, limit, u16::MAX, &mut portable) };
            assert!(fast == portable, "거르기 {round}");
            let limits = std::array::from_fn(|k| limit + 9 * k as i16);
            let (mut every, mut every_portable) = ([[0; FILTER_CELL * FILTER_CELL]; 7], [[0; FILTER_CELL * FILTER_CELL]; 7]);
            filter_cell_strengths(chroma, &plane, at, stride, &limits, u16::MAX, &mut every);
            unsafe { filter_cell_strengths_body::<Portable>(chroma, &plane, at, stride, &limits, u16::MAX, &mut every_portable) };
            assert!(every == every_portable && every[0] == fast);
            // 일부만 셈해도 그 8×8 들은 같다
            let blocks = noise.between(1, 32767) as u16;
            let mut part = [[0; FILTER_CELL * FILTER_CELL]; 7];
            filter_cell_strengths(chroma, &plane, at, stride, &limits, blocks, &mut part);
            for i in (0..1024).filter(|i| blocks >> (i / 256 * 4 + i % 32 / 8) & 1 == 1) {
                assert!((0..7).all(|k| part[k][i] == every[k][i]), "{blocks:x}");
            }
            filter_cell(chroma, &plane, at, stride, limits[6], u16::MAX, &mut fast);
            assert!(every[6] == fast);
            filter_cell(chroma, &plane, at, stride, -1, u16::MAX, &mut fast);
            assert!((0..1024).all(|i| fast[i] == plane[at + i / 32 * stride + i % 32]), "문턱이 없으면 그대로다");
        }
    }

    /// 정의 그대로의 거르기: 옮긴 자리마다 정규 직교 8×8 DCT 로 바꿔 크기의 여덟 배가 `limit` 이하인 계수(DC 빼고)를 지우고, 고르게 평균한다.
    fn filter_by_definition(chroma: bool, plane: &[i16], at: usize, stride: usize, limit: i16) -> Vec<f64> {
        let basis: [[f64; 8]; 8] = std::array::from_fn(|k| std::array::from_fn(|i| (if k == 0 { 0.125f64 } else { 0.25 }).sqrt() * ((2 * i + 1) as f64 * k as f64 * std::f64::consts::PI / 16.0).cos()));
        let mut sums = vec![0.0; FILTER_CELL * FILTER_CELL];
        let places: Vec<(usize, usize)> = FILTER_SHIFTS[chroma as usize].iter().flat_map(|&(down, across)| across.iter().map(move |&shift| (down, shift))).collect();
        for &(down, shift) in &places {
            for (y0, x0) in (0..25).map(|k| (down as isize - 8 + k / 5 * 8, shift as isize - 8 + k % 5 * 8)) {
                let sample = |y: usize, x: usize| plane[(at as isize + (y0 + y as isize) * stride as isize + x0 + x as isize) as usize] as f64;
                let mut kept = [[0.0; 8]; 8];
                for (v, u) in (0..64).map(|k| (k / 8, k % 8)) {
                    let value: f64 = (0..64).map(|k| basis[v][k / 8] * basis[u][k % 8] * sample(k / 8, k % 8)).sum();
                    kept[v][u] = if u + v > 0 && value.abs() * 8.0 <= limit as f64 { 0.0 } else { value };
                }
                for (y, x) in (0..64).map(|k| (k / 8, k % 8)) {
                    let (ty, tx) = (y0 + y as isize, x0 + x as isize);
                    if (0..32).contains(&ty) && (0..32).contains(&tx) {
                        sums[ty as usize * 32 + tx as usize] += (0..64).map(|k| basis[k / 8][y] * basis[k % 8][x] * kept[k / 8][k % 8]).sum::<f64>() / places.len() as f64;
                    }
                }
            }
        }
        sums
    }

    /// 거르기가 정의를 따른다. 한 화소에서 지울 것이 끝값의 절반을 넘으면 합이 차서 덜 지우지만, 거꾸로 가지는 않는다.
    #[test]
    fn filter_follows_its_definition_even_when_it_removes_whole_dots() {
        let (stride, at) = (64, 16 * 64 + 16);
        let mut noise = Noise(77);
        let mut full = 0;
        for round in 0..48 {
            let (floor, height, limit, chroma) = (noise.between(0, 1) * SAMPLE_MAX, noise.between(100, SAMPLE_MAX as i32), [400, 1200, 2000, 2789][round % 4], round % 8 > 3);
            let rare = 1 + noise.next(150);
            let plane: Vec<i16> = (0..stride * 64).map(|_| if noise.next(rare) == 0 { (floor - height).abs() } else { floor }).collect();
            let mut out = [0; FILTER_CELL * FILTER_CELL];
            filter_cell(chroma, &plane, at, stride, limit, u16::MAX, &mut out);
            for (i, exact) in filter_by_definition(chroma, &plane, at, stride, limit).into_iter().enumerate() {
                let (before, exact, got) = (plane[at + i / 32 * stride + i % 32] as f64, exact.clamp(0.0, SAMPLE_MAX as f64), out[i] as f64);
                // 문턱에 걸친 계수 하나는 반올림에 따라 갈릴 수 있다 — 화소마다 많아야 문턱 / 256(색은 자리가 넷 가운데 하나라 문턱 / 64)이다
                let slack = 3.0 + limit as f64 / if chroma { 32.0 } else { 128.0 };
                assert!(got >= exact.min(before) - slack && got <= exact.max(before) + slack, "{round}: {i} 는 {before} → {got}, 정의는 {exact}");
                if (exact - before).abs() < 400.0 {
                    assert!((got - exact).abs() <= slack, "{round}: {i} 는 {before} → {got}, 정의는 {exact}");
                } else {
                    full += 1;
                }
            }
        }
        assert!(full > 100, "크게 지우는 화소가 {full} 개뿐이다");
    }

    #[test]
    fn residual_kernels_match_their_definition() {
        let mut noise = Noise(21);
        for round in 0..80 {
            let n = [8, 16, 32, 64][round % 4];
            let (a, b) = (noise.block(80 * 70, 0, 1023), noise.block(72 * 70, 0, 1023));
            let (mut fast, mut portable) = (vec![0; 64 * 64], vec![0; 64 * 64]);
            let result = subtract(&a, 80, &b, 72, n, &mut fast, 64);
            let other = unsafe { subtract_body::<Portable>(&a, 80, &b, 72, n, &mut portable, 64) };
            assert!(result == other && fast == portable);
            let differences: Vec<i64> = (0..n * n).map(|i| a[i / n * 80 + i % n] as i64 - b[i / n * 72 + i % n] as i64).collect();
            assert_eq!(result.0 as i64, differences.iter().map(|d| d * d).sum::<i64>());
            assert!(differences.iter().all(|d| d.abs() < 1 << result.1) && differences.iter().any(|d| d.abs() >= 1 << (result.1 - 1)));
            assert_eq!(squared_error(&a, 80, &b, 72, n, n), result.0);
            assert_eq!(unsafe { squared_error_body::<Portable>(&a, 80, &b, 72, n, n) }, result.0);

            let half = n / 2;
            let (mut small, mut other) = (vec![0; half * half], vec![0; half * half]);
            let halved = halve_residual(&fast, 64, n, &mut small);
            assert_eq!(halved, unsafe { halve_residual_body::<Portable>(&fast, 64, n, &mut other) });
            assert!(small == other);
            for y in 0..half {
                for x in 0..half {
                    let sum: i32 = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().map(|(i, j)| fast[(2 * y + j) * 64 + 2 * x + i] as i32).sum();
                    assert_eq!(small[y * half + x] as i32, (sum + 2) >> 2);
                }
            }
            assert_eq!(halved.0 as i64, small.iter().map(|&d| d as i64 * d as i64).sum::<i64>());

            let residual = noise.block(n * n, -1500, 1500);
            let (mut plane, mut other) = (a.clone(), a.clone());
            if n <= 32 {
                add_residual(&residual, n, &mut plane, 80);
                unsafe { add_residual_body::<Portable>(&residual, n, &mut other, 80) };
                assert!(plane == other && (0..n * n).all(|i| plane[i / n * 80 + i % n] as i32 == (a[i / n * 80 + i % n] as i32 + residual[i] as i32).clamp(0, 1023)));
                assert!(plane[n..80] == a[n..80], "블록 밖을 건드리지 않는다");
                let (mut plane, mut other) = (a.clone(), a.clone());
                add_doubled_residual(&residual, half, &mut plane, 80);
                unsafe { add_doubled_residual_body::<Portable>(&residual, half, &mut other, 80) };
                assert!(plane == other && (0..n * n).all(|i| plane[i / n * 80 + i % n] as i32 == (a[i / n * 80 + i % n] as i32 + residual[i / n / 2 * half + i % n / 2] as i32).clamp(0, 1023)));
            }
        }
    }

    #[test]
    fn search_kernels_match_their_definition() {
        let mut noise = Noise(33);
        for round in 0..60 {
            let source: Vec<u8> = (0..100 * 70).map(|_| if round % 3 == 0 { [0, 255][noise.next(2) as usize] } else { noise.next(256) as u8 }).collect();
            let prediction: [u8; 1024] = std::array::from_fn(|_| if round % 3 == 1 { [0, 255][noise.next(2) as usize] } else { noise.next(256) as u8 });
            let difference = |x: usize, y: usize| source[y * 100 + x] as i32 - prediction[y * 32 + x] as i32;
            let run = |kernel: &dyn Fn(&mut [u32; 16]), portable: &dyn Fn(&mut [u32; 16]), exact: &dyn Fn(usize, usize) -> u32| {
                let (mut fast, mut other) = ([0; 16], [0; 16]);
                kernel(&mut fast);
                portable(&mut other);
                assert!(fast == other);
                for i in 0..16 {
                    assert_eq!(fast[i], exact(i % 4 * 8, i / 4 * 8), "{i}");
                }
            };
            run(
                &|out| block_distances(&source, 100, &prediction, 32, out),
                &|out| unsafe { block_distances_body::<Portable>(&source, 100, &prediction, 32, out) },
                &|x, y| (0..64).map(|i| difference(x + i % 8, y + i / 8).unsigned_abs()).sum(),
            );
            run(
                &|out| square_hadamards(&source, 100, &prediction, 32, 32, out),
                &|out| unsafe { square_hadamards_body::<Portable>(&source, 100, &prediction, 32, 32, out) },
                &|x, y| {
                    let mut d: Vec<i32> = (0..64).map(|i| difference(x + i % 8, y + i / 8)).collect();
                    for (step, count) in [(1, 8), (8, 1)] {
                        for line in 0..8 {
                            let v: Vec<i32> = (0..8).map(|i| d[line * count + i * step]).collect();
                            for k in 0..8usize {
                                d[line * count + k * step] = (0..8usize).map(|i| if (i & k).count_ones() % 2 == 0 { v[i] } else { -v[i] }).sum();
                            }
                        }
                    }
                    (d.iter().map(|v| v.unsigned_abs()).sum::<u32>() / 2 + 2) / 4
                },
            );
            let mut cells = [0; 16];
            square_hadamards(&source, 100, &prediction, 32, 32, &mut cells);
            for size in [8, 16] {
                let want: Vec<u32> = (0..16).filter(|i| i % 4 * 8 < size && i / 4 * 8 < size).map(|i| cells[i]).collect();
                let (mut fast, mut portable) = ([0; 16], [0; 16]);
                square_hadamards(&source, 100, &prediction, 32, size, &mut fast);
                unsafe { square_hadamards_body::<Portable>(&source, 100, &prediction, 32, size, &mut portable) };
                assert!(fast == portable && fast[..want.len()] == want);
            }
            let block: [u8; 64] = std::array::from_fn(|i| source[i]);
            let (mut fast, mut portable) = ([0; 1024], [0; 1024]);
            wide_distances(&block, &source, 105, 100, &mut fast);
            unsafe { wide_distances_body::<Portable>(&block, &source, 105, 100, &mut portable) };
            assert!(fast == portable && (0..1024).all(|p| fast[p] as u32 == (0..64).map(|k| (source[105 + (p / 32 + k / 8) * 100 + p % 32 + k % 8] as i32 - block[k] as i32).unsigned_abs()).sum::<u32>()));
            let other: Vec<u8> = (0..90 * 40).map(|_| noise.next(256) as u8).collect();
            let sums = byte_distance_16(&source, 100, &other, 90);
            assert_eq!(sums, unsafe { byte_distance_16_body::<Portable>(&source, 100, &other, 90) });
            for (k, sum) in sums.into_iter().enumerate() {
                let (x, y) = (k % 2 * 8, k / 2 * 8);
                assert_eq!(sum, (0..64).map(|i| (source[(y + i / 8) * 100 + x + i % 8] as i32 - other[(y + i / 8) * 90 + x + i % 8] as i32).unsigned_abs()).sum::<u32>());
            }
            let sums = brightness_sums(&source, 100, &other, 90);
            assert_eq!(sums, unsafe { brightness_sums_body::<Portable>(&source, 100, &other, 90) });
            let pairs = || (0..256).map(|i| (source[i / 16 * 100 + i % 16] as i32, other[i / 16 * 90 + i % 16] as i32));
            assert_eq!(sums, [pairs().map(|v| v.0).sum(), pairs().map(|v| v.1).sum(), pairs().map(|v| v.0 * v.0).sum(), pairs().map(|v| v.0 * v.1).sum()]);
            let (scale, add) = (noise.between(32, 96), noise.between(-127, 127) * 64 + 32);
            let (mut fast, mut portable) = ([0; 1024], [0; 1024]);
            scale_bytes(&source[..1024], scale, add, &mut fast);
            unsafe { scale_bytes_body::<Portable>(&source[..1024], scale, add, &mut portable) };
            assert!(fast == portable && (0..1024).all(|i| fast[i] as i32 == (source[i] as i32 * scale as i32 + add as i32 >> 6).clamp(0, 255)));
        }
    }
}
