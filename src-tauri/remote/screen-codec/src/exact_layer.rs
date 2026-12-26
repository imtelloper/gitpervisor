//! 무손실 화소층 — 구조층이 "부호화"로 남기고 방식 결정이 무손실로 보낸 8x8 블록의 화소를 원본 그대로 싣는다.
//!
//! 화소마다 후보 색을 "맞나" 한 비트씩 묻는다: 문맥 해시가 예측한 색(LZP, C. Bloom 1996 · PPM 계열), 이웃 W · N · NE · NW,
//! 시간(그 자리 직전 색, 직전 색 → 새 색 표). 평탄한 문맥에서는 JPEG-LS(ISO 14495-1, 1999; LOCO-I 1996) 식 런 모드로 길이를 보낸다.
//! 후보가 다 틀리면 지금까지 나온 색을 담은 8갈래 나무(본 색)에서 고르거나, JPEG 2000(2000) RCT 로 바꾼 뒤 MED 예측(LOCO-I) 잔차를 보낸다.
//! 본 색 나무의 갈림길 확률은 여러 문맥의 확률을 로지스틱 회귀로 섞은 것이다(로그 승산의 가중합, 가중치는 부호화하며 배운다). 정수 연산뿐이다.
//! 큰 블록 프로필은 섞지 않고 갈림길마다 적응 확률 하나를 쓰고, 장을 띠로 나누지 않는다(띠 머리가 없다).
//!
//! 상태는 둘로 나뉜다. 내용 기억(예측 색 표 · 본 색 나무)은 화소 값만으로 정해지고, 적응 확률은 부호화하며 배운다.
//! 부호화 블록이 많은 장은 가로 띠로 나눠 띠마다 범위 부호기를 따로 쓴다(JPEG(ISO 10918-1, 1992)의 재시작 구간과 같은 꼴).
//! 내용 기억은 띠를 건너 그대로 이어지고, 적응 확률은 모든 띠가 같은 시작값 하나에서 출발한다: 보통 장은 앞 장이 끝났을 때의 상태
//! (화면 순서로 마지막 띠의 끝 상태), 초기화 장은 코드에 박은 고정 초기 표(`initial_probability_table`). 부호기는 띠를 스레드마다
//! 나누고, 앞 띠의 화소를 부호화 없이 다시 훑어(내용 기억만 갱신) 같은 상태를 만든다. 복호기는 한 스레드로 차례로 푼다.
//! 띠 수는 블록 지도로만 정해져 스레드 수와 무관하다 — 비트열은 스레드 수에 따라 달라지지 않는다.

use crate::binary_range_coder::{bit_cost_in_256ths, AdaptiveBit, BinaryCoder, RangeDecoder, RangeEncoder};
use crate::encoder_threads::EncoderThreads;
use crate::structure_layer::{ContextVector, HISTORY_AGES};
use crate::ScreenCodecProfile;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// 후보 색 자리: 0 = 9이웃 해시 예측, 1 = 4이웃 해시 예측, 2 = W, 3 = N, 4 = 직전 화면 그 자리,
/// 5 = 직전 색 → 새 색 표, 6 = NE, 7 = NW, 8 = 2이웃 해시 예측. 묻는 순서는 `CANDIDATE_ORDER`.
const CANDIDATE_SLOTS: usize = 9;
const CANDIDATE_ORDER: [usize; 7] = [0, 5, 1, 2, 3, 4, 8];
/// `candidate_context` 가 낼 수 있는 값의 수: 자리 · 순위 8 · 이웃 모양 64 · 직전 색인가 · 런 뒤인가 · 확신도 4.
const CANDIDATE_CONTEXTS: usize = CANDIDATE_SLOTS * 8 * 64 * 2 * 2 * 4;

/// 긴 문맥 예측 색 표(2^18 칸, 1MB). 복호기는 화소마다 이 표를 읽는데 미리 당겨 올 수 없어(W 를 풀어야 자리를 안다) 표가 캐시에
/// 들어야 빠르다: 2^20(4MB)보다 1080p 첫 장 WASM 복호가 약 20% 빠르고, 크기는 글자 장면이 1~5% 커진다(18장면 q32 합계 +0.4%).
/// 2^17 은 복호가 1ms 남짓 더 빨라질 뿐 글자 장면이 더 커졌다(터미널 +9%).
const PREDICTED_COLOR_LONG_BITS: u32 = 18;
const PREDICTED_COLOR_SHORT_BITS: u32 = 16;
const SEEN_NODE_CONTEXTS: usize = 1 << 18;

/// "후보가 다 틀린다" 한 비트를 먼저 묻는 문턱(16비트 확률). 이 문맥에서 다 틀릴 확률이 이보다 높으면 후보 플래그들을 건너뛴다.
const ESCAPE_FIRST_THRESHOLD: u32 = 20000;
/// 본 색 나무를 고르는 문턱(4배 단위, 인코더 판단): 잔차의 대략 비트가 나무 깊이 비용보다 클 때만 나무로.
const SEEN_TREE_BIAS: u32 = 5;
/// 런 길이 등급: j 번째 이진 단계가 덮는 길이는 2^RUN_LENGTH_CLASS[j] (JPEG-LS, ITU-T T.87 A.7.1.2 의 J 표 그대로).
const RUN_LENGTH_CLASS: [u32; 32] = [0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// 본 색 나무: 24비트 열쇠를 3비트씩 8단. 단 g 의 마디마다 자식 여덟의 존재 바이트 하나.
const SEEN_LEVEL_OFFSET: [usize; 8] = [0, 1, 9, 73, 585, 4681, 37449, 299593];
const SEEN_TREE_BYTES: usize = 2396745;

/// 부호화 8x8 블록이 이만큼 이상인 장만 띠 머리(띠 수 · 경계 · 길이)를 싣는다. 그보다 작은 장은 늘 띠 하나다 —
/// 띠마다 적응 확률을 다시 배우는 값이 있어, 띠가 넷은 돼야 병렬로 얻는 시간이 그보다 크다.
const EXACT_BANDED_MIN_BLOCKS: usize = 4096;
/// 띠 하나가 맡는 부호화 블록 수의 하한(인코더 판단).
const EXACT_BAND_MIN_BLOCKS: usize = 1024;
/// 띠 수 상한(비트열 규칙) — 띠가 늘수록 부호기의 다시 훑기와 다시 배우는 값이 는다. 1080p 글자 화면 첫 장이 여기에 닿는다.
const EXACT_BANDS_MAX: usize = 8;
/// 초기화 장의 적응 확률 시작값(`initial_probability_table` 형식). 적응 비트의 차례는 `ExactAdaptiveState::tables_mut`.
static EXACT_INITIAL_PROBABILITIES: &[u8] = include_bytes!("exact_initial_probabilities.bin");
/// 부호기가 몇 화소 앞의 긴 문맥 표 칸을 당겨 오나 — 표 읽기가 메모리를 기다리는 시간을 줄인다(복호기는 W 를 풀어야 자리를 알아 못 한다).
const LONG_CONTEXT_PREFETCH_AHEAD: usize = 6;

#[inline(always)]
fn hash_index(x: u32, bits: u32) -> usize {
    (x.wrapping_mul(0x9E37_79B1) >> (32 - bits)) as usize
}

#[inline(always)]
fn hash2(a: u32, b: u32) -> u32 {
    a.wrapping_mul(0x85EB_CA77) ^ b.wrapping_mul(0xC2B2_AE3D).rotate_left(16)
}

#[inline(always)]
fn hash4(a: u32, b: u32, c: u32, d: u32) -> u32 {
    hash2(a, b) ^ c.wrapping_mul(0x27D4_EB2F).rotate_left(8) ^ d.wrapping_mul(0x1656_67B1).rotate_left(24)
}

#[inline(always)]
fn bit_length(v: u32) -> u32 {
    32 - v.leading_zeros()
}

/// 무손실 층이 시간 문맥으로 읽는 앞 장 화면. MB(16x16)마다 문맥 벡터가 고른 장(나이)을 옮긴 자리에서 읽는다 — 움직임 보상 무손실 부호화
/// (B. Martins · S. Forchhammer, "Lossless compression of video using motion compensation", 1998). 오프셋 = dy · 폭 + dx,
/// 비어 있으면 모두 (나이 0, 0). 옮긴 자리가 그림 안인지는 구조층 복호기가 확인했다(`StructureGeometry::context_vector_fits`).
#[derive(Clone, Copy)]
pub(crate) struct ExactTemporalContext<'a> {
    /// 나이마다 화면(0 = 직전 화면)
    pub(crate) references: [&'a [u32]; HISTORY_AGES],
    pub(crate) offsets: &'a [ContextOffset],
    pub(crate) macroblocks_wide: usize,
}

/// MB 하나의 문맥: (나이, dy · 폭 + dx).
pub(crate) type ContextOffset = (u8, isize);

impl<'a> ExactTemporalContext<'a> {
    /// 문맥 벡터가 없는 장 — 모든 MB 가 직전 화면 그 자리를 읽는다.
    #[cfg(test)]
    pub(crate) fn still(previous: &'a [u32]) -> ExactTemporalContext<'a> {
        ExactTemporalContext { references: [previous; HISTORY_AGES], offsets: &[], macroblocks_wide: 0 }
    }

    fn fits(&self, pixels: usize) -> bool {
        self.references.iter().all(|r| r.len() == pixels)
    }

    #[inline(always)]
    fn source(&self, x: usize, y: usize) -> TemporalSource<'a> {
        let (age, offset) = if self.offsets.is_empty() { (0, 0) } else { self.offsets.get((y >> 4) * self.macroblocks_wide + (x >> 4)).copied().unwrap_or((0, 0)) };
        TemporalSource { canvas: self.references[(age as usize).min(HISTORY_AGES - 1)], offset }
    }
}

/// 한 MB 가 읽는 앞 장 화면과 옮김.
#[derive(Clone, Copy)]
struct TemporalSource<'a> {
    canvas: &'a [u32],
    offset: isize,
}

impl TemporalSource<'_> {
    /// 그림 밖이면 0(복호기가 이미 거절했으니 손상 입력에서만 닿는다).
    #[inline(always)]
    fn at(&self, i: usize) -> u32 {
        self.canvas.get(i.wrapping_add_signed(self.offset)).copied().unwrap_or(0)
    }
}

