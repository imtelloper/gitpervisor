//! 변환층 계수 · 부호 있는 정수 문법. 부호기와 복호기가 같은 함수를 돈다.
//!
//! 계수 블록의 자리 정보는 JPEG(ITU-T T.81, 1992) 부록 F.1.4 산술 부호화 모드의 AC 문법이다:
//! [블록 전체가 0?] 다음 0 아닌 계수 뒤마다 [EOB?], 그 뒤 자리마다 [0 이 아닌가?] 를 0 아닌 자리가 나올 때까지(최대
//! `POSITION_FLAGS_MAX` 자리 — 그래도 0 이면 남은 0 개수를 T.81 허프만 모델의 RRRR 처럼 [0 인가?] + 등급 단항 + 가수로), 그 계수의
//! [크기 > 1?] [크기 > 2?] [꼬리 Golomb-Rice + 부호]. 문맥은 T.81 처럼 자리(8x8 지그재그 순번, `POSITION_CONTEXT_START`)에, 이웃 블록의 같은
//! 주파수 크기와 블록 안 바로 앞 계수의 크기를 더한다. 블록 끝 자리는 [EOB?] 가 아니라고 한 뒤라 0 이 아님이 정해져 있어 쓰지 않고,
//! 마지막 계수가 블록 끝이면 EOB 를 보내지 않는다(JPEG 과 같다). 크기 꼬리의 길이 규칙은 JPEG-LS(ITU-T T.87, 1998)다.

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
/// 0 개수를 등급으로 한 번에 싣던 앞 문법의 실제 적응 비용을 화면 녹화 240만 블록에 최소제곱으로 맞춘 값이다. 자리 플래그 문법으로
/// 바꾼 뒤 다시 맞추지 않았다 — 결정의 비용 비교에만 쓰이고 싣는 값은 바꾸지 않는다.
pub(crate) const ESTIMATED_BLOCK_BITS: [[f32; 5]; 6] = [
    [1.22, 2.21, 1.42, 2.26, 0.35],
    [3.33, 3.81, 1.17, 1.83, 0.71],
    [0.58, 1.53, 1.0, 2.95, 0.27],
    [1.52, 1.73, 1.15, 2.25, 0.39],
    [0.38, 3.3, 2.3, 1.9, 0.19],
    [1.87, 3.35, 2.16, 1.58, 0.24],
];

/// 자리 문맥 칸의 종류(0 밝기 8x8 · 1 밝기 4x4 · 2 밝기 16x16 · 3 색 — 화면 프로필은 16x16, 동영상 프로필은 반 해상도 잔차 8x8)마다 시작 — 칸 = 8x8 지그재그 자리(4x4 는 제 자리 16, 16x16 은
/// 같은 주파수의 8x8 자리). 화면내 여부는 가르지 않는다. 블록 자체의 자리(16x16 은 256칸) x 화면내로 가른 표는 85KB 라 모델을 값으로
/// 옮기지 못하고 L1 캐시를 넘어 복호가 느려졌다 — 그보다 조금 덜 줄지만 표를 15KB 로 둔다.
const POSITION_CONTEXT_START: [usize; 4] = [0, 64, 64 + 16, 64 + 16 + 64];
const POSITION_CONTEXTS: usize = 64 + 16 + 64 + 64;
/// 0 이 이어질 때 자리마다 [0 이 아닌가?] 를 쓰는 자리 수. 긴 0 줄까지 자리마다 쓰면 블록당 적응 비트가 3할 늘어 복호 일이 커진다.
const POSITION_FLAGS_MAX: usize = 8;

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
/// 동영상 프로필(색 잔차 반 해상도)의 표 — 같은 차례 · 같은 비트 수를 그 프로필의 부호기로 개발용 장면 첫 장에서 센 것
/// (`train_video_transform_initial_probabilities`). stc2 비트열의 일부다(2026-12-23 얼림 — 얼릴 때 다시 만든 표가 이것과 바이트까지 같았다). 바꾸면 비트열이 바뀐다(§4.6).
static TRANSFORM_INITIAL_PROBABILITIES_VIDEO: &[u8] = include_bytes!("transform_initial_probabilities_video.bin");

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
    /// 밝기 보상 값의 부호: 0 = 배율, 1 + (배율 − 64 가 0 · 양 · 음) = 오프셋
    weight_sign: [AdaptiveBit; 4],
    /// (종류, 화면내) x 이웃 블록 둘이 부호화됐나
    empty_block: [AdaptiveBit; 8 * 4],
    /// 자리 칸 x 이웃 같은 주파수 크기(min 2) x 바로 앞 계수 크기(1 · 2 이상)
    end_of_block: [AdaptiveBit; POSITION_CONTEXTS * 3 * 2],
    /// 자리 칸 x 이웃 같은 주파수 크기(min 3) x 바로 앞 계수 크기(0 · 1 · 2 이상)
    coefficient_is_nonzero: [AdaptiveBit; POSITION_CONTEXTS * 4 * 3],
    /// 자리 플래그 뒤 남은 0 개수: [0 인가?] (종류, 화면내, 대역, 이웃 크기), 등급 (종류, 대역), 가수 (종류, 등급)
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
    /// 초기화 장의 시작값: 코드에 박은 고정 초기 표(프로필마다 하나).
    pub(crate) fn new(profile: crate::ScreenCodecProfile) -> TransformModel {
        let mut model = TransformModel::untrained();
        crate::initial_probability_table::load_initial_probabilities(initial_probabilities(profile), crate::initial_probability_table::TRAINED_OBSERVATIONS, &mut model.tables_mut());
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
            weight_sign: [even; 4],
            empty_block: [even; 8 * 4],
            end_of_block: [even; POSITION_CONTEXTS * 3 * 2],
            coefficient_is_nonzero: [even; POSITION_CONTEXTS * 4 * 3],
            run_is_zero: [even; 8 * 6 * 4],
            run_category: [even; 4 * 6 * 4],
            run_mantissa: [even; 4 * 10],
            magnitude_above_one: [even; 4 * 3 * 4],
            magnitude_above_two: [even; 4 * 3 * 4],
            magnitude_tail: [RiceTailState::START; 2 * 6],
        }
    }

    /// 적응 비트 표 전부, 초기 표의 차례로(꼬리 길이 상태는 적응 비트가 아니라 빠진다).
    pub(crate) fn tables_mut(&mut self) -> [&mut [AdaptiveBit]; 22] {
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
            &mut self.weight_sign,
            &mut self.empty_block,
            &mut self.end_of_block,
            &mut self.coefficient_is_nonzero,
            &mut self.run_is_zero,
            &mut self.run_category,
            &mut self.run_mantissa,
            &mut self.magnitude_above_one,
            &mut self.magnitude_above_two,
            self.reference_index.as_flattened_mut(),
        ]
    }
}

