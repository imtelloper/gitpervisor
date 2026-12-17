//! 변환층 계수 · 부호 있는 정수 문법. 부호기와 복호기가 같은 함수를 돈다.
//!
//! 계수 블록의 자리 정보는 JPEG(ITU-T T.81, 1992) 허프만 모델의 (0 의 개수 RRRR)/EOB 기호를 이진 나무로 바꾼 것이다:
//! [블록 전체가 0?] 다음 계수마다 [EOB?] [앞 0 개수: 0 인가 → 등급 단항 + 가수] [크기 > 1?] [크기 > 2?] [꼬리 Golomb-Rice + 부호].
//! 크기 꼬리의 길이 규칙은 JPEG-LS(ITU-T T.87, 1998)다. 마지막 계수가 블록 끝이면 EOB 를 보내지 않는다(JPEG 과 같다).

use crate::binary_range_coder::{AdaptiveBit, BinaryCoder};
use crate::transform_kernels::LEVEL_MAX;

/// 지그재그 위치 → 주파수 대역 묶음(0 = DC).
pub(crate) const FREQUENCY_BAND: [u8; 64] = {
    let mut b = [5u8; 64];
    let mut k = 0;
    while k < 64 {
        b[k] = if k == 0 {
            0
        } else if k < 3 {
            1
        } else if k < 6 {
            2
        } else if k < 10 {
            3
        } else if k < 21 {
            4
        } else {
            5
        };
        k += 1;
    }
    b
};

/// 인코더 결정용 블록 비트 추정 [빈 블록, 상수, × 0 아닌 수, × Σ bitlen(|l|), × 끝 앞 0 의 수] — (계수 종류, 화면내) 별.
/// 이 문법의 실제 적응 비용을 화면 녹화 240만 블록에 최소제곱으로 맞춘 값(시제품 측정).
pub(crate) const ESTIMATED_BLOCK_BITS: [[f32; 5]; 6] = [
    [1.22, 2.21, 1.42, 2.26, 0.35],
    [3.33, 3.81, 1.17, 1.83, 0.71],
    [0.58, 1.53, 1.0, 2.95, 0.27],
    [1.52, 1.73, 1.15, 2.25, 0.39],
    [0.38, 3.3, 2.3, 1.9, 0.19],
    [1.87, 3.35, 2.16, 1.58, 0.24],
];

/// n x n 지그재그 순서: 순번 → 행 우선 자리(JPEG 1992 의 지그재그).
const fn zigzag_order<const N: usize>(n: i32) -> [usize; N] {
    let mut order = [0usize; N];
    let (mut x, mut y) = (0i32, 0i32);
    let mut k = 0;
    while k < N {
        order[k] = (y * n + x) as usize;
        if (x + y) % 2 == 0 {
            if x == n - 1 {
                y += 1
            } else if y == 0 {
                x += 1
            } else {
                x += 1;
                y -= 1
            }
        } else if y == n - 1 {
            x += 1
        } else if x == 0 {
            y += 1
        } else {
            x -= 1;
            y += 1
        }
        k += 1;
    }
    order
}

pub(crate) const ZIGZAG4: [usize; 16] = zigzag_order::<16>(4);
pub(crate) const ZIGZAG8: [usize; 64] = zigzag_order::<64>(8);
pub(crate) const ZIGZAG16: [usize; 256] = zigzag_order::<256>(16);

/// 행 우선 자리 → 지그재그 순번.
const fn zigzag_positions<const N: usize>(order: &[usize; N]) -> [u8; N] {
    let mut position = [0u8; N];
    let mut k = 0;
    while k < N {
        position[order[k]] = k as u8;
        k += 1;
    }
    position
}

pub(crate) const ZIGZAG_POSITION8: [u8; 64] = zigzag_positions(&ZIGZAG8);
pub(crate) const ZIGZAG_POSITION16: [u8; 256] = zigzag_positions(&ZIGZAG16);
pub(crate) const ZIGZAG_POSITION4: [u8; 16] = zigzag_positions(&ZIGZAG4);