/// JPEG 2000 RCT: [Y, Cb, Cr] 정수 가역 변환.
#[inline(always)]
fn reversible_color(pixel: u32) -> [i32; 3] {
    let (b, g, r) = ((pixel & 255) as i32, (pixel >> 8 & 255) as i32, (pixel >> 16 & 255) as i32);
    [(r + 2 * g + b) >> 2, b - g, r - g]
}

/// LOCO-I 의 MED(중앙값 가장자리 검출) 예측.
#[inline(always)]
fn median_edge(a: i32, b: i32, c: i32) -> i32 {
    let (low, high) = if a < b { (a, b) } else { (b, a) };
    if c >= high {
        low
    } else if c <= low {
        high
    } else {
        a + b - c
    }
}

#[inline(always)]
fn median_edge_color(a: u32, b: u32, c: u32) -> u32 {
    let mut out = 0;
    for shift in [0, 8, 16] {
        out |= (median_edge((a >> shift & 255) as i32, (b >> shift & 255) as i32, (c >> shift & 255) as i32) as u32) << shift;
    }
    out
}

/// 색 → 24비트 열쇠(G, R, B 의 위 비트부터 번갈아) — 비슷한 색이 나무에서 가까이 모인다.
#[inline(always)]
fn seen_color_key(pixel: u32) -> u32 {
    let (b, g, r) = (pixel & 255, pixel >> 8 & 255, pixel >> 16 & 255);
    let mut key = 0;
    for level in (0..8).rev() {
        key = key << 3 | (g >> level & 1) << 2 | (r >> level & 1) << 1 | (b >> level & 1);
    }
    key
}

#[inline(always)]
fn seen_color_from_key(key: u32) -> u32 {
    let (mut b, mut g, mut r) = (0, 0, 0);
    for level in 0..8 {
        let triple = key >> (3 * level);
        b |= (triple & 1) << level;
        r |= (triple >> 1 & 1) << level;
        g |= (triple >> 2 & 1) << level;
    }
    b | g << 8 | r << 16
}

#[inline(always)]
fn seen_color_is_marked(seen: &[u8], key: u32) -> bool {
    seen[SEEN_LEVEL_OFFSET[7] + (key >> 3) as usize] >> (key & 7) & 1 == 1
}

fn mark_seen_color(seen: &mut [u8], key: u32) -> bool {
    if seen_color_is_marked(seen, key) {
        return false;
    }
    for level in 0..8 {
        let node = (key >> (24 - 3 * level)) as usize;
        seen[SEEN_LEVEL_OFFSET[level] + node] |= 1 << (key >> (21 - 3 * level) & 7);
    }
    true
}

// 본 색 나무의 확률 섞기: 확률마다 로그 승산 ln(p / (1 - p)) 으로 바꿔 가중합하고 로지스틱 함수로 되돌린다(로지스틱 회귀의 온라인 학습,
// 갱신 = 오차 · 입력). 두 표는 수식 그대로 컴파일할 때 계산한다 — 실수 계산은 여기서 끝나고 부호화는 정수만 쓴다.

/// 로그 승산의 고정소수 단위: 1.0 = 256.
const LOG_ODDS_ONE: f64 = 256.0;
/// 로그 승산의 범위 ±8(확률 0.0003 ~ 0.9997).
const LOG_ODDS_LIMIT: i32 = 2048;
/// 가중치의 고정소수 단위: 1.0 = 2^16. 입력 넷이 모두 1/2 에서 출발한다.
const SEEN_WEIGHT_START: i32 = 1 << 15;
/// 학습 속도 3 / 2^19(오차는 16비트 확률, 입력은 1/256 단위).
const SEEN_WEIGHT_RATE: i32 = 3;
const SEEN_WEIGHT_RATE_SHIFT: u32 = 19;

/// e^x — x 를 2^-10 배로 줄여 테일러 급수로 구하고 열 번 제곱한다.
const fn exponential(x: f64) -> f64 {
    let small = x / 1024.0;
    let mut value = 1.0 + small * (1.0 + small / 2.0 * (1.0 + small / 3.0 * (1.0 + small / 4.0)));
    let mut doublings = 0;
    while doublings < 10 {
        value *= value;
        doublings += 1;
    }
    value
}

/// ln(x) — e^y = x 를 뉴턴 방법으로 푼다.
const fn natural_logarithm(x: f64) -> f64 {
    let mut y = 0.0;
    let mut step = 0;
    while step < 12 {
        let e = exponential(y);
        y += 2.0 * (x - e) / (x + e);
        step += 1;
    }
    y
}

/// 로그 승산(`LOG_ODDS_LIMIT` 만큼 민 것) → 16비트 확률.
static PROBABILITY_FROM_LOG_ODDS: [u16; 2 * LOG_ODDS_LIMIT as usize] = {
    let mut table = [0u16; 2 * LOG_ODDS_LIMIT as usize];
    let mut i = 0;
    while i < table.len() {
        let x = (i as f64 - LOG_ODDS_LIMIT as f64) / LOG_ODDS_ONE;
        table[i] = (65536.0 / (1.0 + exponential(-x)) + 0.5) as u16;
        i += 1;
    }
    table
};

/// 확률(위 12비트, 칸의 가운데 값) → 로그 승산.
static LOG_ODDS_FROM_PROBABILITY: [i16; 4096] = {
    let mut table = [0i16; 4096];
    let mut i = 0;
    while i < 2048 {
        let p = (i as f64 + 0.5) / 4096.0;
        let odds = (natural_logarithm((1.0 - p) / p) * LOG_ODDS_ONE + 0.5) as i32;
        let odds = if odds < LOG_ODDS_LIMIT { odds } else { LOG_ODDS_LIMIT - 1 };
        table[i] = -odds as i16;
        table[4095 - i] = odds as i16;
        i += 1;
    }
    table
};

#[inline(always)]
fn log_odds(probability16: u32) -> i32 {
    LOG_ODDS_FROM_PROBABILITY[(probability16 >> 4) as usize & 4095] as i32
}

#[inline(always)]
fn probability_from_log_odds(x: i32) -> u32 {
    PROBABILITY_FROM_LOG_ODDS[(x.clamp(-LOG_ODDS_LIMIT, LOG_ODDS_LIMIT - 1) + LOG_ODDS_LIMIT) as usize] as u32
}

/// 고정 크기 표를 힙에 바로 만든다(큰 배열이 스택을 거치지 않게). 0 으로 채운 표는 calloc 이라 건드리지 않은 쪽은 메모리를 먹지 않는다.
fn boxed_table<T: Copy, const N: usize>(fill: T) -> Box<[T; N]> {
    vec![fill; N].into_boxed_slice().try_into().unwrap_or_else(|_| unreachable!())
}

fn boxed_copy<T: Copy, const N: usize>(table: &[T; N]) -> Box<[T; N]> {
    table.to_vec().into_boxed_slice().try_into().unwrap_or_else(|_| unreachable!())
}

/// 화소 값만으로 정해지는 기억: 예측 색 표 넷과 본 색 나무. 부호기는 앞 띠의 화소를 부호화 없이 다시 훑어 이 상태를 똑같이 만든다.
struct ExactContentMemory {
    /// 예측 색 표: 아래 24비트 = 색, 위 8비트 = 연속 적중 수(0..3, 확신도 문맥).
    predicted_long: Box<[u32; 1 << PREDICTED_COLOR_LONG_BITS]>,
    predicted_short: Box<[u32; 1 << PREDICTED_COLOR_SHORT_BITS]>,
    predicted_pair: Box<[u32; 1 << PREDICTED_COLOR_SHORT_BITS]>,
    predicted_after_previous: Box<[u32; 1 << PREDICTED_COLOR_SHORT_BITS]>,
    seen: Box<[u8; SEEN_TREE_BYTES]>,
    seen_colors: u32,
}

impl ExactContentMemory {
    fn new() -> ExactContentMemory {
        ExactContentMemory {
            predicted_long: boxed_table(0),
            predicted_short: boxed_table(0),
            predicted_pair: boxed_table(0),
            predicted_after_previous: boxed_table(0),
            seen: boxed_table(0),
            seen_colors: 0,
        }
    }

    /// 할당 없이 `other` 의 값으로 맞춘다.
    fn restore_from(&mut self, other: &ExactContentMemory) {
        self.predicted_long.copy_from_slice(&other.predicted_long[..]);
        self.predicted_short.copy_from_slice(&other.predicted_short[..]);
        self.predicted_pair.copy_from_slice(&other.predicted_pair[..]);
        self.predicted_after_previous.copy_from_slice(&other.predicted_after_previous[..]);
        self.seen.copy_from_slice(&other.seen[..]);
        self.seen_colors = other.seen_colors;
    }
}

/// 부호화하며 배우는 확률. 띠마다 장 시작 때 값에서 다시 출발한다.
struct ExactAdaptiveState {
    candidate_hit: Box<[AdaptiveBit; CANDIDATE_CONTEXTS]>,
    run_continues: [AdaptiveBit; 4 * 32],
    run_ends_at_edge: [AdaptiveBit; 4 * 32],
    run_matches_above: [AdaptiveBit; 4 * 16 * 2],
    run_remainder: [AdaptiveBit; 18 * 16],
    residual_length: Box<[AdaptiveBit; 3 * 8 * 8 * 16]>,
    residual_mantissa: Box<[AdaptiveBit; 3 * 12 * 8 * 8 * 2 * 16]>,
    seen_node: Box<[AdaptiveBit; SEEN_NODE_CONTEXTS]>,
    seen_predicted_path: [AdaptiveBit; 128],
    seen_mixer_weights: [i32; 24 * 4],
    escape: [AdaptiveBit; 256],
    seen_flag: [AdaptiveBit; 64],
}

impl ExactAdaptiveState {
    /// 초기화 장의 시작값: 고정 초기 표.
    fn new() -> ExactAdaptiveState {
        let mut state = ExactAdaptiveState::untrained();
        crate::initial_probability_table::load_initial_probabilities(EXACT_INITIAL_PROBABILITIES, crate::initial_probability_table::TRAINED_OBSERVATIONS, &mut state.tables_mut());
        state
    }

