//! 큰 블록 변환층의 커널이 쓰는 벡터 연산 한 벌. 커널 본문은 이 연산으로 한 번만 쓰고(`large_block_kernels`), 명령 집합마다 이 파일의 구현만
//! 갈아 끼운다: x86_64 AVX2(실행 중에 고른다), aarch64 NEON, wasm32 simd128, 그 밖에는 배열로 쓴 본문(`Portable`).
//!
//! 벡터 하나는 i16 여덟 칸짜리 묶음 `GROUPS` 개다. 끼우기(`interleave_*`) · 묶어 줄이기(`narrow`) · 8×8 뒤집기는 묶음 안에서만 일어난다 —
//! AVX2 의 128비트 레인과 같은 뜻이라, 묶음이 하나인 명령 집합과 둘인 명령 집합이 같은 본문을 돈다.
//! 모든 연산이 정수이고 넘침은 정해져 있다(감김 또는 포화). 그래서 어느 구현이든 같은 값을 낸다(`large_block_kernels` 의 시험이 견준다).

/// i16 여덟 칸 묶음이 `GROUPS` 개인 벡터.
///
/// # Safety
/// 모든 함수는 그 명령 집합이 있는 CPU 에서만 부른다(`Isa` 를 고르는 자리가 지킨다). 읽기 · 쓰기는 `WORDS` 칸이 유효해야 한다.
#[allow(clippy::missing_safety_doc)]
pub(crate) trait Lanes: Copy {
    const GROUPS: usize;
    const WORDS: usize = 8 * Self::GROUPS;
    /// i32 칸 벡터(칸 수는 절반)
    type Long: Copy;
    /// 두 벡터를 `multiply` 하기 좋게 끼워 둔 것
    type Couple: Copy;
    /// `multiply` 의 곱수 둘
    type Pair: Copy;

    unsafe fn load(from: *const i16) -> Self;
    unsafe fn store(self, to: *mut i16);
    /// 묶음 g 를 `from + g · step` 에서 읽는다.
    unsafe fn load_groups(from: *const i16, step: usize) -> Self;
    /// 묶음 g 를 `to + g · step` 에 쓴다.
    unsafe fn store_groups(self, to: *mut i16, step: usize);
    /// 첫 묶음의 아래 네 칸만 읽고 쓴다(나머지 칸은 0 으로 읽는다).
    unsafe fn load_half(from: *const i16) -> Self;
    unsafe fn store_half(self, to: *mut i16);
    /// 바이트 `WORDS` 개를 넓혀 읽는다 · 0..=255 로 잘라 쓴다.
    unsafe fn load_bytes(from: *const u8) -> Self;
    unsafe fn store_bytes(self, to: *mut u8);
    unsafe fn splat(v: i16) -> Self;
    unsafe fn add(self, o: Self) -> Self;
    unsafe fn sub(self, o: Self) -> Self;
    unsafe fn add_saturated(self, o: Self) -> Self;
    unsafe fn sub_saturated(self, o: Self) -> Self;
    unsafe fn min(self, o: Self) -> Self;
    unsafe fn max(self, o: Self) -> Self;
    unsafe fn abs(self) -> Self;
    /// 부호 없는 16비트의 (a + b + 1) >> 1.
    unsafe fn average(self, o: Self) -> Self;
    /// 부호 없는 16비트 곱의 위 16비트.
    unsafe fn multiply_high(self, o: Self) -> Self;
    /// 곱의 아래 16비트.
    unsafe fn multiply_low(self, o: Self) -> Self;
    /// (a · b + 2^14) >> 15. 둘 다 -32768 인 칸은 없어야 한다(명령 집합마다 다르다).
    unsafe fn multiply_rounded(self, o: Self) -> Self;
    unsafe fn shift_right<const N: i32>(self) -> Self;
    /// 부호 없는 밀기(수는 실행 중에 정한다).
    unsafe fn shift_right_unsigned(self, n: u32) -> Self;
    /// self > o 인 칸은 -1, 아니면 0.
    unsafe fn greater(self, o: Self) -> Self;
    unsafe fn and(self, o: Self) -> Self;
    unsafe fn xor(self, o: Self) -> Self;
    /// 0 아닌 칸의 비트(칸 0 이 비트 0).
    unsafe fn nonzero(self) -> u32;
    /// 묶음마다 (a0 b0 a1 b1 a2 b2 a3 b3) · (a4 b4 … b7).
    unsafe fn interleave16(self, o: Self) -> (Self, Self);
    unsafe fn interleave32(self, o: Self) -> (Self, Self);
    unsafe fn interleave64(self, o: Self) -> (Self, Self);

    unsafe fn couple(self, o: Self) -> Self::Couple;
    unsafe fn pair(from: &[i16; 2]) -> Self::Pair;
    /// `couple(x, y)` 와 `pair(a, b)` 의 칸마다 x · a + y · b 를 i32 로. 앞의 것이 묶음마다 아래 네 칸, 뒤의 것이 위 네 칸이다.
    unsafe fn multiply(couple: Self::Couple, pair: Self::Pair) -> (Self::Long, Self::Long);
    /// 이웃한 두 칸의 곱의 합.
    unsafe fn dot(self, o: Self) -> Self::Long;
    unsafe fn long_splat(v: i32) -> Self::Long;
    unsafe fn long_add(a: Self::Long, b: Self::Long) -> Self::Long;
    unsafe fn long_sub(a: Self::Long, b: Self::Long) -> Self::Long;
    unsafe fn long_shift_right<const N: i32>(a: Self::Long) -> Self::Long;
    /// 수를 실행 중에 정하는 밀기.
    unsafe fn long_shift_right_by(a: Self::Long, n: u32) -> Self::Long;
    /// i32 → i16 포화. `multiply` 가 가른 차례를 되돌린다.
    unsafe fn narrow(low: Self::Long, high: Self::Long) -> Self;
    /// 묶음마다 i32 칸의 합.
    unsafe fn long_sums(a: Self::Long) -> [i32; 2];
    /// 바이트 `2 · WORDS` 개의 차 절대값을 여덟 바이트마다 더한 것. i32 칸 둘(묶음의 앞 둘 · 뒤 둘)의 합이 여덟 바이트의 합이다.
    unsafe fn byte_distances(a: *const u8, b: *const u8) -> Self::Long;
    /// 이웃한 i32 칸 둘씩의 합(`byte_distances` 를 다 더한 뒤에 여덟 바이트마다의 합을 꺼낸다). 묶음이 하나면 앞의 둘만 찬다.
    unsafe fn long_pairs(a: Self::Long) -> [i32; 4];
    /// 바이트 `2 · WORDS` 개씩 넷의 평균((a, b), (c, d) 를 먼저 — 반올림한 평균을 두 번)을 쓴다.
    unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8);

    /// 묶음마다 8×8 뒤집기.
    #[inline(always)]
    unsafe fn transpose8(r: [Self; 8]) -> [Self; 8] {
        let (a0, a1) = r[0].interleave16(r[1]);
        let (a2, a3) = r[2].interleave16(r[3]);
        let (a4, a5) = r[4].interleave16(r[5]);
        let (a6, a7) = r[6].interleave16(r[7]);
        let (b0, b1) = a0.interleave32(a2);
        let (b2, b3) = a1.interleave32(a3);
        let (b4, b5) = a4.interleave32(a6);
        let (b6, b7) = a5.interleave32(a7);
        let (c0, c1) = b0.interleave64(b4);
        let (c2, c3) = b1.interleave64(b5);
        let (c4, c5) = b2.interleave64(b6);
        let (c6, c7) = b3.interleave64(b7);
        [c0, c1, c2, c3, c4, c5, c6, c7]
    }
}