/// 4x4 지그재그 위치 → 같은 주파수 자리의 8x8 지그재그 위치(4점 기저 u 의 주파수 = 8점 기저 2u).
pub(crate) const ZIGZAG4_TO_ZIGZAG8: [u8; 16] = {
    let mut table = [0u8; 16];
    let mut k = 0;
    while k < 16 {
        let p = ZIGZAG4[k];
        table[k] = ZIGZAG_POSITION8[(p / 4 * 2) * 8 + (p % 4) * 2];
        k += 1;
    }
    table
};

/// 16x16 지그재그 위치 → 같은 주파수 자리의 8x8 지그재그 위치(문맥 · 이웃 크기 표를 8x8 과 같이 쓰려고).
pub(crate) const ZIGZAG16_TO_ZIGZAG8: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut k = 0;
    while k < 256 {
        let p = ZIGZAG16[k];
        table[k] = ZIGZAG_POSITION8[(p / 16 / 2) * 8 + (p % 16) / 2];
        k += 1;
    }
    table
};

pub(crate) const IDENTITY8: [u8; 64] = {
    let mut table = [0u8; 64];
    let mut k = 0;
    while k < 64 {
        table[k] = k as u8;
        k += 1;
    }
    table
};

/// 크기 꼬리(|수준값| - 3)의 Golomb-Rice 길이 상태 — JPEG-LS(ITU-T T.87, 1998)의 A · N 과 같다: 꼬리 값의 합과 개수.
#[derive(Clone, Copy)]
pub(crate) struct RiceTailState {
    sum: u32,
    count: u32,
}

impl RiceTailState {
    /// JPEG-LS 의 8비트 시작값(A = 4, N = 1).
    const START: RiceTailState = RiceTailState { sum: 4, count: 1 };
    /// N 이 이 값이 되면 A · N 을 반으로(JPEG-LS 의 RESET).
    const RESET: u32 = 64;

    /// N · 2^k ≥ A 인 가장 작은 k(꼬리 값 < 2^14 라 A < N · 2^14 — 14 를 넘지 않는다).
    #[inline(always)]
    fn parameter(&self) -> u32 {
        let mut k = 0;
        while (self.count << k) < self.sum && k < RICE_TAIL_ESCAPE_BITS {
            k += 1;
        }
        k
    }

    #[inline(always)]
    fn learn(&mut self, tail: u32) {
        self.sum += tail;
        self.count += 1;
        if self.count == Self::RESET {
            self.sum >>= 1;
            self.count >>= 1;
        }
    }
}

/// 꼬리 몫(tail >> k)을 단항으로 이만큼 쓰면 그 뒤는 꼬리 값 전체를 고정 폭으로 쓴다(JPEG-LS 의 LIMIT 과 같은 탈출).
const RICE_TAIL_UNARY_LIMIT: u32 = 16;
const RICE_TAIL_ESCAPE_BITS: u32 = 14;
/// 크기 ≥ 3 의 꼬리 = |수준값| - 3.
const RICE_TAIL_BASE: u32 = 3;

/// 초기화 장의 적응 확률 시작값(`initial_probability_table` 형식). 적응 비트의 차례는 `TransformModel::tables_mut`.
static TRANSFORM_INITIAL_PROBABILITIES: &[u8] = include_bytes!("transform_initial_probabilities.bin");