    fn untrained() -> ExactAdaptiveState {
        ExactAdaptiveState {
            candidate_hit: boxed_table(AdaptiveBit::EVEN),
            run_continues: [AdaptiveBit::EVEN; 4 * 32],
            run_ends_at_edge: [AdaptiveBit::EVEN; 4 * 32],
            run_matches_above: [AdaptiveBit::EVEN; 4 * 16 * 2],
            run_remainder: [AdaptiveBit::EVEN; 18 * 16],
            residual_length: boxed_table(AdaptiveBit::EVEN),
            residual_mantissa: boxed_table(AdaptiveBit::EVEN),
            seen_node: boxed_table(AdaptiveBit::EVEN),
            seen_predicted_path: [AdaptiveBit::EVEN; 128],
            seen_mixer_weights: [SEEN_WEIGHT_START; 24 * 4],
            escape: [AdaptiveBit::EVEN; 256],
            seen_flag: [AdaptiveBit::EVEN; 64],
        }
    }

    /// 적응 비트 표 전부, 초기 표의 차례로(믹서 가중치는 적응 비트가 아니라 빠진다).
    fn tables_mut(&mut self) -> [&mut [AdaptiveBit]; 11] {
        [
            &mut self.candidate_hit[..],
            &mut self.run_continues,
            &mut self.run_ends_at_edge,
            &mut self.run_matches_above,
            &mut self.run_remainder,
            &mut self.residual_length[..],
            &mut self.residual_mantissa[..],
            &mut self.seen_node[..],
            &mut self.seen_predicted_path,
            &mut self.escape,
            &mut self.seen_flag,
        ]
    }

    fn copy(&self) -> ExactAdaptiveState {
        ExactAdaptiveState {
            candidate_hit: boxed_copy(&self.candidate_hit),
            run_continues: self.run_continues,
            run_ends_at_edge: self.run_ends_at_edge,
            run_matches_above: self.run_matches_above,
            run_remainder: self.run_remainder,
            residual_length: boxed_copy(&self.residual_length),
            residual_mantissa: boxed_copy(&self.residual_mantissa),
            seen_node: boxed_copy(&self.seen_node),
            seen_predicted_path: self.seen_predicted_path,
            seen_mixer_weights: self.seen_mixer_weights,
            escape: self.escape,
            seen_flag: self.seen_flag,
        }
    }

    /// 할당 없이 `other` 의 값으로 되돌린다(띠 시작).
    fn restore_from(&mut self, other: &ExactAdaptiveState) {
        self.candidate_hit.copy_from_slice(&other.candidate_hit[..]);
        self.run_continues = other.run_continues;
        self.run_ends_at_edge = other.run_ends_at_edge;
        self.run_matches_above = other.run_matches_above;
        self.run_remainder = other.run_remainder;
        self.residual_length.copy_from_slice(&other.residual_length[..]);
        self.residual_mantissa.copy_from_slice(&other.residual_mantissa[..]);
        self.seen_node.copy_from_slice(&other.seen_node[..]);
        self.seen_predicted_path = other.seen_predicted_path;
        self.seen_mixer_weights = other.seen_mixer_weights;
        self.escape = other.escape;
        self.seen_flag = other.seen_flag;
    }
}

/// 적응 상태 전부. 장이 넘어가도 이어진다.
struct ExactModel {
    content: ExactContentMemory,
    adaptive: ExactAdaptiveState,
    /// 본 색 나무의 확률을 섞는다(큰 블록 프로필은 문맥 하나의 확률을 그대로 쓴다)
    mixes: bool,
}

impl ExactModel {
    fn new(mixes: bool) -> ExactModel {
        ExactModel { content: ExactContentMemory::new(), adaptive: ExactAdaptiveState::new(), mixes }
    }
}

/// 부호기는 원본을 읽기만 하고, 복호기는 풀면서 캔버스에 쓴다 — 같은 문법 함수가 둘 다 돈다.
trait ExactPixels {
    fn get(&self, i: usize) -> u32;
    fn set(&mut self, i: usize, v: u32);
    /// `start` 부터 `len` 화소 가운데 앞에서부터 `value` 와 같은 화소 수.
    fn equal_run(&self, start: usize, len: usize, value: u32) -> usize;
}

/// 8화소 묶음을 한 번에 견준다(분기 없는 비교라 SIMD 로 펴진다) — 글자 화면 바탕의 긴 런이 대부분 이 길로 간다.
#[inline(always)]
fn equal_run_in(row: &[u32], value: u32) -> usize {
    let mut run = 0;
    for chunk in row.chunks_exact(8) {
        if !chunk.iter().fold(true, |all, &pixel| all & (pixel == value)) {
            break;
        }
        run += 8;
    }
    run + row[run..].iter().position(|&pixel| pixel != value).unwrap_or(row.len() - run)
}

impl ExactPixels for &[u32] {
    #[inline(always)]
    fn get(&self, i: usize) -> u32 {
        self[i]
    }
    #[inline(always)]
    fn equal_run(&self, start: usize, len: usize, value: u32) -> usize {
        equal_run_in(&self[start..start + len], value)
    }
    #[inline(always)]
    fn set(&mut self, _: usize, _: u32) {}
}

impl ExactPixels for &mut [u32] {
    #[inline(always)]
    fn get(&self, i: usize) -> u32 {
        self[i]
    }
    #[inline(always)]
    fn equal_run(&self, start: usize, len: usize, value: u32) -> usize {
        equal_run_in(&self[start..start + len], value)
    }
    #[inline(always)]
    fn set(&mut self, i: usize, v: u32) {
        self[i] = v
    }
}

/// 부호기 판단: 장을 가로 띠(블록 한 줄 = 8화소 줄 단위)로 나눈다 — 돌려주는 것은 띠마다 블록 줄 범위. 띠 수는 부호화 블록 수로,
/// 경계는 일의 양이 고르게 정한다. 일의 양은 부호화 화소 가운데 왼쪽이나 위와 다른 화소 수다(런으로 넘어가지 않는 화소가 시간을 정한다).
/// 스레드 수와 무관하게 같은 띠가 나온다.
fn choose_exact_bands(picture: &[u32], coded_blocks: &[bool], width: usize, coded_count: usize, threads: &EncoderThreads) -> Vec<Range<usize>> {
    let blocks_wide = width / 8;
    let block_rows = coded_blocks.len() / blocks_wide;
    let row_work: Vec<AtomicUsize> = (0..block_rows).map(|_| AtomicUsize::new(0)).collect();
    threads.run(block_rows, &|block_row| {
        let mut work = 0;
        for span in coded_spans(coded_blocks, blocks_wide, block_row * 8) {
            work += span.len();
            for y in (block_row * 8).max(1)..block_row * 8 + 8 {
                for x in span.start.max(1)..span.end {
                    let i = y * width + x;
                    work += (picture[i] != picture[i - 1] || picture[i] != picture[i - width]) as usize;
                }
            }
        }
        row_work[block_row].store(work, Ordering::Relaxed);
    });
    let row_work: Vec<usize> = row_work.into_iter().map(AtomicUsize::into_inner).collect();
    let total: usize = row_work.iter().sum();
    let count = (coded_count / EXACT_BAND_MIN_BLOCKS).clamp(1, EXACT_BANDS_MAX);
    let band_end = |k: usize| (k + 1) * total / count;
    let mut bands = Vec::with_capacity(count);
    let (mut start, mut covered) = (0, 0);
    for (block_row, work) in row_work.iter().enumerate() {
        covered += work;
        if bands.len() + 1 < count && covered >= band_end(bands.len()).max(1) && block_row + 1 < block_rows {
            bands.push(start..block_row + 1);
            start = block_row + 1;
        }
    }
    bands.push(start..block_rows);
    bands
}

/// 띠 머리: [띠 수 u8][띠 1.. 의 시작 블록 줄 u16 LE][마지막을 뺀 띠의 바이트 길이 u32 LE]. 띠 몸통은 화면 순서로 잇달아 싣는다.
fn put_band_header(out: &mut Vec<u8>, bands: &[Range<usize>], parts: &[Vec<u8>]) {
    out.push(bands.len() as u8);
    for band in &bands[1..] {
        out.extend_from_slice(&(band.start as u16).to_le_bytes());
    }
    for part in &parts[..parts.len() - 1] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
    }
}

/// 띠 머리를 읽어 띠마다 (블록 줄 범위, 몸통 바이트)를 돌려준다.
fn take_band_header(bytes: &[u8], block_rows: usize) -> Result<Vec<(Range<usize>, &[u8])>, &'static str> {
    let count = *bytes.first().ok_or("exact layer: missing band count")? as usize;
    if !(1..=EXACT_BANDS_MAX).contains(&count) {
        return Err("exact layer: band count");
    }
    let header = 1 + (count - 1) * 6;
    let fields = bytes.get(1..header).ok_or("exact layer: band header past the end")?;
    let (starts, lengths) = fields.split_at((count - 1) * 2);
    let mut bands = Vec::with_capacity(count);
    let (mut start, mut position) = (0, header);
    for k in 0..count {
        let end = if k + 1 < count { u16::from_le_bytes([starts[2 * k], starts[2 * k + 1]]) as usize } else { block_rows };
        if end <= start || end > block_rows {
            return Err("exact layer: band boundary");
        }
        let body_end = if k + 1 < count {
            let length = u32::from_le_bytes([lengths[4 * k], lengths[4 * k + 1], lengths[4 * k + 2], lengths[4 * k + 3]]) as usize;
            position.checked_add(length).filter(|&e| e <= bytes.len()).ok_or("exact layer: band past the end")?
        } else {
            bytes.len()
        };
        bands.push((start..end, &bytes[position..body_end]));
        (start, position) = (end, body_end);
    }
    Ok(bands)
}

pub(crate) struct ExactLayer {
    width: usize,
    height: usize,
    model: ExactModel,
    /// 아직 아무 화소도 부호화 · 복호화하지 않았다 — 띠 작업이 내용 기억을 베끼지 않고 새 표로 시작해도 같다.
    content_is_empty: bool,
    /// 띠가 여럿인 장에서 모든 띠가 출발하는 적응 확률(장 시작 때 값)의 사본. 처음 띠를 나눈 장에서 잡아 두고 다시 쓴다.
    band_start: Option<ExactAdaptiveState>,
    /// 부호기 전용: 띠 묶음마다 쓰는 모델. 장마다 새로 잡고 놓으면 1080p 에서 수 ms 가 할당 · 페이지 부재 · 해제로 간다 —
    /// 처음 띠를 나눈 장에서 잡아 두고 다시 쓴다(스레드 몫(`EncoderThreads::share`)만큼, 하나 9MB 남짓). 복호기는 쓰지 않는다.
    band_models: Vec<ExactModel>,
    /// 부호기 전용: 초기화 장의 비트 추정에 쓰는 학습 전(반반) 확률. 처음 추정할 때 만든다.
    reset_estimate_state: std::sync::OnceLock<ExactAdaptiveState>,
    /// 부호화 블록이 이만큼 이상인 장이 띠 머리를 싣는다 — 큰 블록 프로필은 늘 띠 하나라 닿지 않는 수다
    banded_from: usize,
}