/// 명령 집합 하나: 여덟 칸 벡터와, 있으면 더 넓은 벡터.
pub(crate) trait Isa {
    type Narrow: Lanes;
    type Wide: Lanes;
}

/// 커널 하나를 명령 집합마다 컴파일하고 실행 중에 고른다. 본문은 `unsafe fn 이름_body<I: Isa>(…)` 이다.
macro_rules! large_block_kernel {
    ($(#[$text:meta])* fn $name:ident($($arg:ident: $kind:ty),* $(,)?) $(-> $result:ty)? = $body:ident;) => {
        $(#[$text])*
        #[allow(clippy::too_many_arguments)]
        #[inline]
        pub(crate) fn $name($($arg: $kind),*) $(-> $result)? {
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                #[allow(clippy::too_many_arguments)]
                unsafe fn with_avx2($($arg: $kind),*) $(-> $result)? {
                    // SAFETY: 이 함수는 AVX2 가 있을 때만 불린다
                    unsafe { $body::<$crate::large_block_lanes::Avx2>($($arg),*) }
                }
                if std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: 바로 위에서 AVX2 를 확인했다
                    return unsafe { with_avx2($($arg),*) };
                }
            }
            // SAFETY: `Baseline` 은 이 타깃이 늘 가진 명령 집합이다(aarch64 의 NEON, simd128 로 컴파일한 wasm32, 아니면 배열)
            unsafe { $body::<$crate::large_block_lanes::Baseline>($($arg),*) }
        }
    };
}
pub(crate) use large_block_kernel;

#[cfg(target_arch = "aarch64")]
pub(crate) type Baseline = Neon;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) type Baseline = Simd128;
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "wasm32", target_feature = "simd128"))))]
pub(crate) type Baseline = Portable;

// ---------------------------------------------------------------- 배열

/// 배열로 쓴 여덟 칸 — SIMD 가 없는 타깃의 본문이고, 시험에서는 다른 구현이 맞는지 보는 기준이다.
#[allow(dead_code)]
pub(crate) struct Portable;

impl Isa for Portable {
    type Narrow = [i16; 8];
    type Wide = [i16; 8];
}

impl Lanes for [i16; 8] {
    const GROUPS: usize = 1;
    type Long = [i32; 4];
    type Couple = ([i16; 8], [i16; 8]);
    type Pair = [i16; 2];