/// 변환층 문법의 적응 상태. 장이 넘어가도 이어진다(가로 띠는 모두 장 시작 상태에서 출발한다).
#[derive(Clone, Copy)]
pub(crate) struct TransformModel {
    /// 문맥 = (왼쪽 MB, 위 MB) 가 각각 그랬나 — 아래 네 칸짜리 표가 모두 같다
    pub(crate) skip: [AdaptiveBit; 4],
    pub(crate) intra: [AdaptiveBit; 4],
    pub(crate) t16: [AdaptiveBit; 2],
    /// 인터 MB 의 밝기 8x8 이 4x4 넷으로 나뉘었나 — 문맥 = 같은 MB 의 앞 8x8 이 나뉘었나
    pub(crate) split4: [AdaptiveBit; 2],
    pub(crate) weighted_prediction: AdaptiveBit,
    /// 부화소 벡터의 인터 MB 가 색을 8탭으로 예측하나(아니면 쌍선형)
    pub(crate) sharp_chroma_prediction: AdaptiveBit,
    /// 인터 MB 의 벡터가 장 벡터 목록에서 왔나
    pub(crate) vector_from_list: [AdaptiveBit; 4],
    /// 목록 번호의 고정 이진 나무(깊이 2) 마디: 첫 비트, 첫 비트가 0 · 1 일 때의 둘째 비트 — 문맥 = 왼쪽 MB 가 쓴 번호(0..=3, 아니면 4)
    pub(crate) vector_list_index: [[AdaptiveBit; 3]; 5],
    /// 인터 MB 가 8x8 칸마다 벡터를 쓰나
    pub(crate) four_vectors: [AdaptiveBit; 4],
    /// 인터 MB 에 잔차가 있나(H.263 의 COD 다음 CBP 와 같은 정보)
    pub(crate) inter_residual: [AdaptiveBit; 4],
    /// 참조 번호의 고정 이진 나무(깊이 2) 마디 — 문맥 = 왼쪽 MB 의 참조 번호(아니면 `TRANSFORM_REFERENCES_MAX`)
    pub(crate) reference_index: [[AdaptiveBit; 3]; crate::transform_layer::TRANSFORM_REFERENCES_MAX + 1],
    /// 부호 있는 정수: 0 = 벡터 x, 1 = 벡터 y, 2 = 밝기 보상 배율, 3 = 밝기 보상 오프셋
    signed_zero: [AdaptiveBit; 4],
    signed_length: [AdaptiveBit; 64],
    /// (종류, 화면내) x 이웃 블록 둘이 부호화됐나
    empty_block: [AdaptiveBit; 8 * 4],
    end_of_block: [AdaptiveBit; 8 * 6 * 3 * 3],
    run_is_zero: [AdaptiveBit; 8 * 6 * 4],
    run_category: [AdaptiveBit; 4 * 6 * 4],
    run_mantissa: [AdaptiveBit; 4 * 10],
    /// |수준값| > 1, > 2 — 문맥 (종류, 대역 묶음, 앞 계수 · 이웃 크기)
    magnitude_above_one: [AdaptiveBit; 4 * 3 * 4],
    magnitude_above_two: [AdaptiveBit; 4 * 3 * 4],
    /// (성분 밝기 · 색, 주파수 대역)
    magnitude_tail: [RiceTailState; 2 * 6],
}

impl TransformModel {
    /// 초기화 장의 시작값: 코드에 박은 고정 초기 표.
    pub(crate) fn new() -> TransformModel {
        let mut model = TransformModel::untrained();
        crate::initial_probability_table::load_initial_probabilities(TRANSFORM_INITIAL_PROBABILITIES, &mut model.tables_mut());
        model
    }

    pub(crate) fn untrained() -> TransformModel {
        let even = AdaptiveBit::EVEN;
        TransformModel {
            skip: [even; 4],
            intra: [even; 4],
            t16: [even; 2],
            split4: [even; 2],
            weighted_prediction: even,
            sharp_chroma_prediction: even,
            vector_from_list: [even; 4],
            vector_list_index: [[even; 3]; 5],
            inter_residual: [even; 4],
            reference_index: [[even; 3]; crate::transform_layer::TRANSFORM_REFERENCES_MAX + 1],
            four_vectors: [even; 4],
            signed_zero: [even; 4],
            signed_length: [even; 64],
            empty_block: [even; 8 * 4],
            end_of_block: [even; 8 * 6 * 3 * 3],
            run_is_zero: [even; 8 * 6 * 4],
            run_category: [even; 4 * 6 * 4],
            run_mantissa: [even; 4 * 10],
            magnitude_above_one: [even; 4 * 3 * 4],
            magnitude_above_two: [even; 4 * 3 * 4],
            magnitude_tail: [RiceTailState::START; 2 * 6],
        }
    }