impl ExactLayer {
    pub(crate) fn new(width: usize, height: usize, profile: ScreenCodecProfile) -> ExactLayer {
        let large_block = profile == ScreenCodecProfile::LargeBlock;
        ExactLayer {
            width,
            height,
            model: ExactModel::new(!large_block),
            content_is_empty: true,
            band_start: None,
            band_models: Vec::new(),
            reset_estimate_state: std::sync::OnceLock::new(),
            banded_from: if large_block { usize::MAX } else { EXACT_BANDED_MIN_BLOCKS },
        }
    }

    /// 이 블록 지도로 부호화하면 띠 하나로, 스레드 없이 한 줄로 도는가 — 인코더가 이때만 다른 층과 동시에 돌린다.
    pub(crate) fn encodes_in_one_band(coded_blocks: &[bool]) -> bool {
        coded_blocks.iter().filter(|&&coded| coded).count() < EXACT_BANDED_MIN_BLOCKS
    }

    /// 띠가 여럿인 장의 시작: 장 시작 때 적응 확률을 떠 둔다.
    fn keep_band_start(&mut self) {
        match &mut self.band_start {
            Some(start) => start.restore_from(&self.model.adaptive),
            None => self.band_start = Some(self.model.adaptive.copy()),
        }
    }

    /// `picture` 에서 `coded_blocks`(8x8 블록마다 하나, 행 우선)인 화소를 부호화한다. 블록 밖 화소는 복호기 캔버스에 이미
    /// `picture` 와 같은 값이 있어야 한다(구조층 · 변환층의 몫) — 문맥으로 읽기 때문이다.
    pub(crate) fn encode(&mut self, picture: &[u32], previous: ExactTemporalContext<'_>, coded_blocks: &[bool], threads: &EncoderThreads, out: &mut Vec<u8>) {
        let blocks_wide = self.width / 8;
        assert!(picture.len() == self.width * self.height && previous.fits(picture.len()));
        assert!(coded_blocks.len() == blocks_wide * (self.height / 8));
        let coded_count = coded_blocks.iter().filter(|&&coded| coded).count();
        let banded = coded_count >= self.banded_from;
        let bands = if banded {
            choose_exact_bands(picture, coded_blocks, self.width, coded_count, threads)
        } else {
            std::iter::once(0..self.height / 8).collect()
        };
        if bands.len() > 1 {
            self.keep_band_start();
        }
        let groups = threads.share().min(bands.len());
        let parts = if groups > 1 {
            self.encode_band_groups(picture, previous, coded_blocks, &bands, groups, threads)
        } else {
            let mut parts = Vec::with_capacity(bands.len());
            for (k, band) in bands.iter().enumerate() {
                if let (true, Some(start)) = (k > 0, &self.band_start) {
                    self.model.adaptive.restore_from(start);
                }
                parts.push(encode_band(&mut self.model, picture, previous, coded_blocks, self.width, band));
            }
            parts
        };
        self.content_is_empty = false;
        out.clear();
        if banded {
            put_band_header(out, &bands, &parts);
        }
        for part in &parts {
            out.extend_from_slice(part);
        }
    }

    /// 띠를 스레드 몫만큼의 묶음(이어진 띠들)으로 나눠 동시에 부호화한다. 이 동안 `self.model` 은 장 시작 상태 그대로 읽기만 한다.
    /// 묶음마다 장 시작 상태를 베낀 모델(내용 기억이 비어 있으면 새 표)에서 자기 첫 띠 앞까지 화소를 다시 훑고, 띠마다 장 시작 때
    /// 적응 확률에서 부호화한다. 마지막 묶음이 끝낸 상태가 순차 부호화의 끝 상태와 같으므로 그것과 `self.model` 을 맞바꾼다.
    fn encode_band_groups(
        &mut self,
        picture: &[u32],
        previous: ExactTemporalContext<'_>,
        coded_blocks: &[bool],
        bands: &[Range<usize>],
        groups: usize,
        threads: &EncoderThreads,
    ) -> Vec<Vec<u8>> {
        // 내용 기억이 비어 있는 것은 이 층의 첫 장뿐이고, 그때 band_models 도 막 만든 0 표다 — 베낄 것이 없다
        let copy_content = !self.content_is_empty;
        // 모자란 모델은 각 일이 제 스레드에서 만든다(9MB 를 한 스레드가 여덟 번 채우면 수 ms 다)
        let slots: Vec<Mutex<Option<ExactModel>>> = (0..groups).map(|_| Mutex::new(self.band_models.pop())).collect();
        let (width, start_model) = (self.width, &self.model);
        let start = self.band_start.as_ref().expect("a banded frame keeps its start state");
        let group_bands = |group: usize| group * bands.len() / groups..(group + 1) * bands.len() / groups;
        let parts: Vec<Mutex<Vec<Vec<u8>>>> = (0..groups).map(|_| Mutex::new(Vec::new())).collect();
        threads.run(groups, &|group| {
            let mut slot = slots[group].lock().unwrap_or_else(|e| e.into_inner());
            let model = slot.get_or_insert_with(|| ExactModel::new(start_model.mixes));
            if copy_content {
                model.content.restore_from(&start_model.content);
            }
            let first_band = &bands[group_bands(group).start];
            for row in 0..first_band.start * 8 {
                replay_row(&mut model.content, picture, previous, coded_blocks, width, row);
            }
            let mut group_parts = Vec::new();
            for band in &bands[group_bands(group)] {
                model.adaptive.restore_from(start);
                group_parts.push(encode_band(model, picture, previous, coded_blocks, width, band));
            }
            *parts[group].lock().unwrap_or_else(|e| e.into_inner()) = group_parts;
        });
        let mut models = slots.into_iter().map(|slot| slot.into_inner().unwrap_or_else(|e| e.into_inner()).expect("each band group made its model"));
        let mut finished = models.next_back().expect("at least two band groups");
        std::mem::swap(&mut self.model, &mut finished);
        self.band_models.push(finished);
        self.band_models.extend(models);
        parts.into_iter().flat_map(|part| part.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
    }

    pub(crate) fn decode(&mut self, bytes: &[u8], canvas: &mut [u32], previous: ExactTemporalContext<'_>, coded_blocks: &[bool]) -> Result<(), &'static str> {
        let blocks_wide = self.width / 8;
        if canvas.len() != self.width * self.height || !previous.fits(canvas.len()) {
            return Err("exact layer: size");
        }
        if coded_blocks.len() != blocks_wide * (self.height / 8) {
            return Err("exact layer: block mask size");
        }
        let bands = if coded_blocks.iter().filter(|&&coded| coded).count() >= self.banded_from {
            take_band_header(bytes, self.height / 8)?
        } else {
            vec![(0..self.height / 8, bytes)]
        };
        if bands.len() > 1 {
            self.keep_band_start();
        }
        self.content_is_empty = false;
        let mut pixels = canvas;
        for (k, (band, part)) in bands.iter().enumerate() {
            if let (true, Some(start)) = (k > 0, &self.band_start) {
                self.model.adaptive.restore_from(start);
            }
            let mut decoder = RangeDecoder::new(part);
            for row in band.start * 8..band.end * 8 {
                code_row(&mut self.model, &mut decoder, &mut pixels, previous, coded_blocks, self.width, row)?;
            }
            if !decoder.has_no_trailing_bytes() {
                return Err("exact layer: bytes after the end of a band");
            }
        }
        Ok(())
    }

    /// MB(16x16) 안의 블록들(`blocks` — 왼쪽 위 · 오른쪽 위 · 왼쪽 아래 · 오른쪽 아래)을 무손실로 보내면 대략 몇 비트인지(1/256 비트).
    /// 확률 표를 읽기만 한다(블록 안에서 배우는 것을 못 보므로 반복이 많으면 크게 잡는다). 누적이 `limit` 을 넘으면 그 자리에서 멈추고
    /// 그때까지의 값(> limit)을 돌려준다 — 비트는 쌓이기만 하므로 이 값은 전체의 하한이고, 다른 방식의 비용을 넘은 순간 더 셀 까닭이 없다.
    /// `context_vector` = 이 MB 의 문맥 벡터(그림 안에 드는 것만 준다).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn estimate_blocks_bits(
        &self,
        picture: &[u32],
        references: [&[u32]; HISTORY_AGES],
        mb_x: usize,
        mb_y: usize,
        blocks: [bool; 4],
        context_vector: ContextVector,
        limit: u32,
    ) -> u32 {
        let (w, content) = (self.width, &self.model.content);
        if picture.len() != w * self.height || references.iter().any(|r| r.len() != picture.len()) {
            return 0;
        }
        let source = TemporalSource {
            canvas: references[(context_vector.age as usize).min(HISTORY_AGES - 1)],
            offset: context_vector.dy as isize * w as isize + context_vector.dx as isize,
        };
        // 초기화 장은 학습 전(반반) 확률로 센다. 내용 기억이 빈 장에서는 같은 무늬가 되풀이되는 장면일수록 추정이 실제보다 크게 나오는데,
        // 학습 표로 세면 되풀이가 적은 장면만 실제에 가까워져 실제/추정 비율이 장면마다 0.13 ~ 0.9 로 갈린다. 반반 확률로 세면
        // 어느 장면이나 크게 잡혀 비율 하나(`EXACT_FIRST_FRAME_RATIO`)로 맞는다
        let adaptive = if self.content_is_empty { self.reset_estimate_state.get_or_init(ExactAdaptiveState::untrained) } else { &self.model.adaptive };
        let mut bits = 0u32;
        for half in 0..2 {
            let y_start = mb_y * 16 + half * 8;
            if y_start + 8 > self.height {
                break;
            }
            let (left, right) = (blocks[half * 2] && mb_x * 16 + 8 <= w, blocks[half * 2 + 1] && mb_x * 16 + 16 <= w);
            let spans = match (left, right) {
                (true, true) => [Some(mb_x * 16..mb_x * 16 + 16), None],
                (true, false) => [Some(mb_x * 16..mb_x * 16 + 8), None],
                (false, true) => [Some(mb_x * 16 + 8..mb_x * 16 + 16), None],
                (false, false) => [None, None],
            };
            for span in spans.into_iter().flatten() {
                for y in y_start..y_start + 8 {
                    let mut x = span.start;
                    let mut after_run = false;
                    while x < span.end {
                        // 화소마다 하한을 본다: 영상 MB 는 변환 비용을 수십 화소 만에 넘는다 — 줄 끝까지 세면 그 몫이 헛일이다
                        if bits > limit {
                            return bits;
                        }
                        prefetch_long_context(content, &picture, w, y, x + LONG_CONTEXT_PREFETCH_AHEAD, span.end);
                        let i = y * w + x;
                        let (a, b, c, d) = neighbours(&picture, w, y, x, i);
                        let t0 = source.at(i);
                        if !after_run && x > 0 && a == b && b == c && c == d {
                            let left = span.end - x;
                            let run = run_length(&picture, i, a, left);
                            let run_context = run_context(source, w, y, i, a, b, t0);
                            let above = above_run_length(&picture, w, y, i, a, left);
                            let flag = adaptive.run_matches_above[run_above_context(run_context, above, left)];
                            bits += bit_cost_in_256ths(flag.probability_of_one(), run == above);
                            if run != above {
                                bits += estimate_run(adaptive, run, left, run_context);
                            }
                            x += run;
                            after_run = true;
                            continue;
                        }
                        bits += estimate_pixel(content, adaptive, &picture, w, y, x, i, (a, b, c, d), t0, picture[i], after_run);
                        after_run = false;
                        x += 1;
                    }
                }
            }
        }
        bits
    }
}

/// 시작 확률 표 학습용: 새 모델로 장 전체를 띠 하나로 부호화하며 적응 비트마다 (0 의 수, 1 의 수)를 센다(차례는 `tables_mut`).
#[cfg(test)]
pub(crate) fn count_initial_events(picture: &[u32], previous: &[u32], coded_blocks: &[bool], width: usize) -> Vec<[u64; 2]> {
    let mut model = ExactModel::new(true);
    let mut encoder = crate::initial_probability_table::training::CountingEncoder::new();
    let mut pixels = picture;
    for row in 0..picture.len() / width {
        let _ = code_row(&mut model, &mut encoder, &mut pixels, ExactTemporalContext::still(previous), coded_blocks, width, row);
    }
    model.adaptive.tables_mut().iter().flat_map(|table| encoder.counts_of(table)).collect()
}

/// 띠 하나를 제 범위 부호기로 부호화한다.
fn encode_band(model: &mut ExactModel, picture: &[u32], previous: ExactTemporalContext<'_>, coded_blocks: &[bool], width: usize, band: &Range<usize>) -> Vec<u8> {
    let mut encoder = RangeEncoder::new(Vec::new());
    let mut pixels = picture;
    for row in band.start * 8..band.end * 8 {
        // 부호기는 실패하지 않는다(실패는 복호기만 낸다)
        let _ = code_row(model, &mut encoder, &mut pixels, previous, coded_blocks, width, row);
    }
    encoder.finish()
}

/// 한 화소 줄에서 부호화 블록이 이어진 구간들(화소 x 범위).
fn coded_spans(coded_blocks: &[bool], blocks_wide: usize, row: usize) -> impl Iterator<Item = Range<usize>> + '_ {
    let blocks = &coded_blocks[(row / 8) * blocks_wide..][..blocks_wide];
    let mut block = 0;
    std::iter::from_fn(move || {
        while block < blocks_wide && !blocks[block] {
            block += 1;
        }
        if block == blocks_wide {
            return None;
        }
        let start = block;
        while block < blocks_wide && blocks[block] {
            block += 1;
        }
        Some(start * 8..block * 8)
    })
}