    #[inline(always)]
    unsafe fn load(from: *const i16) -> Self {
        unsafe { (from as *const [i16; 8]).read_unaligned() }
    }
    #[inline(always)]
    unsafe fn store(self, to: *mut i16) {
        unsafe { (to as *mut [i16; 8]).write_unaligned(self) }
    }
    #[inline(always)]
    unsafe fn load_groups(from: *const i16, _: usize) -> Self {
        unsafe { Self::load(from) }
    }
    #[inline(always)]
    unsafe fn store_groups(self, to: *mut i16, _: usize) {
        unsafe { self.store(to) }
    }
    #[inline(always)]
    unsafe fn load_half(from: *const i16) -> Self {
        let v = unsafe { (from as *const [i16; 4]).read_unaligned() };
        [v[0], v[1], v[2], v[3], 0, 0, 0, 0]
    }
    #[inline(always)]
    unsafe fn store_half(self, to: *mut i16) {
        unsafe { (to as *mut [i16; 4]).write_unaligned([self[0], self[1], self[2], self[3]]) }
    }
    #[inline(always)]
    unsafe fn load_bytes(from: *const u8) -> Self {
        unsafe { (from as *const [u8; 8]).read_unaligned() }.map(|v| v as i16)
    }
    #[inline(always)]
    unsafe fn store_bytes(self, to: *mut u8) {
        unsafe { (to as *mut [u8; 8]).write_unaligned(self.map(|v| v.clamp(0, 255) as u8)) }
    }
    #[inline(always)]
    unsafe fn splat(v: i16) -> Self {
        [v; 8]
    }
    #[inline(always)]
    unsafe fn add(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].wrapping_add(o[i]))
    }
    #[inline(always)]
    unsafe fn sub(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].wrapping_sub(o[i]))
    }
    #[inline(always)]
    unsafe fn add_saturated(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].saturating_add(o[i]))
    }
    #[inline(always)]
    unsafe fn sub_saturated(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].saturating_sub(o[i]))
    }
    #[inline(always)]
    unsafe fn min(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].min(o[i]))
    }
    #[inline(always)]
    unsafe fn max(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].max(o[i]))
    }
    #[inline(always)]
    unsafe fn abs(self) -> Self {
        self.map(|v| v.wrapping_abs())
    }
    #[inline(always)]
    unsafe fn average(self, o: Self) -> Self {
        std::array::from_fn(|i| ((self[i] as u16 as u32 + o[i] as u16 as u32 + 1) >> 1) as u16 as i16)
    }
    #[inline(always)]
    unsafe fn multiply_high(self, o: Self) -> Self {
        std::array::from_fn(|i| ((self[i] as u16 as u32 * o[i] as u16 as u32) >> 16) as u16 as i16)
    }
    #[inline(always)]
    unsafe fn multiply_low(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i].wrapping_mul(o[i]))
    }
    #[inline(always)]
    unsafe fn multiply_rounded(self, o: Self) -> Self {
        std::array::from_fn(|i| ((self[i] as i32 * o[i] as i32 + (1 << 14)) >> 15) as i16)
    }
    #[inline(always)]
    unsafe fn shift_right<const N: i32>(self) -> Self {
        self.map(|v| v >> N)
    }
    #[inline(always)]
    unsafe fn shift_right_unsigned(self, n: u32) -> Self {
        self.map(|v| (v as u16 >> n) as i16)
    }
    #[inline(always)]
    unsafe fn greater(self, o: Self) -> Self {
        std::array::from_fn(|i| -((self[i] > o[i]) as i16))
    }
    #[inline(always)]
    unsafe fn and(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i] & o[i])
    }
    #[inline(always)]
    unsafe fn xor(self, o: Self) -> Self {
        std::array::from_fn(|i| self[i] ^ o[i])
    }
    #[inline(always)]
    unsafe fn nonzero(self) -> u32 {
        (0..8).map(|i| ((self[i] != 0) as u32) << i).sum()
    }
    #[inline(always)]
    unsafe fn interleave16(self, o: Self) -> (Self, Self) {
        let (a, b) = (self, o);
        ([a[0], b[0], a[1], b[1], a[2], b[2], a[3], b[3]], [a[4], b[4], a[5], b[5], a[6], b[6], a[7], b[7]])
    }
    #[inline(always)]
    unsafe fn interleave32(self, o: Self) -> (Self, Self) {
        let (a, b) = (self, o);
        ([a[0], a[1], b[0], b[1], a[2], a[3], b[2], b[3]], [a[4], a[5], b[4], b[5], a[6], a[7], b[6], b[7]])
    }
    #[inline(always)]
    unsafe fn interleave64(self, o: Self) -> (Self, Self) {
        let (a, b) = (self, o);
        ([a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]], [a[4], a[5], a[6], a[7], b[4], b[5], b[6], b[7]])
    }
    #[inline(always)]
    unsafe fn couple(self, o: Self) -> (Self, Self) {
        (self, o)
    }
    #[inline(always)]
    unsafe fn pair(from: &[i16; 2]) -> [i16; 2] {
        *from
    }
    #[inline(always)]
    unsafe fn multiply((x, y): (Self, Self), pair: [i16; 2]) -> ([i32; 4], [i32; 4]) {
        let at = |i: usize| (x[i] as i32 * pair[0] as i32).wrapping_add(y[i] as i32 * pair[1] as i32);
        (std::array::from_fn(at), std::array::from_fn(|i| at(i + 4)))
    }
    #[inline(always)]
    unsafe fn dot(self, o: Self) -> [i32; 4] {
        std::array::from_fn(|i| (self[2 * i] as i32 * o[2 * i] as i32).wrapping_add(self[2 * i + 1] as i32 * o[2 * i + 1] as i32))
    }
    #[inline(always)]
    unsafe fn long_splat(v: i32) -> [i32; 4] {
        [v; 4]
    }
    #[inline(always)]
    unsafe fn long_add(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
        std::array::from_fn(|i| a[i].wrapping_add(b[i]))
    }
    #[inline(always)]
    unsafe fn long_sub(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
        std::array::from_fn(|i| a[i].wrapping_sub(b[i]))
    }
    #[inline(always)]
    unsafe fn long_shift_right<const N: i32>(a: [i32; 4]) -> [i32; 4] {
        a.map(|v| v >> N)
    }
    #[inline(always)]
    unsafe fn long_shift_right_by(a: [i32; 4], n: u32) -> [i32; 4] {
        a.map(|v| v >> n)
    }
    #[inline(always)]
    unsafe fn narrow(low: [i32; 4], high: [i32; 4]) -> Self {
        std::array::from_fn(|i| (if i < 4 { low[i] } else { high[i - 4] }).clamp(i16::MIN as i32, i16::MAX as i32) as i16)
    }
    #[inline(always)]
    unsafe fn long_sums(a: [i32; 4]) -> [i32; 2] {
        [a.iter().fold(0i32, |s, &v| s.wrapping_add(v)), 0]
    }
    #[inline(always)]
    unsafe fn byte_distances(a: *const u8, b: *const u8) -> [i32; 4] {
        let (a, b) = unsafe { ((a as *const [u8; 16]).read_unaligned(), (b as *const [u8; 16]).read_unaligned()) };
        std::array::from_fn(|i| (0..4).map(|k| (a[4 * i + k] as i32 - b[4 * i + k] as i32).abs()).sum())
    }
    #[inline(always)]
    unsafe fn long_pairs(a: [i32; 4]) -> [i32; 4] {
        [a[0].wrapping_add(a[1]), a[2].wrapping_add(a[3]), 0, 0]
    }
    #[inline(always)]
    unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8) {
        unsafe {
            let [a, b, c, d] = from.map(|p| (p as *const [u8; 16]).read_unaligned());
            let mean = |a: u8, b: u8| ((a as u16 + b as u16 + 1) >> 1) as u8;
            (to as *mut [u8; 16]).write_unaligned(std::array::from_fn(|i| mean(mean(a[i], b[i]), mean(c[i], d[i]))));
        }
    }
}

// ---------------------------------------------------------------- x86_64