    /// 적응 비트 표 전부, 초기 표의 차례로(꼬리 길이 상태는 적응 비트가 아니라 빠진다).
    pub(crate) fn tables_mut(&mut self) -> [&mut [AdaptiveBit]; 20] {
        [
            &mut self.skip,
            &mut self.intra,
            &mut self.t16,
            &mut self.split4,
            std::slice::from_mut(&mut self.weighted_prediction),
            std::slice::from_mut(&mut self.sharp_chroma_prediction),
            &mut self.vector_from_list,
            self.vector_list_index.as_flattened_mut(),
            &mut self.four_vectors,
            &mut self.inter_residual,
            &mut self.signed_zero,
            &mut self.signed_length,
            &mut self.empty_block,
            &mut self.end_of_block,
            &mut self.run_is_zero,
            &mut self.run_category,
            &mut self.run_mantissa,
            &mut self.magnitude_above_one,
            &mut self.magnitude_above_two,
            self.reference_index.as_flattened_mut(),
        ]
    }
}

/// 양의 정수 v(≥ 1): 등급 c = ⌊log2 v⌋ 를 단항(문맥 `category[i]`), 등급 아래 비트는 맨 위 하나만 문맥 `mantissa[c]`, 나머지는 반반.
/// c 는 `max_category` 에서 자른다 — 그 이상은 표현 못 하므로 부호기 쪽이면 버그, 복호기 쪽이면 손상이다(`corrupt`).
fn code_category<C: BinaryCoder>(coder: &mut C, category: &mut [AdaptiveBit], mantissa: &mut [AdaptiveBit], v: u32, max_category: u32, corrupt: &mut bool) -> u32 {
    let wanted = 31 - v.max(1).leading_zeros();
    if wanted > max_category {
        *corrupt = true;
    }
    let mut c = 0u32;
    while c < max_category {
        if !coder.code_adaptive(&mut category[(c as usize).min(category.len() - 1)], c < wanted) {
            break;
        }
        c += 1;
    }
    let mut r = 1u32;
    for i in (0..c).rev() {
        let bit = (v >> i) & 1 == 1;
        let coded = if i + 1 == c { coder.code_adaptive(&mut mantissa[(c as usize).min(mantissa.len() - 1)], bit) } else { coder.code_even(bit) };
        r = (r << 1) | coded as u32;
    }
    r
}

/// 계수 하나의 크기와 부호. |v| > 1 · > 2 는 적응 비트, 그 위의 꼬리(|v| - 3)는 Golomb-Rice(JPEG-LS 길이 규칙, 문맥 = 성분 · 대역):
/// 몫은 반반 비트 단항, 나머지 k 비트와 부호는 한 번의 여러 비트 쓰기다. 반환 = 부호 있는 수준값(복호기는 읽은 값).
#[inline(always)]
fn code_magnitude_and_sign<C: BinaryCoder>(coder: &mut C, m: &mut TransformModel, context: usize, tail_context: usize, v: i32, corrupt: &mut bool) -> i32 {
    let magnitude = v.unsigned_abs();
    let negative = v < 0;
    if !coder.code_adaptive(&mut m.magnitude_above_one[context], magnitude > 1) {
        return if coder.code_even(negative) { -1 } else { 1 };
    }
    if !coder.code_adaptive(&mut m.magnitude_above_two[context], magnitude > 2) {
        return if coder.code_even(negative) { -2 } else { 2 };
    }
    let state = &mut m.magnitude_tail[tail_context];
    let k = state.parameter();
    let tail = magnitude.wrapping_sub(RICE_TAIL_BASE);
    let quotient = tail >> k;
    let mut ones = 0;
    while ones < RICE_TAIL_UNARY_LIMIT && coder.code_even(ones < quotient) {
        ones += 1;
    }
    let (tail, negative) = if ones < RICE_TAIL_UNARY_LIMIT {
        let low = coder.code_bits(((tail & ((1 << k) - 1)) << 1) | negative as u32, k + 1);
        ((ones << k) | (low >> 1), low & 1 == 1)
    } else {
        let field = coder.code_bits((tail << 1) | negative as u32, RICE_TAIL_ESCAPE_BITS + 1);
        (field >> 1, field & 1 == 1)
    };
    let magnitude = tail + RICE_TAIL_BASE;
    if magnitude > LEVEL_MAX {
        *corrupt = true;
        return 0;
    }
    state.learn(tail);
    if negative {
        -(magnitude as i32)
    } else {
        magnitude as i32
    }
}