fn code_row<C: BinaryCoder, P: ExactPixels>(
    model: &mut ExactModel,
    coder: &mut C,
    pixels: &mut P,
    previous: ExactTemporalContext<'_>,
    coded_blocks: &[bool],
    width: usize,
    row: usize,
) -> Result<(), &'static str> {
    for span in coded_spans(coded_blocks, width / 8, row) {
        code_span(model, coder, pixels, previous, width, row, span.start, span.end)?;
    }
    Ok(())
}

/// 부호기 전용: `code_row` 와 같은 순서 · 같은 런 판정으로 화소를 훑되 부호화하지 않고 내용 기억만 갱신한다.
fn replay_row(content: &mut ExactContentMemory, picture: &[u32], previous: ExactTemporalContext<'_>, coded_blocks: &[bool], width: usize, row: usize) {
    for span in coded_spans(coded_blocks, width / 8, row) {
        let mut x = span.start;
        let mut after_run = false;
        let (mut source, mut source_end) = (previous.source(x, row), 0);
        while x < span.end {
            if x >= source_end {
                (source, source_end) = (previous.source(x, row), (x | 15) + 1);
            }
            let i = row * width + x;
            let (a, b, c, d) = neighbours(&picture, width, row, x, i);
            if !after_run && x > 0 && a == b && b == c && c == d {
                x += run_length(&picture, i, a, span.end - x);
                after_run = true;
                continue;
            }
            prefetch_long_context(content, &picture, width, row, x + LONG_CONTEXT_PREFETCH_AHEAD, span.end);
            let (v, t0) = (picture[i], source.at(i));
            let predicted = predicted_candidates(content, &picture, width, row, x, i, (a, b, c, d), t0);
            let escaped = !candidate_matches(&predicted.slots, v, after_run, a);
            learn_content(content, &predicted, v, t0, escaped);
            after_run = false;
            x += 1;
        }
    }
}

/// W · N · NW · NE (그림 밖은 0).
#[inline(always)]
fn neighbours<P: ExactPixels>(pixels: &P, w: usize, y: usize, x: usize, i: usize) -> (u32, u32, u32, u32) {
    let a = if x > 0 { pixels.get(i - 1) } else { 0 };
    let (b, c, d) = if y > 0 {
        (pixels.get(i - w), if x > 0 { pixels.get(i - w - 1) } else { 0 }, if x + 1 < w { pixels.get(i - w + 1) } else { 0 })
    } else {
        (0, 0, 0)
    };
    (a, b, c, d)
}

/// 부호기만 부른다(복호기는 길이를 읽는다).
#[inline(always)]
fn run_length<P: ExactPixels>(pixels: &P, i: usize, a: u32, left: usize) -> usize {
    pixels.equal_run(i, left, a)
}

/// 윗줄이 런 색과 같은 길이 — 첫 줄에는 윗줄이 없다.
#[inline(always)]
fn above_run_length<P: ExactPixels>(pixels: &P, w: usize, y: usize, i: usize, a: u32, left: usize) -> usize {
    if y == 0 {
        return 0;
    }
    pixels.equal_run(i - w, left, a)
}

#[inline(always)]
fn run_context(source: TemporalSource<'_>, w: usize, y: usize, i: usize, a: u32, b: u32, t0: u32) -> usize {
    (t0 == a) as usize | ((y > 0 && source.at(i - w) == b) as usize) << 1
}

#[inline(always)]
fn run_above_context(run_context: usize, above: usize, left: usize) -> usize {
    (run_context * 16 + bit_length(above as u32).min(15) as usize) * 2 + (above == left) as usize
}