#[cfg(target_arch = "x86_64")]
pub(crate) struct Avx2;

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{Avx2, Isa, Lanes};
    use std::arch::x86_64::*;

    impl Isa for Avx2 {
        type Narrow = __m128i;
        type Wide = __m256i;
    }

    /// 128비트와 256비트는 명령 이름만 다르다. 읽기 · 쓰기와 묶음마다의 합만 따로 준다.
    macro_rules! x86_lanes {
        ($vector:ty, $groups:expr, $load:ident, $store:ident, $splat16:ident, $splat32:ident, $add16:ident, $sub16:ident, $adds16:ident, $subs16:ident, $min16:ident, $max16:ident, $abs16:ident,
         $avg16:ident, $mulhi:ident, $srai16:ident, $srl16:ident, $gt16:ident, $eq16:ident, $and:ident, $xor:ident, $packs16:ident, $movemask8:ident,
         $lo16:ident, $hi16:ident, $lo32:ident, $hi32:ident, $lo64:ident, $hi64:ident, $madd:ident, $add32:ident, $sub32:ident, $srai32:ident, $sra32:ident, $packs32:ident,
         $mulhrs:ident, $mullo16:ident, $load_groups:item, $store_groups:item, $load_half:item, $store_half:item, $load_bytes:item, $store_bytes:item, $nonzero:item, $long_sums:item, $byte_distances:item, $long_pairs:item, $average_bytes:item) => {
            impl Lanes for $vector {
                const GROUPS: usize = $groups;
                type Long = $vector;
                type Couple = ($vector, $vector);
                type Pair = $vector;

                #[inline(always)]
                unsafe fn load(from: *const i16) -> Self {
                    unsafe { $load(from as *const $vector) }
                }
                #[inline(always)]
                unsafe fn store(self, to: *mut i16) {
                    unsafe { $store(to as *mut $vector, self) }
                }
                #[inline(always)]
                $load_groups
                #[inline(always)]
                $store_groups
                #[inline(always)]
                $load_half
                #[inline(always)]
                $store_half
                #[inline(always)]
                $load_bytes
                #[inline(always)]
                $store_bytes
                #[inline(always)]
                unsafe fn splat(v: i16) -> Self {
                    unsafe { $splat16(v) }
                }
                #[inline(always)]
                unsafe fn add(self, o: Self) -> Self {
                    unsafe { $add16(self, o) }
                }
                #[inline(always)]
                unsafe fn sub(self, o: Self) -> Self {
                    unsafe { $sub16(self, o) }
                }
                #[inline(always)]
                unsafe fn add_saturated(self, o: Self) -> Self {
                    unsafe { $adds16(self, o) }
                }
                #[inline(always)]
                unsafe fn sub_saturated(self, o: Self) -> Self {
                    unsafe { $subs16(self, o) }
                }
                #[inline(always)]
                unsafe fn min(self, o: Self) -> Self {
                    unsafe { $min16(self, o) }
                }
                #[inline(always)]
                unsafe fn max(self, o: Self) -> Self {
                    unsafe { $max16(self, o) }
                }
                #[inline(always)]
                unsafe fn abs(self) -> Self {
                    unsafe { $abs16(self) }
                }
                #[inline(always)]
                unsafe fn average(self, o: Self) -> Self {
                    unsafe { $avg16(self, o) }
                }
                #[inline(always)]
                unsafe fn multiply_high(self, o: Self) -> Self {
                    unsafe { $mulhi(self, o) }
                }
                #[inline(always)]
                unsafe fn multiply_low(self, o: Self) -> Self {
                    unsafe { $mullo16(self, o) }
                }
                #[inline(always)]
                unsafe fn multiply_rounded(self, o: Self) -> Self {
                    unsafe { $mulhrs(self, o) }
                }
                #[inline(always)]
                unsafe fn shift_right<const N: i32>(self) -> Self {
                    unsafe { $srai16::<N>(self) }
                }
                #[inline(always)]
                unsafe fn shift_right_unsigned(self, n: u32) -> Self {
                    unsafe { $srl16(self, _mm_cvtsi32_si128(n as i32)) }
                }
                #[inline(always)]
                unsafe fn greater(self, o: Self) -> Self {
                    unsafe { $gt16(self, o) }
                }
                #[inline(always)]
                unsafe fn and(self, o: Self) -> Self {
                    unsafe { $and(self, o) }
                }
                #[inline(always)]
                unsafe fn xor(self, o: Self) -> Self {
                    unsafe { $xor(self, o) }
                }
                #[inline(always)]
                $nonzero
                #[inline(always)]
                unsafe fn interleave16(self, o: Self) -> (Self, Self) {
                    unsafe { ($lo16(self, o), $hi16(self, o)) }
                }
                #[inline(always)]
                unsafe fn interleave32(self, o: Self) -> (Self, Self) {
                    unsafe { ($lo32(self, o), $hi32(self, o)) }
                }
                #[inline(always)]
                unsafe fn interleave64(self, o: Self) -> (Self, Self) {
                    unsafe { ($lo64(self, o), $hi64(self, o)) }
                }
                #[inline(always)]
                unsafe fn couple(self, o: Self) -> (Self, Self) {
                    unsafe { ($lo16(self, o), $hi16(self, o)) }
                }
                #[inline(always)]
                unsafe fn pair(from: &[i16; 2]) -> Self {
                    unsafe { $splat32((from as *const [i16; 2] as *const i32).read_unaligned()) }
                }
                #[inline(always)]
                unsafe fn multiply((low, high): (Self, Self), pair: Self) -> (Self, Self) {
                    unsafe { ($madd(low, pair), $madd(high, pair)) }
                }
                #[inline(always)]
                unsafe fn dot(self, o: Self) -> Self {
                    unsafe { $madd(self, o) }
                }
                #[inline(always)]
                unsafe fn long_splat(v: i32) -> Self {
                    unsafe { $splat32(v) }
                }
                #[inline(always)]
                unsafe fn long_add(a: Self, b: Self) -> Self {
                    unsafe { $add32(a, b) }
                }
                #[inline(always)]
                unsafe fn long_sub(a: Self, b: Self) -> Self {
                    unsafe { $sub32(a, b) }
                }
                #[inline(always)]
                unsafe fn long_shift_right<const N: i32>(a: Self) -> Self {
                    unsafe { $srai32::<N>(a) }
                }
                #[inline(always)]
                unsafe fn long_shift_right_by(a: Self, n: u32) -> Self {
                    unsafe { $sra32(a, _mm_cvtsi32_si128(n as i32)) }
                }
                #[inline(always)]
                unsafe fn narrow(low: Self, high: Self) -> Self {
                    unsafe { $packs32(low, high) }
                }
                #[inline(always)]
                $long_sums
                #[inline(always)]
                $byte_distances
                #[inline(always)]
                $long_pairs
                #[inline(always)]
                $average_bytes
            }
        };
    }

    #[inline(always)]
    unsafe fn sum4(v: __m128i) -> i32 {
        unsafe {
            let halves = _mm_add_epi32(v, _mm_unpackhi_epi64(v, v));
            _mm_cvtsi128_si32(_mm_add_epi32(halves, _mm_shuffle_epi32::<1>(halves)))
        }
    }

    x86_lanes!(
        __m128i, 1, _mm_loadu_si128, _mm_storeu_si128, _mm_set1_epi16, _mm_set1_epi32, _mm_add_epi16, _mm_sub_epi16, _mm_adds_epi16, _mm_subs_epi16, _mm_min_epi16, _mm_max_epi16, _mm_abs_epi16,
        _mm_avg_epu16, _mm_mulhi_epu16, _mm_srai_epi16, _mm_srl_epi16, _mm_cmpgt_epi16, _mm_cmpeq_epi16, _mm_and_si128, _mm_xor_si128, _mm_packs_epi16, _mm_movemask_epi8,
        _mm_unpacklo_epi16, _mm_unpackhi_epi16, _mm_unpacklo_epi32, _mm_unpackhi_epi32, _mm_unpacklo_epi64, _mm_unpackhi_epi64, _mm_madd_epi16, _mm_add_epi32, _mm_sub_epi32, _mm_srai_epi32, _mm_sra_epi32, _mm_packs_epi32,
        _mm_mulhrs_epi16, _mm_mullo_epi16,
        unsafe fn load_groups(from: *const i16, _: usize) -> Self {
            unsafe { _mm_loadu_si128(from as *const __m128i) }
        },
        unsafe fn store_groups(self, to: *mut i16, _: usize) {
            unsafe { _mm_storeu_si128(to as *mut __m128i, self) }
        },
        unsafe fn load_half(from: *const i16) -> Self {
            unsafe { _mm_loadl_epi64(from as *const __m128i) }
        },
        unsafe fn store_half(self, to: *mut i16) {
            unsafe { _mm_storel_epi64(to as *mut __m128i, self) }
        },
        unsafe fn load_bytes(from: *const u8) -> Self {
            unsafe { _mm_cvtepu8_epi16(_mm_loadl_epi64(from as *const __m128i)) }
        },
        unsafe fn store_bytes(self, to: *mut u8) {
            unsafe { _mm_storel_epi64(to as *mut __m128i, _mm_packus_epi16(self, self)) }
        },
        unsafe fn nonzero(self) -> u32 {
            unsafe {
                let zero = _mm_cmpeq_epi16(self, _mm_setzero_si128());
                !_mm_movemask_epi8(_mm_packs_epi16(zero, _mm_setzero_si128())) as u32 & 0xFF
            }
        },
        unsafe fn long_sums(a: Self) -> [i32; 2] {
            unsafe { [sum4(a), 0] }
        },
        unsafe fn byte_distances(a: *const u8, b: *const u8) -> Self {
            unsafe { _mm_sad_epu8(_mm_loadu_si128(a as *const __m128i), _mm_loadu_si128(b as *const __m128i)) }
        },
        unsafe fn long_pairs(a: Self) -> [i32; 4] {
            unsafe {
                let sums = _mm_add_epi32(a, _mm_shuffle_epi32::<0b1011_0001>(a));
                [_mm_cvtsi128_si32(sums), _mm_extract_epi32::<2>(sums), 0, 0]
            }
        },
        unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8) {
            unsafe {
                let [a, b, c, d] = from.map(|p| _mm_loadu_si128(p as *const __m128i));
                _mm_storeu_si128(to as *mut __m128i, _mm_avg_epu8(_mm_avg_epu8(a, b), _mm_avg_epu8(c, d)));
            }
        }
    );

    x86_lanes!(
        __m256i, 2, _mm256_loadu_si256, _mm256_storeu_si256, _mm256_set1_epi16, _mm256_set1_epi32, _mm256_add_epi16, _mm256_sub_epi16, _mm256_adds_epi16, _mm256_subs_epi16, _mm256_min_epi16, _mm256_max_epi16, _mm256_abs_epi16,
        _mm256_avg_epu16, _mm256_mulhi_epu16, _mm256_srai_epi16, _mm256_srl_epi16, _mm256_cmpgt_epi16, _mm256_cmpeq_epi16, _mm256_and_si256, _mm256_xor_si256, _mm256_packs_epi16, _mm256_movemask_epi8,
        _mm256_unpacklo_epi16, _mm256_unpackhi_epi16, _mm256_unpacklo_epi32, _mm256_unpackhi_epi32, _mm256_unpacklo_epi64, _mm256_unpackhi_epi64, _mm256_madd_epi16, _mm256_add_epi32, _mm256_sub_epi32, _mm256_srai_epi32, _mm256_sra_epi32, _mm256_packs_epi32,
        _mm256_mulhrs_epi16, _mm256_mullo_epi16,
        unsafe fn load_groups(from: *const i16, step: usize) -> Self {
            unsafe { _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(_mm_loadu_si128(from as *const __m128i)), _mm_loadu_si128(from.add(step) as *const __m128i)) }
        },
        unsafe fn store_groups(self, to: *mut i16, step: usize) {
            unsafe {
                _mm_storeu_si128(to as *mut __m128i, _mm256_castsi256_si128(self));
                _mm_storeu_si128(to.add(step) as *mut __m128i, _mm256_extracti128_si256::<1>(self));
            }
        },
        unsafe fn load_half(from: *const i16) -> Self {
            unsafe { _mm256_zextsi128_si256(_mm_loadl_epi64(from as *const __m128i)) }
        },
        unsafe fn store_half(self, to: *mut i16) {
            unsafe { _mm_storel_epi64(to as *mut __m128i, _mm256_castsi256_si128(self)) }
        },
        unsafe fn load_bytes(from: *const u8) -> Self {
            unsafe { _mm256_cvtepu8_epi16(_mm_loadu_si128(from as *const __m128i)) }
        },
        unsafe fn store_bytes(self, to: *mut u8) {
            unsafe {
                let bytes = _mm256_permute4x64_epi64::<0b1000>(_mm256_packus_epi16(self, self));
                _mm_storeu_si128(to as *mut __m128i, _mm256_castsi256_si128(bytes));
            }
        },
        unsafe fn nonzero(self) -> u32 {
            unsafe {
                let zero = _mm256_cmpeq_epi16(self, _mm256_setzero_si256());
                let bytes = _mm_packs_epi16(_mm256_castsi256_si128(zero), _mm256_extracti128_si256::<1>(zero));
                !_mm_movemask_epi8(bytes) as u32 & 0xFFFF
            }
        },
        unsafe fn long_sums(a: Self) -> [i32; 2] {
            unsafe { [sum4(_mm256_castsi256_si128(a)), sum4(_mm256_extracti128_si256::<1>(a))] }
        },
        unsafe fn byte_distances(a: *const u8, b: *const u8) -> Self {
            unsafe { _mm256_sad_epu8(_mm256_loadu_si256(a as *const __m256i), _mm256_loadu_si256(b as *const __m256i)) }
        },
        unsafe fn long_pairs(a: Self) -> [i32; 4] {
            unsafe {
                let sums = _mm256_add_epi32(a, _mm256_shuffle_epi32::<0b1011_0001>(a));
                let (low, high) = (_mm256_castsi256_si128(sums), _mm256_extracti128_si256::<1>(sums));
                [_mm_cvtsi128_si32(low), _mm_extract_epi32::<2>(low), _mm_cvtsi128_si32(high), _mm_extract_epi32::<2>(high)]
            }
        },
        unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8) {
            unsafe {
                let [a, b, c, d] = from.map(|p| _mm256_loadu_si256(p as *const __m256i));
                _mm256_storeu_si256(to as *mut __m256i, _mm256_avg_epu8(_mm256_avg_epu8(a, b), _mm256_avg_epu8(c, d)));
            }
        }
    );
}