/// 계수 블록 하나(지그재그 순 수준값 `levels`). 반환 = (0 아닌 계수 수, 마지막 0 아닌 계수 자리 + 1).
/// 부호기는 `levels` 를 읽기만 하고, 복호기는 0 으로 비워 둔 `levels` 에 읽은 계수만 적는다.
/// kind: 0 밝기 8x8, 1 밝기 4x4, 2 밝기 16x16, 3 색 16x16. component: 0 밝기, 1 색. neighbours: 왼쪽 · 위 블록의 같은 주파수 크기(min 2) 합. coded_neighbours: 왼쪽이 부호화됐나 + 2 · 위가 부호화됐나.
/// to_zigzag8: 이 블록의 지그재그 위치 → 8x8 지그재그 위치.
#[allow(clippy::too_many_arguments)]
pub(crate) fn code_coefficient_block<C: BinaryCoder>(
    coder: &mut C,
    m: &mut TransformModel,
    kind: usize,
    component: usize,
    intra: usize,
    levels: &mut [i32],
    neighbours: &[u8; 64],
    coded_neighbours: usize,
    to_zigzag8: &[u8],
    corrupt: &mut bool,
) -> (u32, usize) {
    let n = levels.len();
    // 부호기: 다음 0 아닌 자리를 찾는다(복호기에는 0 이라 쓰지 않는다)
    let next_nonzero = |levels: &[i32], from: usize| -> usize {
        if C::ENCODES {
            levels[from..].iter().position(|&v| v != 0).map_or(n, |k| from + k)
        } else {
            n
        }
    };
    let context_kind = kind * 2 + intra;
    let first_nonzero = next_nonzero(levels, 0);
    // 블록 전체가 0 인가(JPEG 의 블록 첫 EOB, H.261 의 CBP 비트와 같은 정보)
    if coder.code_adaptive(&mut m.empty_block[context_kind * 4 + coded_neighbours], first_nonzero == n) {
        return (0, 0);
    }
    let mut count = 0u32;
    let mut position = 0usize;
    let mut next = first_nonzero;
    let mut previous_magnitude = 0usize;
    while position < n {
        let k8 = to_zigzag8[position] as usize;
        let band = FREQUENCY_BAND[k8] as usize;
        let neighbour_magnitude = (neighbours[k8] as usize).min(3);
        if count > 0 {
            let context = ((context_kind * 6 + band) * 3 + previous_magnitude) * 3 + neighbour_magnitude.min(2);
            if coder.code_adaptive(&mut m.end_of_block[context], next == n) {
                break;
            }
        }
        let run = (next.min(n - 1) - position) as u32;
        let has_run = coder.code_adaptive(&mut m.run_is_zero[(context_kind * 6 + band) * 4 + neighbour_magnitude], run > 0);
        let run = if has_run {
            let base = (kind * 6 + band) * 4;
            code_category(coder, &mut m.run_category[base..base + 4], &mut m.run_mantissa[kind * 10..kind * 10 + 10], run, 8, corrupt) as usize
        } else {
            0
        };
        position += run;
        if position >= n {
            *corrupt = true;
            return (count, n);
        }
        // 크기 문맥 = (종류, 대역 묶음, 블록 안 앞 계수 크기 + 이웃 블록 같은 주파수 크기 묶음), 꼬리 문맥 = (성분, 대역)
        let k8 = to_zigzag8[position] as usize;
        let magnitude_context = (previous_magnitude.min(3) + neighbours[k8] as usize).min(3);
        let band_group = (FREQUENCY_BAND[k8] as usize).min(5) / 2;
        let context = (kind * 3 + band_group) * 4 + magnitude_context;
        let tail_context = component * 6 + FREQUENCY_BAND[k8] as usize;
        let value = code_magnitude_and_sign(coder, m, context, tail_context, levels[position], corrupt);
        if value == 0 {
            return (count, n);
        }
        levels[position] = value;
        count += 1;
        previous_magnitude = (value.unsigned_abs() as usize).min(2);
        position += 1;
        next = next_nonzero(levels, position);
    }
    (count, position)
}