/// 한 화소의 예측 색 표 자리와 후보 색(자리 번호는 `CANDIDATE_SLOTS` 설명대로).
struct PredictedCandidates {
    index_long: usize,
    index_short: usize,
    index_pair: usize,
    index_after: usize,
    predicted_long: u32,
    predicted_short: u32,
    predicted_pair: u32,
    slots: [u32; CANDIDATE_SLOTS],
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn predicted_candidates<P: ExactPixels>(
    content: &ExactContentMemory,
    pixels: &P,
    w: usize,
    y: usize,
    x: usize,
    i: usize,
    (a, b, c, d): (u32, u32, u32, u32),
    t0: u32,
) -> PredictedCandidates {
    let hash_near = hash4(a, b, c, d);
    let index_long = long_context_index(pixels, w, y, x, i, hash_near);
    let index_short = hash_index(hash_near, PREDICTED_COLOR_SHORT_BITS);
    let index_pair = hash_index(hash2(a, b), PREDICTED_COLOR_SHORT_BITS);
    let index_after = hash_index(t0 ^ 0x5bd1_e995, PREDICTED_COLOR_SHORT_BITS);
    let (predicted_long, predicted_short, predicted_pair) =
        (content.predicted_long[index_long], content.predicted_short[index_short], content.predicted_pair[index_pair]);
    PredictedCandidates {
        index_long,
        index_short,
        index_pair,
        index_after,
        predicted_long,
        predicted_short,
        predicted_pair,
        slots: [
            predicted_long & 0xFF_FFFF,
            predicted_short & 0xFF_FFFF,
            a,
            b,
            t0,
            content.predicted_after_previous[index_after],
            d,
            c,
            predicted_pair & 0xFF_FFFF,
        ],
    }
}

/// 9이웃 해시의 긴 문맥 표 자리. 부호기는 몇 화소 앞 자리를 미리 계산해 캐시로 당겨 온다.
#[inline(always)]
fn long_context_index<P: ExactPixels>(pixels: &P, w: usize, y: usize, x: usize, i: usize, hash_near: u32) -> usize {
    let hash_wide = if x >= 3 && x + 2 < w && y >= 2 {
        // 안쪽 화소: 경계 검사 없이 바로 읽는다(값은 아래 가장자리 경로와 같다)
        hash2(
            hash2(hash_near, hash2(pixels.get(i - 2), pixels.get(i - 2 * w))),
            hash4(pixels.get(i - w + 2), pixels.get(i - w - 2), pixels.get(i - 3), 0x1234_5678),
        )
    } else {
        let at = |dx: isize, dy: usize| -> u32 {
            let xx = x as isize + dx;
            if dy > y || xx < 0 || xx >= w as isize {
                0
            } else {
                pixels.get((y - dy) * w + xx as usize)
            }
        };
        hash2(hash2(hash_near, hash2(at(-2, 0), at(0, 2))), hash4(at(2, 1), at(-2, 1), at(-3, 0), 0x1234_5678))
    };
    hash_index(hash_wide, PREDICTED_COLOR_LONG_BITS)
}

/// 부호기 전용: `ahead` 화소 뒤의 긴 문맥 표 칸을 캐시로 당긴다(내용 기억을 다시 훑을 때 표 읽기가 메모리를 기다리는 시간이 대부분이다).
#[inline(always)]
fn prefetch_long_context<P: ExactPixels>(content: &ExactContentMemory, picture: &P, w: usize, y: usize, x: usize, end: usize) {
    if x < end {
        let i = y * w + x;
        let (a, b, c, d) = neighbours(picture, w, y, x, i);
        crate::structure_hash::prefetch(&content.predicted_long[..], long_context_index(picture, w, y, x, i, hash4(a, b, c, d)));
    }
}

/// 묻는 후보 가운데 `v` 가 있나(런 바로 뒤에는 W 를 묻지 않는다 — 런이 거기서 끝났으므로).
#[inline(always)]
fn candidate_matches(slots: &[u32; CANDIDATE_SLOTS], v: u32, after_run: bool, a: u32) -> bool {
    CANDIDATE_ORDER.iter().any(|&slot| slots[slot] == v && !(after_run && slots[slot] == a))
}

/// 한 화소를 정한 뒤의 내용 기억 갱신. 본 색 나무 표시는 후보가 다 틀린 화소만 — 나무에서 고른 색은 이미 표시돼 있어 같은 결과다.
#[inline(always)]
fn learn_content(content: &mut ExactContentMemory, predicted: &PredictedCandidates, v: u32, t0: u32, escaped: bool) {
    #[inline(always)]
    fn with_streak(old: u32, v: u32) -> u32 {
        if old & 0xFF_FFFF == v {
            (((old >> 24) + 1).min(3) << 24) | v
        } else {
            v
        }
    }
    if escaped && mark_seen_color(&mut content.seen[..], seen_color_key(v)) {
        content.seen_colors += 1;
    }
    content.predicted_long[predicted.index_long] = with_streak(predicted.predicted_long, v);
    content.predicted_short[predicted.index_short] = with_streak(predicted.predicted_short, v);
    content.predicted_pair[predicted.index_pair] = with_streak(predicted.predicted_pair, v);
    if v != t0 {
        content.predicted_after_previous[predicted.index_after] = v;
    }
}

#[allow(clippy::too_many_arguments)]
fn estimate_pixel(
    content: &ExactContentMemory,
    adaptive: &ExactAdaptiveState,
    picture: &&[u32],
    w: usize,
    y: usize,
    x: usize,
    i: usize,
    near: (u32, u32, u32, u32),
    t0: u32,
    v: u32,
    after_run: bool,
) -> u32 {
    let (a, b, c, d) = near;
    let predicted = predicted_candidates(content, picture, w, y, x, i, near, t0);
    let shape = neighbour_shape(a, b, c, d, t0);
    let mut bits = 0;
    let mut asked = [0u32; CANDIDATE_SLOTS];
    let mut asked_count = 0;
    for &slot in &CANDIDATE_ORDER {
        let candidate = predicted.slots[slot];
        if (after_run && candidate == a) || asked[..asked_count].contains(&candidate) {
            continue;
        }
        asked[asked_count] = candidate;
        let rank = asked_count.min(7);
        asked_count += 1;
        let confidence = candidate_confidence(slot, &predicted);
        let context = candidate_context(slot, rank, shape, candidate == t0, after_run, confidence);
        bits += bit_cost_in_256ths(adaptive.candidate_hit[context].probability_of_one(), candidate == v);
        if candidate == v {
            return bits;
        }
    }
    let (ra, rb, rc, rv) = (reversible_color(a), reversible_color(b), reversible_color(c), reversible_color(v));
    let residual = estimate_residual(adaptive, ra, rb, rc, rv);
    let key = seen_color_key(v);
    let context = bit_length((ra[0] - rc[0]).unsigned_abs() + (rb[0] - rc[0]).unsigned_abs()).min(7) as usize;
    let use_seen = seen_color_is_marked(&content.seen[..], key)
        && residual_rough_bits(ra, rb, rc, rv) * 4 > (bit_length(content.seen_colors) + 2) * SEEN_TREE_BIAS;
    bits += bit_cost_in_256ths(adaptive.seen_flag[context].probability_of_one(), use_seen);
    if !use_seen {
        return bits + residual;
    }
    // 본 색 나무: 갈림길마다 마디 빈도 확률 하나로만 값을 매긴다
    let mut prefix = 0u32;
    for level in 0..8 {
        let mut children = content.seen[SEEN_LEVEL_OFFSET[level] + prefix as usize] as u32;
        let node = prefix | 1 << (3 * level);
        let mut branch = 1usize;
        for step in 0..3 {
            let half = 4 >> step;
            let bit = key >> (23 - (level * 3 + step)) & 1 == 1;
            if children & ((1 << half) - 1) != 0 && children >> half != 0 {
                let probability = adaptive.seen_node[hash_index(node ^ 0x2545_F491, 15) << 3 | branch].probability_of_one();
                bits += bit_cost_in_256ths(probability, bit);
            }
            children = if bit { children >> half } else { children & ((1 << half) - 1) };
            branch = branch * 2 + bit as usize;
        }
        prefix = prefix << 3 | (branch - 8) as u32;
    }
    bits
}

#[inline(always)]
fn neighbour_shape(a: u32, b: u32, c: u32, d: u32, t0: u32) -> usize {
    (a == b) as usize
        | ((b == d) as usize) << 1
        | ((a == c) as usize) << 2
        | ((b == c) as usize) << 3
        | ((t0 == a) as usize) << 4
        | ((t0 == b) as usize) << 5
}

#[inline(always)]
fn candidate_confidence(slot: usize, predicted: &PredictedCandidates) -> usize {
    match slot {
        0 => (predicted.predicted_long >> 24) as usize,
        1 => (predicted.predicted_short >> 24) as usize,
        8 => (predicted.predicted_pair >> 24) as usize,
        _ => 0,
    }
}

#[inline(always)]
fn candidate_context(slot: usize, rank: usize, shape: usize, is_previous: bool, after_run: bool, confidence: usize) -> usize {
    ((((slot * 8 + rank) * 64 + shape) * 2 + is_previous as usize) * 2 + after_run as usize) * 4 + confidence
}

/// 잔차를 보낼 때의 대략 비트(채널마다 지수 골롬 길이) — 본 색 나무로 갈지 고르는 인코더 판단에만 쓴다.
fn residual_rough_bits(ra: [i32; 3], rb: [i32; 3], rc: [i32; 3], rv: [i32; 3]) -> u32 {
    (0..3)
        .map(|q| {
            let e = rv[q] - median_edge(ra[q], rb[q], rc[q]);
            2 * bit_length(((e << 1) ^ (e >> 31)) as u32) + 1
        })
        .sum()
}

/// `code_run` 과 같은 길을 확률만 읽으며 따라간다(1/256 비트).
fn estimate_run(adaptive: &ExactAdaptiveState, run: usize, left: usize, context: usize) -> u32 {
    let (mut remaining, mut left, mut class, mut bits) = (run, left, 0usize, 0u32);
    loop {
        if left == 0 {
            return bits;
        }
        let size = 1usize << RUN_LENGTH_CLASS[class];
        if size > left {
            let to_edge = remaining == left;
            bits += bit_cost_in_256ths(adaptive.run_ends_at_edge[context * 32 + class].probability_of_one(), to_edge);
            if to_edge {
                return bits;
            }
            for k in (0..bit_length((left - 1) as u32)).rev() {
                let probability = adaptive.run_remainder[(17 * 16 + k as usize).min(18 * 16 - 1)].probability_of_one();
                bits += bit_cost_in_256ths(probability, remaining >> k & 1 == 1);
            }
            return bits;
        }
        let continues = remaining >= size;
        bits += bit_cost_in_256ths(adaptive.run_continues[context * 32 + class].probability_of_one(), continues);
        if continues {
            remaining -= size;
            left -= size;
            if class < 31 {
                class += 1;
            }
            continue;
        }
        let remainder_bits = RUN_LENGTH_CLASS[class];
        for k in (0..remainder_bits).rev() {
            let probability = adaptive.run_remainder[remainder_bits as usize * 16 + k as usize].probability_of_one();
            bits += bit_cost_in_256ths(probability, remaining >> k & 1 == 1);
        }
        return bits;
    }
}

/// `code_residual` 과 같은 문맥으로 확률만 읽는다(1/256 비트).
fn estimate_residual(adaptive: &ExactAdaptiveState, ra: [i32; 3], rb: [i32; 3], rc: [i32; 3], rv: [i32; 3]) -> u32 {
    let mut bits = 0;
    let mut previous_length = 0usize;
    for q in 0..3 {
        let activity = bit_length((ra[q] - rc[q]).unsigned_abs() + (rb[q] - rc[q]).unsigned_abs()).min(7) as usize;
        let e = rv[q] - median_edge(ra[q], rb[q], rc[q]);
        let zigzag = ((e << 1) ^ (e >> 31)) as u32;
        let length = bit_length(zigzag).min(15);
        let length_base = ((q * 8 + activity) * 8 + previous_length.min(7)) * 16;
        let mut node = 1usize;
        for k in (0..4).rev() {
            let bit = length >> k & 1 == 1;
            bits += bit_cost_in_256ths(adaptive.residual_length[length_base + node].probability_of_one(), bit);
            node = node * 2 + bit as usize;
        }
        let mantissa_base = residual_mantissa_base(q, length.min(11) as usize, activity, previous_length);
        for k in (0..length.saturating_sub(1)).rev() {
            let above_set = k + 2 < length && zigzag >> (k + 1) & 1 == 1;
            let probability = adaptive.residual_mantissa[(mantissa_base + above_set as usize) * 16 + k as usize].probability_of_one();
            bits += bit_cost_in_256ths(probability, zigzag >> k & 1 == 1);
        }
        previous_length = length as usize;
    }
    bits
}

#[inline(always)]
fn residual_mantissa_base(q: usize, length: usize, activity: usize, previous_length: usize) -> usize {
    (((q * 12 + length) * 8 + activity) * 8 + previous_length.min(7)) * 2
}

/// 부호기 · 복호기 공용 경로: 한 행 안에서 이어진 부호화 블록 구간 하나를 왼쪽부터.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn code_span<C: BinaryCoder, P: ExactPixels>(
    model: &mut ExactModel,
    coder: &mut C,
    pixels: &mut P,
    previous: ExactTemporalContext<'_>,
    w: usize,
    y: usize,
    start: usize,
    end: usize,
) -> Result<(), &'static str> {
    let mut x = start;
    let mut after_run = false;
    // 바로 앞 화소에서 후보가 다 틀렸나 — 탈출 문맥. 구간마다 새로 시작한다
    let mut previous_escaped = false;
    // 문맥 벡터는 MB 마다 하나 — MB 경계를 넘을 때만 다시 읽는다
    let (mut source, mut source_end) = (previous.source(x, y), 0);
    while x < end {
        if x >= source_end {
            (source, source_end) = (previous.source(x, y), (x | 15) + 1);
        }
        let i = y * w + x;
        let (a, b, c, d) = neighbours(pixels, w, y, x, i);
        let t0 = source.at(i);
        if !after_run && x > 0 && a == b && b == c && c == d {
            let left = end - x;
            let run = if C::ENCODES { run_length(pixels, i, a, left) } else { 0 };
            let run_context = run_context(source, w, y, i, a, b, t0);
            let above = above_run_length(pixels, w, y, i, a, left);
            let flag = &mut model.adaptive.run_matches_above[run_above_context(run_context, above, left)];
            let run = if coder.code_adaptive(flag, run == above) { above } else { code_run(&mut model.adaptive, coder, run, left, run_context) };
            for k in 0..run {
                pixels.set(i + k, a);
            }
            x += run;
            after_run = true;
            continue;
        }
        if C::ENCODES {
            prefetch_long_context(&model.content, pixels, w, y, x + LONG_CONTEXT_PREFETCH_AHEAD, end);
        }
        let v = if C::ENCODES { pixels.get(i) } else { 0 };
        let v = code_pixel(model, coder, pixels, w, y, x, i, (a, b, c, d), t0, v, after_run, &mut previous_escaped)?;
        pixels.set(i, v);
        after_run = false;
        x += 1;
    }
    Ok(())
}