fn initial_probabilities(profile: crate::ScreenCodecProfile) -> &'static [u8] {
    match profile {
        crate::ScreenCodecProfile::Screen => TRANSFORM_INITIAL_PROBABILITIES,
        // 큰 블록 프로필은 이 변환층을 쓰지 않는다
        crate::ScreenCodecProfile::Video | crate::ScreenCodecProfile::LargeBlock => TRANSFORM_INITIAL_PROBABILITIES_VIDEO,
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
/// kind: 0 밝기 8x8, 1 밝기 4x4, 2 밝기 16x16, 3 색(16x16 또는 동영상 프로필의 반 해상도 잔차 8x8). component: 0 밝기, 1 색. neighbours: 왼쪽 · 위 블록의 같은 주파수 크기(min 2) 합. coded_neighbours: 왼쪽이 부호화됐나 + 2 · 위가 부호화됐나.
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
    // 부호기: 마지막 0 아닌 자리 + 1(복호기에는 0 이라 쓰지 않는다)
    let end = if C::ENCODES { levels.iter().rposition(|&v| v != 0).map_or(0, |k| k + 1) } else { 0 };
    let context_kind = kind * 2 + intra;
    // 블록 전체가 0 인가(JPEG 의 블록 첫 EOB, H.261 의 CBP 비트와 같은 정보)
    if coder.code_adaptive(&mut m.empty_block[context_kind * 4 + coded_neighbours], end == 0) {
        return (0, 0);
    }
    let cells = POSITION_CONTEXT_START[kind];
    let cell_of: &[u8] = if kind == 1 { &IDENTITY8 } else { to_zigzag8 };
    let mut count = 0u32;
    let mut position = 0usize;
    let mut previous_magnitude = 0usize;
    while position < n {
        if count > 0 {
            let neighbour = (neighbours[to_zigzag8[position] as usize] as usize).min(2);
            if coder.code_adaptive(&mut m.end_of_block[((cells + cell_of[position] as usize) * 3 + neighbour) * 2 + previous_magnitude - 1], position >= end) {
                break;
            }
        }
        // 0 인 자리를 하나씩 건넌다. 블록 끝 자리는 0 이 아님이 정해져 있다
        let mut previous = previous_magnitude;
        let mut flags = 0;
        let mut found = false;
        while position + 1 < n && flags < POSITION_FLAGS_MAX {
            let neighbour = (neighbours[to_zigzag8[position] as usize] as usize).min(3);
            if coder.code_adaptive(&mut m.coefficient_is_nonzero[((cells + cell_of[position] as usize) * 4 + neighbour) * 3 + previous], levels[position] != 0) {
                found = true;
                break;
            }
            position += 1;
            previous = 0;
            flags += 1;
        }
        if !found && position + 1 < n {
            let rest = if C::ENCODES { levels[position..].iter().position(|&v| v != 0).unwrap_or(0) as u32 } else { 0 };
            let k8 = to_zigzag8[position] as usize;
            let band = FREQUENCY_BAND[k8] as usize;
            if coder.code_adaptive(&mut m.run_is_zero[(context_kind * 6 + band) * 4 + (neighbours[k8] as usize).min(3)], rest > 0) {
                let base = (kind * 6 + band) * 4;
                position += code_category(coder, &mut m.run_category[base..base + 4], &mut m.run_mantissa[kind * 10..kind * 10 + 10], rest, 8, corrupt) as usize;
                if position >= n {
                    *corrupt = true;
                    return (count, n);
                }
            }
        }
        // 크기 문맥 = (종류, 대역 묶음, 블록 안 앞 0 아닌 계수 크기 + 이웃 블록 같은 주파수 크기 묶음), 꼬리 문맥 = (성분, 대역)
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
    }
    (count, position)
}