// ---------------------------------------------------------------- aarch64

#[cfg(target_arch = "aarch64")]
pub(crate) struct Neon;

#[cfg(target_arch = "aarch64")]
mod neon {
    use super::{Isa, Lanes, Neon};
    use std::arch::aarch64::*;

    impl Isa for Neon {
        type Narrow = int16x8_t;
        type Wide = int16x8_t;
    }

    impl Lanes for int16x8_t {
        const GROUPS: usize = 1;
        type Long = int32x4_t;
        type Couple = (int16x8_t, int16x8_t);
        type Pair = int16x4_t;

        #[inline(always)]
        unsafe fn load(from: *const i16) -> Self {
            unsafe { vld1q_s16(from) }
        }
        #[inline(always)]
        unsafe fn store(self, to: *mut i16) {
            unsafe { vst1q_s16(to, self) }
        }
        #[inline(always)]
        unsafe fn load_groups(from: *const i16, _: usize) -> Self {
            unsafe { vld1q_s16(from) }
        }
        #[inline(always)]
        unsafe fn store_groups(self, to: *mut i16, _: usize) {
            unsafe { vst1q_s16(to, self) }
        }
        #[inline(always)]
        unsafe fn load_half(from: *const i16) -> Self {
            unsafe { vcombine_s16(vld1_s16(from), vdup_n_s16(0)) }
        }
        #[inline(always)]
        unsafe fn store_half(self, to: *mut i16) {
            unsafe { vst1_s16(to, vget_low_s16(self)) }
        }
        #[inline(always)]
        unsafe fn load_bytes(from: *const u8) -> Self {
            unsafe { vreinterpretq_s16_u16(vmovl_u8(vld1_u8(from))) }
        }
        #[inline(always)]
        unsafe fn store_bytes(self, to: *mut u8) {
            unsafe { vst1_u8(to, vqmovun_s16(self)) }
        }
        #[inline(always)]
        unsafe fn splat(v: i16) -> Self {
            unsafe { vdupq_n_s16(v) }
        }
        #[inline(always)]
        unsafe fn add(self, o: Self) -> Self {
            unsafe { vaddq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn sub(self, o: Self) -> Self {
            unsafe { vsubq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn add_saturated(self, o: Self) -> Self {
            unsafe { vqaddq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn sub_saturated(self, o: Self) -> Self {
            unsafe { vqsubq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn min(self, o: Self) -> Self {
            unsafe { vminq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn max(self, o: Self) -> Self {
            unsafe { vmaxq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn abs(self) -> Self {
            unsafe { vabsq_s16(self) }
        }
        #[inline(always)]
        unsafe fn average(self, o: Self) -> Self {
            unsafe { vreinterpretq_s16_u16(vrhaddq_u16(vreinterpretq_u16_s16(self), vreinterpretq_u16_s16(o))) }
        }
        #[inline(always)]
        unsafe fn multiply_high(self, o: Self) -> Self {
            unsafe {
                let (a, b) = (vreinterpretq_u16_s16(self), vreinterpretq_u16_s16(o));
                let low = vmull_u16(vget_low_u16(a), vget_low_u16(b));
                let high = vmull_high_u16(a, b);
                vreinterpretq_s16_u16(vuzp2q_u16(vreinterpretq_u16_u32(low), vreinterpretq_u16_u32(high)))
            }
        }
        #[inline(always)]
        unsafe fn multiply_low(self, o: Self) -> Self {
            unsafe { vmulq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn multiply_rounded(self, o: Self) -> Self {
            unsafe { vqrdmulhq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn shift_right<const N: i32>(self) -> Self {
            unsafe { vshlq_s16(self, vdupq_n_s16(-(N as i16))) }
        }
        #[inline(always)]
        unsafe fn shift_right_unsigned(self, n: u32) -> Self {
            unsafe { vreinterpretq_s16_u16(vshlq_u16(vreinterpretq_u16_s16(self), vdupq_n_s16(-(n as i16)))) }
        }
        #[inline(always)]
        unsafe fn greater(self, o: Self) -> Self {
            unsafe { vreinterpretq_s16_u16(vcgtq_s16(self, o)) }
        }
        #[inline(always)]
        unsafe fn and(self, o: Self) -> Self {
            unsafe { vandq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn xor(self, o: Self) -> Self {
            unsafe { veorq_s16(self, o) }
        }
        #[inline(always)]
        unsafe fn nonzero(self) -> u32 {
            unsafe {
                const BITS: [u16; 8] = [1, 2, 4, 8, 16, 32, 64, 128];
                vaddvq_u16(vandq_u16(vtstq_s16(self, self), vld1q_u16(BITS.as_ptr()))) as u32
            }
        }
        #[inline(always)]
        unsafe fn interleave16(self, o: Self) -> (Self, Self) {
            unsafe { (vzip1q_s16(self, o), vzip2q_s16(self, o)) }
        }
        #[inline(always)]
        unsafe fn interleave32(self, o: Self) -> (Self, Self) {
            unsafe {
                let (a, b) = (vreinterpretq_s32_s16(self), vreinterpretq_s32_s16(o));
                (vreinterpretq_s16_s32(vzip1q_s32(a, b)), vreinterpretq_s16_s32(vzip2q_s32(a, b)))
            }
        }
        #[inline(always)]
        unsafe fn interleave64(self, o: Self) -> (Self, Self) {
            unsafe {
                let (a, b) = (vreinterpretq_s64_s16(self), vreinterpretq_s64_s16(o));
                (vreinterpretq_s16_s64(vzip1q_s64(a, b)), vreinterpretq_s16_s64(vzip2q_s64(a, b)))
            }
        }
        #[inline(always)]
        unsafe fn pair(from: &[i16; 2]) -> int16x4_t {
            unsafe { vreinterpret_s16_s32(vld1_dup_s32(from as *const [i16; 2] as *const i32)) }
        }
        #[inline(always)]
        unsafe fn couple(self, o: Self) -> (int16x8_t, int16x8_t) {
            (self, o)
        }
        #[inline(always)]
        unsafe fn multiply((x, y): (int16x8_t, int16x8_t), pair: int16x4_t) -> (int32x4_t, int32x4_t) {
            unsafe {
                (
                    vmlal_lane_s16::<1>(vmull_lane_s16::<0>(vget_low_s16(x), pair), vget_low_s16(y), pair),
                    vmlal_high_lane_s16::<1>(vmull_high_lane_s16::<0>(x, pair), y, pair),
                )
            }
        }
        #[inline(always)]
        unsafe fn dot(self, o: Self) -> int32x4_t {
            unsafe { vpaddq_s32(vmull_s16(vget_low_s16(self), vget_low_s16(o)), vmull_high_s16(self, o)) }
        }
        #[inline(always)]
        unsafe fn long_splat(v: i32) -> int32x4_t {
            unsafe { vdupq_n_s32(v) }
        }
        #[inline(always)]
        unsafe fn long_add(a: int32x4_t, b: int32x4_t) -> int32x4_t {
            unsafe { vaddq_s32(a, b) }
        }
        #[inline(always)]
        unsafe fn long_sub(a: int32x4_t, b: int32x4_t) -> int32x4_t {
            unsafe { vsubq_s32(a, b) }
        }
        #[inline(always)]
        unsafe fn long_shift_right<const N: i32>(a: int32x4_t) -> int32x4_t {
            unsafe { vshlq_s32(a, vdupq_n_s32(-N)) }
        }
        #[inline(always)]
        unsafe fn long_shift_right_by(a: int32x4_t, n: u32) -> int32x4_t {
            unsafe { vshlq_s32(a, vdupq_n_s32(-(n as i32))) }
        }
        #[inline(always)]
        unsafe fn narrow(low: int32x4_t, high: int32x4_t) -> Self {
            unsafe { vqmovn_high_s32(vqmovn_s32(low), high) }
        }
        #[inline(always)]
        unsafe fn long_sums(a: int32x4_t) -> [i32; 2] {
            unsafe { [vaddvq_s32(a), 0] }
        }
        #[inline(always)]
        unsafe fn byte_distances(a: *const u8, b: *const u8) -> int32x4_t {
            unsafe { vreinterpretq_s32_u32(vpaddlq_u16(vpaddlq_u8(vabdq_u8(vld1q_u8(a), vld1q_u8(b))))) }
        }
        #[inline(always)]
        unsafe fn long_pairs(a: int32x4_t) -> [i32; 4] {
            unsafe {
                let sums = vpaddq_s32(a, a);
                [vgetq_lane_s32::<0>(sums), vgetq_lane_s32::<1>(sums), 0, 0]
            }
        }
        #[inline(always)]
        unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8) {
            unsafe {
                let [a, b, c, d] = from.map(|p| vld1q_u8(p));
                vst1q_u8(to, vrhaddq_u8(vrhaddq_u8(a, b), vrhaddq_u8(c, d)));
            }
        }
    }
}

// ---------------------------------------------------------------- wasm32

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(crate) struct Simd128;

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod simd128 {
    use super::{Isa, Lanes, Simd128};
    use std::arch::wasm32::*;

    impl Isa for Simd128 {
        type Narrow = v128;
        type Wide = v128;
    }

    impl Lanes for v128 {
        const GROUPS: usize = 1;
        type Long = v128;
        type Couple = (v128, v128);
        type Pair = v128;

        #[inline(always)]
        unsafe fn load(from: *const i16) -> Self {
            unsafe { v128_load(from as *const v128) }
        }
        #[inline(always)]
        unsafe fn store(self, to: *mut i16) {
            unsafe { v128_store(to as *mut v128, self) }
        }
        #[inline(always)]
        unsafe fn load_groups(from: *const i16, _: usize) -> Self {
            unsafe { v128_load(from as *const v128) }
        }
        #[inline(always)]
        unsafe fn store_groups(self, to: *mut i16, _: usize) {
            unsafe { v128_store(to as *mut v128, self) }
        }
        #[inline(always)]
        unsafe fn load_half(from: *const i16) -> Self {
            unsafe { v128_load64_zero(from as *const u64) }
        }
        #[inline(always)]
        unsafe fn store_half(self, to: *mut i16) {
            unsafe { v128_store64_lane::<0>(self, to as *mut u64) }
        }
        #[inline(always)]
        unsafe fn load_bytes(from: *const u8) -> Self {
            unsafe { i16x8_load_extend_u8x8(from) }
        }
        #[inline(always)]
        unsafe fn store_bytes(self, to: *mut u8) {
            unsafe { v128_store64_lane::<0>(u8x16_narrow_i16x8(self, self), to as *mut u64) }
        }
        #[inline(always)]
        unsafe fn splat(v: i16) -> Self {
            i16x8_splat(v)
        }
        #[inline(always)]
        unsafe fn add(self, o: Self) -> Self {
            i16x8_add(self, o)
        }
        #[inline(always)]
        unsafe fn sub(self, o: Self) -> Self {
            i16x8_sub(self, o)
        }
        #[inline(always)]
        unsafe fn add_saturated(self, o: Self) -> Self {
            i16x8_add_sat(self, o)
        }
        #[inline(always)]
        unsafe fn sub_saturated(self, o: Self) -> Self {
            i16x8_sub_sat(self, o)
        }
        #[inline(always)]
        unsafe fn min(self, o: Self) -> Self {
            i16x8_min(self, o)
        }
        #[inline(always)]
        unsafe fn max(self, o: Self) -> Self {
            i16x8_max(self, o)
        }
        #[inline(always)]
        unsafe fn abs(self) -> Self {
            i16x8_abs(self)
        }
        #[inline(always)]
        unsafe fn average(self, o: Self) -> Self {
            u16x8_avgr(self, o)
        }
        #[inline(always)]
        unsafe fn multiply_high(self, o: Self) -> Self {
            let (low, high) = (u32x4_extmul_low_u16x8(self, o), u32x4_extmul_high_u16x8(self, o));
            i16x8_shuffle::<1, 3, 5, 7, 9, 11, 13, 15>(low, high)
        }
        #[inline(always)]
        unsafe fn multiply_low(self, o: Self) -> Self {
            i16x8_mul(self, o)
        }
        #[inline(always)]
        unsafe fn multiply_rounded(self, o: Self) -> Self {
            // x86 에서는 느슨한 판이 명령 하나(포화 판은 다섯)다. 둘 다 -32768 인 칸이 없으므로 값은 같다
            #[cfg(target_feature = "relaxed-simd")]
            return i16x8_relaxed_q15mulr(self, o);
            #[cfg(not(target_feature = "relaxed-simd"))]
            i16x8_q15mulr_sat(self, o)
        }
        #[inline(always)]
        unsafe fn shift_right<const N: i32>(self) -> Self {
            i16x8_shr(self, N as u32)
        }
        #[inline(always)]
        unsafe fn shift_right_unsigned(self, n: u32) -> Self {
            u16x8_shr(self, n)
        }
        #[inline(always)]
        unsafe fn greater(self, o: Self) -> Self {
            i16x8_gt(self, o)
        }
        #[inline(always)]
        unsafe fn and(self, o: Self) -> Self {
            v128_and(self, o)
        }
        #[inline(always)]
        unsafe fn xor(self, o: Self) -> Self {
            v128_xor(self, o)
        }
        #[inline(always)]
        unsafe fn nonzero(self) -> u32 {
            i16x8_bitmask(i16x8_ne(self, i16x8_splat(0))) as u32
        }
        #[inline(always)]
        unsafe fn interleave16(self, o: Self) -> (Self, Self) {
            (i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(self, o), i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(self, o))
        }
        #[inline(always)]
        unsafe fn interleave32(self, o: Self) -> (Self, Self) {
            (i32x4_shuffle::<0, 4, 1, 5>(self, o), i32x4_shuffle::<2, 6, 3, 7>(self, o))
        }
        #[inline(always)]
        unsafe fn interleave64(self, o: Self) -> (Self, Self) {
            (i64x2_shuffle::<0, 2>(self, o), i64x2_shuffle::<1, 3>(self, o))
        }
        #[inline(always)]
        unsafe fn pair(from: &[i16; 2]) -> Self {
            unsafe { v128_load32_splat(from as *const [i16; 2] as *const u32) }
        }
        #[inline(always)]
        unsafe fn couple(self, o: Self) -> (Self, Self) {
            unsafe { self.interleave16(o) }
        }
        #[inline(always)]
        unsafe fn multiply((low, high): (Self, Self), pair: Self) -> (Self, Self) {
            (i32x4_dot_i16x8(low, pair), i32x4_dot_i16x8(high, pair))
        }
        #[inline(always)]
        unsafe fn dot(self, o: Self) -> Self {
            i32x4_dot_i16x8(self, o)
        }
        #[inline(always)]
        unsafe fn long_splat(v: i32) -> Self {
            i32x4_splat(v)
        }
        #[inline(always)]
        unsafe fn long_add(a: Self, b: Self) -> Self {
            i32x4_add(a, b)
        }
        #[inline(always)]
        unsafe fn long_sub(a: Self, b: Self) -> Self {
            i32x4_sub(a, b)
        }
        #[inline(always)]
        unsafe fn long_shift_right<const N: i32>(a: Self) -> Self {
            i32x4_shr(a, N as u32)
        }
        #[inline(always)]
        unsafe fn long_shift_right_by(a: Self, n: u32) -> Self {
            i32x4_shr(a, n)
        }
        #[inline(always)]
        unsafe fn narrow(low: Self, high: Self) -> Self {
            i16x8_narrow_i32x4(low, high)
        }
        #[inline(always)]
        unsafe fn long_sums(a: Self) -> [i32; 2] {
            let halves = i32x4_add(a, i64x2_shuffle::<1, 1>(a, a));
            [i32x4_extract_lane::<0>(halves).wrapping_add(i32x4_extract_lane::<1>(halves)), 0]
        }
        #[inline(always)]
        unsafe fn byte_distances(a: *const u8, b: *const u8) -> Self {
            let (a, b) = unsafe { (v128_load(a as *const v128), v128_load(b as *const v128)) };
            let difference = v128_or(u8x16_sub_sat(a, b), u8x16_sub_sat(b, a));
            u32x4_extadd_pairwise_u16x8(u16x8_extadd_pairwise_u8x16(difference))
        }
        #[inline(always)]
        unsafe fn long_pairs(a: Self) -> [i32; 4] {
            let sums = i32x4_add(a, i32x4_shuffle::<1, 0, 3, 2>(a, a));
            [i32x4_extract_lane::<0>(sums), i32x4_extract_lane::<2>(sums), 0, 0]
        }
        #[inline(always)]
        unsafe fn average_bytes(from: [*const u8; 4], to: *mut u8) {
            unsafe {
                let [a, b, c, d] = from.map(|p| v128_load(p as *const v128));
                v128_store(to as *mut v128, u8x16_avgr(u8x16_avgr(a, b), u8x16_avgr(c, d)));
            }
        }
    }
}