#[inline(always)]
fn code_run<C: BinaryCoder>(adaptive: &mut ExactAdaptiveState, coder: &mut C, run: usize, left: usize, context: usize) -> usize {
    let (mut remaining, mut left, mut decoded, mut class) = (run, left, 0usize, 0usize);
    loop {
        if left == 0 {
            return decoded;
        }
        let size = 1usize << RUN_LENGTH_CLASS[class];
        if size > left {
            if coder.code_adaptive(&mut adaptive.run_ends_at_edge[context * 32 + class], remaining == left) {
                return decoded + left;
            }
            let mut value = 0usize;
            for k in (0..bit_length((left - 1) as u32)).rev() {
                let bit = coder.code_adaptive(&mut adaptive.run_remainder[17 * 16 + k as usize], remaining >> k & 1 == 1);
                value |= (bit as usize) << k;
            }
            return decoded + value.min(left - 1);
        }
        if coder.code_adaptive(&mut adaptive.run_continues[context * 32 + class], remaining >= size) {
            remaining = remaining.wrapping_sub(size);
            left -= size;
            decoded += size;
            if class < 31 {
                class += 1;
            }
            continue;
        }
        let remainder_bits = RUN_LENGTH_CLASS[class];
        let mut value = 0usize;
        for k in (0..remainder_bits).rev() {
            let bit = coder.code_adaptive(&mut adaptive.run_remainder[remainder_bits as usize * 16 + k as usize], remaining >> k & 1 == 1);
            value |= (bit as usize) << k;
        }
        // value < size <= left
        return decoded + value;
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn code_pixel<C: BinaryCoder, P: ExactPixels>(
    model: &mut ExactModel,
    coder: &mut C,
    pixels: &mut P,
    w: usize,
    y: usize,
    x: usize,
    i: usize,
    near: (u32, u32, u32, u32),
    t0: u32,
    v: u32,
    after_run: bool,
    previous_escaped: &mut bool,
) -> Result<u32, &'static str> {
    let (a, b, c, d) = near;
    let predicted = predicted_candidates(&model.content, pixels, w, y, x, i, near, t0);
    let (adaptive, mixes) = (&mut model.adaptive, model.mixes);
    let shape = neighbour_shape(a, b, c, d, t0);
    // 탈출 먼저: 이 문맥에서 후보가 다 틀릴 확률이 높으면 "다 틀린다" 한 비트를 먼저 쓴다 — 후보 플래그들을 건너뛴다
    let escape_context = (shape * 2 + *previous_escaped as usize) * 2 + after_run as usize;
    let escape_first = adaptive.escape[escape_context].probability_of_one() > ESCAPE_FIRST_THRESHOLD;
    let mut skip_candidates = false;
    if escape_first {
        let misses = C::ENCODES && !candidate_matches(&predicted.slots, v, after_run, a);
        skip_candidates = coder.code_adaptive(&mut adaptive.escape[escape_context], misses);
    }
    let mut found = None;
    if !skip_candidates {
        let mut asked = [0u32; CANDIDATE_SLOTS];
        let mut asked_count = 0usize;
        for &slot in &CANDIDATE_ORDER {
            let candidate = predicted.slots[slot];
            if (after_run && candidate == a) || asked[..asked_count].contains(&candidate) {
                continue;
            }
            asked[asked_count] = candidate;
            let rank = asked_count.min(7);
            asked_count += 1;
            let confidence = candidate_confidence(slot, &predicted);
            let context = candidate_context(slot, rank, shape, candidate == t0, after_run, confidence);
            if coder.code_adaptive(&mut adaptive.candidate_hit[context], candidate == v) {
                found = Some(candidate);
                break;
            }
        }
    }
    if !escape_first {
        adaptive.escape[escape_context].learn(found.is_none());
    }
    *previous_escaped = found.is_none();
    let v = match found {
        Some(candidate) => candidate,
        None => {
            let key = seen_color_key(v);
            let (ra, rb, rc) = (reversible_color(a), reversible_color(b), reversible_color(c));
            let context = bit_length((ra[0] - rc[0]).unsigned_abs() + (rb[0] - rc[0]).unsigned_abs()).min(7) as usize;
            // 인코더만의 선택: 잔차가 본 색 나무보다 싸 보이면 잔차로(플래그가 알린다)
            let use_seen = C::ENCODES
                && seen_color_is_marked(&model.content.seen[..], key)
                && residual_rough_bits(ra, rb, rc, reversible_color(v)) * 4 > (bit_length(model.content.seen_colors) + 2) * SEEN_TREE_BIAS;
            if coder.code_adaptive(&mut adaptive.seen_flag[context], use_seen) {
                let predicted_key = seen_color_key(median_edge_color(a, b, c));
                walk_seen_colors(&model.content.seen[..], adaptive, coder, key, predicted_key, hash2(a, b), mixes)?
            } else {
                code_residual(adaptive, coder, a, b, c, v)?
            }
        }
    };
    learn_content(&mut model.content, &predicted, v, t0, found.is_none());
    Ok(v)
}

#[inline(always)]
fn code_residual<C: BinaryCoder>(adaptive: &mut ExactAdaptiveState, coder: &mut C, a: u32, b: u32, c: u32, v: u32) -> Result<u32, &'static str> {
    let (ra, rb, rc, rv) = (reversible_color(a), reversible_color(b), reversible_color(c), reversible_color(v));
    let mut out = [0i32; 3];
    let mut previous_length = 0usize;
    for q in 0..3 {
        let predicted = median_edge(ra[q], rb[q], rc[q]);
        let activity = bit_length((ra[q] - rc[q]).unsigned_abs() + (rb[q] - rc[q]).unsigned_abs()).min(7) as usize;
        let e = rv[q] - predicted;
        let zigzag = ((e << 1) ^ (e >> 31)) as u32;
        let length = bit_length(zigzag);
        let length_base = ((q * 8 + activity) * 8 + previous_length.min(7)) * 16;
        let mut node = 1usize;
        for k in (0..4).rev() {
            let bit = coder.code_adaptive(&mut adaptive.residual_length[length_base + node], length >> k & 1 == 1);
            node = node * 2 + bit as usize;
        }
        let length = (node - 16) as u32;
        if length > 11 {
            return Err("exact layer: residual length");
        }
        let mantissa_base = residual_mantissa_base(q, length as usize, activity, previous_length);
        let mut decoded = if length == 0 { 0 } else { 1u32 << (length - 1) };
        for k in (0..length.saturating_sub(1)).rev() {
            let above_set = k + 2 < length && decoded >> (k + 1) & 1 == 1;
            let bit = coder.code_adaptive(&mut adaptive.residual_mantissa[(mantissa_base + above_set as usize) * 16 + k as usize], zigzag >> k & 1 == 1);
            decoded |= (bit as u32) << k;
        }
        out[q] = predicted + (((decoded >> 1) as i32) ^ -((decoded & 1) as i32));
        previous_length = length as usize;
    }
    let (luma, blue_difference, red_difference) = (out[0], out[1], out[2]);
    let g = luma - ((blue_difference + red_difference) >> 2);
    let (r, b) = (red_difference + g, blue_difference + g);
    if !(0..=255).contains(&g) || !(0..=255).contains(&r) || !(0..=255).contains(&b) {
        return Err("exact layer: residual out of range");
    }
    Ok(b as u32 | (g as u32) << 8 | (r as u32) << 16)
}