/// 부호 있는 정수(0 여부 · 부호 · 지수 골롬). 벡터 차분(문맥 0, 1)과 밝기 보상 배율 · 오프셋(2, 3).
pub(crate) fn code_signed<C: BinaryCoder>(coder: &mut C, m: &mut TransformModel, context: usize, d: i32, corrupt: &mut bool) -> i32 {
    if !coder.code_adaptive(&mut m.signed_zero[context], d != 0) {
        return 0;
    }
    let negative = coder.code_even(d < 0);
    let v = d.unsigned_abs().max(1);
    let bits = 31 - v.leading_zeros();
    let mut n = 0u32;
    loop {
        if n >= 15 {
            *corrupt = true;
            break;
        }
        if !coder.code_adaptive(&mut m.signed_length[context * 16 + n as usize], n < bits) {
            break;
        }
        n += 1;
    }
    let mut r = 1u32;
    for i in (0..n).rev() {
        r = (r << 1) | coder.code_even((v >> i) & 1 == 1) as u32;
    }
    if negative {
        -(r as i32)
    } else {
        r as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary_range_coder::{RangeDecoder, RangeEncoder};

    fn random_blocks(seed: &mut u32, count: usize) -> Vec<(usize, Vec<i32>)> {
        let mut next = move |range: u32| {
            *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (*seed >> 8) % range
        };
        (0..count)
            .map(|b| {
                let n = if b % 3 == 0 { 256 } else { 64 };
                let levels = (0..n)
                    .map(|_| {
                        let magnitude = match next(40) {
                            0..=27 => 0,
                            28..=33 => 1 + next(3),
                            34..=38 => 3 + next(60),
                            // 꼬리 탈출 경로(몫 ≥ 16)와 최대값
                            _ => [LEVEL_MAX, 3 + next(LEVEL_MAX - 2), 1000 + next(3000)][next(3) as usize],
                        } as i32;
                        if next(2) == 0 { -magnitude } else { magnitude }
                    })
                    .collect();
                (n, levels)
            })
            .collect()
    }

    #[test]
    fn coefficient_blocks_with_long_rice_tails_and_the_largest_level_round_trip() {
        let mut seed = 12345;
        let blocks = random_blocks(&mut seed, 600);
        let neighbours = [1u8; 64];
        let to_zigzag8 = |n: usize| -> &'static [u8] { if n == 256 { &ZIGZAG16_TO_ZIGZAG8 } else { &IDENTITY8 } };
        let mut encoder = RangeEncoder::new(Vec::new());
        let mut model = TransformModel::new();
        let mut corrupt = false;
        let mut written = Vec::new();
        for (b, (n, levels)) in blocks.iter().enumerate() {
            let mut levels = levels.clone();
            written.push(code_coefficient_block(&mut encoder, &mut model, if *n == 256 { 2 } else { 0 }, b % 2, b % 2, &mut levels, &neighbours, b % 3, to_zigzag8(*n), &mut corrupt));
        }
        assert!(!corrupt);
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        let mut model = TransformModel::new();
        for (b, (n, levels)) in blocks.iter().enumerate() {
            let mut read = vec![0i32; *n];
            let result = code_coefficient_block(&mut decoder, &mut model, if *n == 256 { 2 } else { 0 }, b % 2, b % 2, &mut read, &neighbours, b % 3, to_zigzag8(*n), &mut corrupt);
            assert_eq!(&read, levels, "block {b}");
            assert_eq!(result, written[b]);
        }
        assert!(!corrupt && decoder.has_no_trailing_bytes());
        // 아무 바이트나 풀어도 멈추거나 넘치지 않고, 읽은 크기는 LEVEL_MAX 를 넘지 않는다
        for trial in 0..300 {
            let garbage: Vec<u8> = (0..64 + trial).map(|i| ((i as u32).wrapping_mul(2654435761) ^ (trial as u32 * 40503)) as u8).collect();
            let mut decoder = RangeDecoder::new(&garbage);
            let mut model = TransformModel::new();
            let mut corrupt = false;
            for b in 0..40 {
                let n = if b % 3 == 0 { 256 } else { 64 };
                let mut read = vec![0i32; n];
                code_coefficient_block(&mut decoder, &mut model, if n == 256 { 2 } else { 0 }, 0, 0, &mut read, &neighbours, 0, to_zigzag8(n), &mut corrupt);
                assert!(read.iter().all(|v| v.unsigned_abs() <= LEVEL_MAX));
                if corrupt {
                    break;
                }
            }
        }
    }
}