/// 부호 있는 정수(0 여부 · 부호 · 지수 골롬) — 벡터 차분(문맥 0, 1). 부호는 반반이다.
pub(crate) fn code_signed<C: BinaryCoder>(coder: &mut C, m: &mut TransformModel, context: usize, d: i32, corrupt: &mut bool) -> i32 {
    code_signed_with_sign(coder, m, context, d, None, corrupt)
}

/// 밝기 보상 배율 − 64(문맥 2)와 오프셋(3, `WEIGHT_OFFSET_UNIT` 로 나눈 값): `code_signed` 와 같은 꼴에 부호만 적응 비트다.
/// 오프셋 부호의 문맥 = 같은 MB 의 배율 − 64 의 부호 — 배율이 줄면 평균을 메우려 오프셋이 양으로 가는 짝이 장면마다 강하다
/// (Rissanen · Langdon 1981 의 문맥 모델링, 같은 블록 안의 앞 값만 쓴다).
pub(crate) fn code_weight_values<C: BinaryCoder>(coder: &mut C, m: &mut TransformModel, scale: &mut i32, offset: &mut i32, corrupt: &mut bool) {
    // 부호기는 단위의 배수만 넘긴다 — 아니면 여기서 잘려 부호기가 만든 복원과 복호기의 복원이 어긋난다
    debug_assert!(!C::ENCODES || *offset % WEIGHT_OFFSET_UNIT == 0);
    let s = code_signed_with_sign(coder, m, 2, *scale - 64, Some(0), corrupt);
    *scale = 64 + s;
    let offset_sign = 1 + (s > 0) as usize + 2 * (s < 0) as usize;
    *offset = WEIGHT_OFFSET_UNIT * code_signed_with_sign(coder, m, 3, *offset / WEIGHT_OFFSET_UNIT, Some(offset_sign), corrupt);
}

/// 밝기 보상 오프셋을 싣는 단위(x4 정밀도 화소). 1/4 단위는 비트만 먹었다 — 잔차의 DC 가 나머지를 메운다.
pub(crate) const WEIGHT_OFFSET_UNIT: i32 = 4;