/// 이미 본 색 집합 안에서 나무를 내려가며 갈림길에서만 비트를 쓴다. 확률 = 마디 빈도 · 예측 색과의 일치 · 왼쪽 · 위 색 문맥을 섞은 것
/// (`mixes`), 아니면 문맥 하나의 적응 확률.
fn walk_seen_colors<C: BinaryCoder>(
    seen: &[u8],
    adaptive: &mut ExactAdaptiveState,
    coder: &mut C,
    key: u32,
    predicted_key: u32,
    neighbour_hash: u32,
    mixes: bool,
) -> Result<u32, &'static str> {
    let mut on_predicted_path = true;
    let mut prefix = 0u32;
    for level in 0..8 {
        let mut children = seen[SEEN_LEVEL_OFFSET[level] + prefix as usize] as u32;
        if children == 0 {
            return Err("exact layer: seen tree");
        }
        if children.is_power_of_two() {
            // 갈래 없는 마디: 세 단계를 한 번에 건너뛴다(비트를 쓰지 않는다)
            let child = children.trailing_zeros();
            if on_predicted_path && child != (predicted_key >> (21 - 3 * level) & 7) {
                on_predicted_path = false;
            }
            prefix = prefix << 3 | child;
            continue;
        }
        let node = prefix | 1 << (3 * level);
        let mut branch = 1usize;
        for step in 0..3 {
            let depth = level * 3 + step;
            let half = 4 >> step;
            let (has_low, has_high) = (children & ((1 << half) - 1) != 0, children >> half != 0);
            let bit = key >> (23 - depth) & 1 == 1;
            let decided = if has_low && has_high {
                let predicted_bit = (predicted_key >> (23 - depth) & 1) as usize;
                let node_index = hash_index(node ^ 0x2545_F491, 15) << 3 | branch;
                let neighbour_index = hash_index(hash2(node, neighbour_hash), 15) << 3 | branch;
                let path_index = (depth * 2 + predicted_bit) * 2 + on_predicted_path as usize;
                if mixes {
                    let inputs = [
                        log_odds(adaptive.seen_node[node_index].probability_of_one()),
                        log_odds(adaptive.seen_predicted_path[path_index].probability_of_one()),
                        LOG_ODDS_ONE as i32,
                        log_odds(adaptive.seen_node[neighbour_index].probability_of_one()),
                    ];
                    let weights = &mut adaptive.seen_mixer_weights[depth * 4..depth * 4 + 4];
                    let dot: i64 = weights.iter().zip(&inputs).map(|(&w, &s)| w as i64 * s as i64).sum();
                    let mixed = probability_from_log_odds((dot >> 16).clamp(-i64::from(LOG_ODDS_LIMIT), i64::from(LOG_ODDS_LIMIT)) as i32);
                    let coded = coder.code(mixed.clamp(64, 65536 - 64), bit);
                    let error = ((coded as i32) << 16) - mixed as i32;
                    for (weight, &input) in weights.iter_mut().zip(&inputs) {
                        *weight += (SEEN_WEIGHT_RATE * error * input) >> SEEN_WEIGHT_RATE_SHIFT;
                    }
                    adaptive.seen_node[node_index].learn(coded);
                    adaptive.seen_predicted_path[path_index].learn(coded);
                    adaptive.seen_node[neighbour_index].learn(coded);
                    coded
                } else {
                    coder.code_adaptive(&mut adaptive.seen_node[node_index], bit)
                }
            } else if has_low || has_high {
                has_high
            } else {
                return Err("exact layer: seen tree");
            };
            if on_predicted_path && decided != (predicted_key >> (23 - depth) & 1 == 1) {
                on_predicted_path = false;
            }
            children = if decided { children >> half } else { children & ((1 << half) - 1) };
            branch = branch * 2 + decided as usize;
        }
        prefix = prefix << 3 | (branch - 8) as u32;
    }
    Ok(seen_color_from_key(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 표가 모자라면 남은 비트는 반반으로, 넘치면 남는 바이트는 말없이 버려진다 — 둘 다 압축만 조용히 나빠진다.
    #[test]
    fn initial_probability_table_covers_exactly_the_adaptive_bits() {
        let bits: usize = ExactAdaptiveState::untrained().tables_mut().iter().map(|table| table.len()).sum();
        assert_eq!(crate::initial_probability_table::training::table_bit_count(EXACT_INITIAL_PROBABILITIES), bits);
    }

    #[test]
    fn the_log_odds_tables_follow_their_formulas() {
        for (i, &p) in PROBABILITY_FROM_LOG_ODDS.iter().enumerate() {
            let x = (i as f64 - 2048.0) / 256.0;
            assert_eq!(p, (65536.0 / (1.0 + (-x).exp())).round() as u16, "log odds {x}");
        }
        for (i, &odds) in LOG_ODDS_FROM_PROBABILITY.iter().enumerate() {
            let p = (i as f64 + 0.5) / 4096.0;
            let want = ((p / (1.0 - p)).ln() * 256.0).round().clamp(-2047.0, 2047.0) as i16;
            assert!((odds - want).abs() <= 1, "probability {p}: {odds} for {want}");
        }
    }

    /// 글자 비슷한 무늬 + 평탄한 바탕 + 잡음 사진 칸 — 런 · 후보 · 본 색 나무 · 잔차 경로를 다 쓴다.
    fn exact_layer_test_picture(width: usize, height: usize, frame: u32) -> Vec<u32> {
        let mut seed = 0x9E37_79B9u32 ^ frame.wrapping_mul(0x85EB_CA77);
        (0..width * height)
            .map(|i| {
                let (x, y) = ((i % width) as u32, (i / width) as u32);
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                if x > (width as u32) * 3 / 4 {
                    seed & 0xFF_FFFF
                } else if (x / 3 ^ (y + frame) / 5).wrapping_mul(2654435761) % 7 == 0 && (y + frame) % 12 < 9 {
                    0x20_3040 + (x % 3) * 0x10_1010
                } else {
                    0xF6_F8FA
                }
            })
            .collect()
    }

    /// 부호화 바이트들 — 장마다 모든 블록 또는 가운데 띠만 부호화한다.
    fn exact_layer_test_stream(width: usize, height: usize, threads: usize, profile: ScreenCodecProfile) -> Vec<(Vec<u8>, Vec<bool>, Vec<u32>, Vec<u32>)> {
        let pool = EncoderThreads::new(threads);
        let mut layer = ExactLayer::new(width, height, profile);
        let mut previous = vec![0u32; width * height];
        let blocks = (width / 8) * (height / 8);
        (0..4)
            .map(|frame| {
                let picture = exact_layer_test_picture(width, height, frame);
                let coded: Vec<bool> = (0..blocks).map(|k| frame % 2 == 0 || (k / (width / 8)) % 3 != 1).collect();
                let mut out = Vec::new();
                layer.encode(&picture, ExactTemporalContext::still(&previous), &coded, &pool, &mut out);
                let result = (out, coded, picture.clone(), previous.clone());
                previous = picture;
                result
            })
            .collect()
    }

    #[test]
    fn exact_layer_bands_are_the_same_for_one_two_and_eight_threads_and_decode_back() {
        let (width, height) = (640, 480);
        let one = exact_layer_test_stream(width, height, 1, ScreenCodecProfile::Screen);
        // 첫 장은 블록 4800 개라 띠 머리가 붙는다
        assert!((2..=EXACT_BANDS_MAX as u8).contains(&one[0].0[0]), "first frame should be banded");
        for threads in [2, 8] {
            let other = exact_layer_test_stream(width, height, threads, ScreenCodecProfile::Screen);
            for (frame, (a, b)) in one.iter().zip(&other).enumerate() {
                assert!(a.0 == b.0, "{threads} threads, frame {frame}");
            }
        }
        exact_layer_test_decodes_back(&one, width, height, ScreenCodecProfile::Screen);
    }

    /// 큰 블록 프로필은 같은 장을 띠 하나(머리 없음)로 싣는다 — 띠 하나를 따로 부호화한 것과 같은 바이트이고, 되돌아온다.
    #[test]
    fn exact_layer_of_the_large_block_profile_is_one_band_without_a_header() {
        let (width, height) = (640, 480);
        let stream = exact_layer_test_stream(width, height, 8, ScreenCodecProfile::LargeBlock);
        let (bytes, coded, picture, previous) = &stream[0];
        assert!(coded.len() >= EXACT_BANDED_MIN_BLOCKS);
        let whole = encode_band(&mut ExactModel::new(false), picture, ExactTemporalContext::still(previous), coded, width, &(0..height / 8));
        assert!(*bytes == whole);
        exact_layer_test_decodes_back(&stream, width, height, ScreenCodecProfile::LargeBlock);
    }

    #[allow(clippy::type_complexity)]
    fn exact_layer_test_decodes_back(stream: &[(Vec<u8>, Vec<bool>, Vec<u32>, Vec<u32>)], width: usize, height: usize, profile: ScreenCodecProfile) {
        let mut decoder = ExactLayer::new(width, height, profile);
        for (frame, (bytes, coded, picture, previous)) in stream.iter().enumerate() {
            let mut canvas = picture.clone();
            for (k, _) in coded.iter().enumerate().filter(|(_, &c)| c) {
                let (x, y) = (k % (width / 8) * 8, k / (width / 8) * 8);
                for row in 0..8 {
                    canvas[(y + row) * width + x..][..8].fill(0x00AB_CDEF);
                }
            }
            decoder.decode(bytes, &mut canvas, ExactTemporalContext::still(previous), coded).unwrap_or_else(|e| panic!("frame {frame}: {e}"));
            assert!(&canvas == picture, "frame {frame}");
        }
    }

    #[test]
    fn exact_layer_equal_run_matches_a_pixel_by_pixel_count() {
        let mut row = vec![7u32; 40];
        for stop in 0..=40 {
            if stop < 40 {
                row[stop] = 9;
            }
            for start in 0..=stop.min(39) {
                let expected = row[start..].iter().take_while(|&&p| p == 7).count();
                assert_eq!(equal_run_in(&row[start..], 7), expected, "stop {stop} start {start}");
            }
            if stop < 40 {
                row[stop] = 7;
            }
        }
    }

    #[test]
    fn exact_layer_damaged_band_header_and_bodies_never_panic() {
        let (width, height) = (640, 480);
        let stream = exact_layer_test_stream(width, height, 2, ScreenCodecProfile::Screen);
        let (bytes, coded, picture, previous) = &stream[0];
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize
        };
        for trial in 0..300 {
            let mut damaged = bytes.clone();
            match trial % 3 {
                0 => damaged.truncate(next() % bytes.len()),
                1 => {
                    // 머리(띠 수 · 경계 · 길이) 쪽을 주로 망가뜨린다
                    let at = next() % 24.min(damaged.len());
                    damaged[at] = next() as u8;
                }
                _ => {
                    let at = next() % damaged.len();
                    damaged[at] ^= 1 << (next() % 8);
                }
            }
            let mut decoder = ExactLayer::new(width, height, ScreenCodecProfile::Screen);
            let mut canvas = picture.clone();
            let _ = decoder.decode(&damaged, &mut canvas, ExactTemporalContext::still(previous), coded);
        }
    }
}