fn code_signed_with_sign<C: BinaryCoder>(coder: &mut C, m: &mut TransformModel, context: usize, d: i32, sign: Option<usize>, corrupt: &mut bool) -> i32 {
    if !coder.code_adaptive(&mut m.signed_zero[context], d != 0) {
        return 0;
    }
    let negative = match sign {
        Some(k) => coder.code_adaptive(&mut m.weight_sign[k], d < 0),
        None => coder.code_even(d < 0),
    };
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

    /// 계수 종류(0 밝기 8x8 · 1 밝기 4x4 · 2 밝기 16x16 · 3 색 16x16)마다 블록 크기와 8x8 지그재그 자리 표 — 변환층이 넘기는 짝 그대로다.
    fn block_shape(kind: usize) -> (usize, &'static [u8]) {
        [(64, &IDENTITY8[..]), (16, &ZIGZAG4_TO_ZIGZAG8[..]), (256, &ZIGZAG16_TO_ZIGZAG8[..]), (256, &ZIGZAG16_TO_ZIGZAG8[..])][kind]
    }

    fn random_blocks(seed: &mut u32, count: usize) -> Vec<(usize, Vec<i32>)> {
        let mut next = move |range: u32| {
            *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (*seed >> 8) % range
        };
        (0..count)
            .map(|b| {
                let n = block_shape(b % 4).0;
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

    /// 모델은 띠마다 · 장마다 값으로 복사되고 복호 내내 만져진다 — 커지면 그만큼 복호가 느려진다.
    #[test]
    fn transform_model_stays_small_enough_to_copy() {
        let size = std::mem::size_of::<TransformModel>();
        assert!(size <= 20 * 1024, "{size}");
    }

    /// 표가 모자라면 남은 비트는 반반으로, 넘치면 남는 바이트는 말없이 버려진다 — 둘 다 압축만 조용히 나빠진다. 두 프로필의 표가 같은 비트를 덮는다.
    #[test]
    fn initial_probability_table_covers_exactly_the_adaptive_bits() {
        let bits: usize = TransformModel::untrained().tables_mut().iter().map(|table| table.len()).sum();
        for profile in [crate::ScreenCodecProfile::Screen, crate::ScreenCodecProfile::Video] {
            assert_eq!(crate::initial_probability_table::training::table_bit_count(initial_probabilities(profile)), bits, "{profile:?}");
        }
    }

    /// 배율 0..=128 과 오프셋 ±1020(단위의 배수)의 쌍 전부 — 배율 부호, 배율 − 64 가 0 · 양 · 음일 때의 오프셋 부호, 끝값을 다 지난다.
    #[test]
    fn every_weight_scale_and_offset_pair_round_trips() {
        let pairs: Vec<(i32, i32)> = (0..=128).flat_map(|scale| (-1020..=1020).step_by(WEIGHT_OFFSET_UNIT as usize).map(move |offset| (scale, offset))).collect();
        let mut encoder = RangeEncoder::new(Vec::new());
        let mut model = TransformModel::new(crate::ScreenCodecProfile::Screen);
        let mut corrupt = false;
        for &(scale, offset) in &pairs {
            let (mut s, mut o) = (scale, offset);
            code_weight_values(&mut encoder, &mut model, &mut s, &mut o, &mut corrupt);
            assert_eq!((s, o), (scale, offset));
        }
        assert!(!corrupt);
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        let mut model = TransformModel::new(crate::ScreenCodecProfile::Screen);
        for &(scale, offset) in &pairs {
            let (mut s, mut o) = (0, 0);
            code_weight_values(&mut decoder, &mut model, &mut s, &mut o, &mut corrupt);
            assert_eq!((s, o), (scale, offset));
        }
        assert!(!corrupt && decoder.has_no_trailing_bytes());
    }

    #[test]
    fn coefficient_blocks_with_long_rice_tails_and_the_largest_level_round_trip() {
        let mut seed = 12345;
        let blocks = random_blocks(&mut seed, 600);
        let neighbours = [1u8; 64];
        let mut encoder = RangeEncoder::new(Vec::new());
        let mut model = TransformModel::new(crate::ScreenCodecProfile::Screen);
        let mut corrupt = false;
        let mut written = Vec::new();
        for (b, (_, levels)) in blocks.iter().enumerate() {
            let mut levels = levels.clone();
            written.push(code_coefficient_block(&mut encoder, &mut model, b % 4, b % 2, b % 2, &mut levels, &neighbours, b % 3, block_shape(b % 4).1, &mut corrupt));
        }
        assert!(!corrupt);
        let bytes = encoder.finish();
        let mut decoder = RangeDecoder::new(&bytes);
        let mut model = TransformModel::new(crate::ScreenCodecProfile::Screen);
        for (b, (n, levels)) in blocks.iter().enumerate() {
            let mut read = vec![0i32; *n];
            let result = code_coefficient_block(&mut decoder, &mut model, b % 4, b % 2, b % 2, &mut read, &neighbours, b % 3, block_shape(b % 4).1, &mut corrupt);
            assert_eq!(&read, levels, "block {b}");
            assert_eq!(result, written[b]);
        }
        assert!(!corrupt && decoder.has_no_trailing_bytes());
        // 아무 바이트나 풀어도 멈추거나 넘치지 않고, 읽은 크기는 LEVEL_MAX 를 넘지 않는다
        for trial in 0..300 {
            let garbage: Vec<u8> = (0..64 + trial).map(|i| ((i as u32).wrapping_mul(2654435761) ^ (trial as u32 * 40503)) as u8).collect();
            let mut decoder = RangeDecoder::new(&garbage);
            let mut model = TransformModel::new(crate::ScreenCodecProfile::Screen);
            let mut corrupt = false;
            for b in 0..40 {
                let (n, to_zigzag8) = block_shape(b % 4);
                let mut read = vec![0i32; n];
                code_coefficient_block(&mut decoder, &mut model, b % 4, 0, 0, &mut read, &neighbours, 0, to_zigzag8, &mut corrupt);
                assert!(read.iter().all(|v| v.unsigned_abs() <= LEVEL_MAX));
                if corrupt {
                    break;
                }
            }
        }
    }
}
