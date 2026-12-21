//! 변환층 인코더 — MB 마다 그대로(skip) · 인터(움직임 탐색 · 밝기 보상) · 화면내 · 8x8/16x16 을 J = D + λR 로 고르고 부호화한다.
//!
//! 한 장은 두 단계다.
//! ① 파면(`decide_frame`): MB 줄마다 스레드를 나눠 원본 읽기 → 결정 → 무손실 층과 견주기(부른 쪽의 함수) → 양자화 · 복원까지 한다.
//!    윗줄에 기대는 것은 벡터 예측(오른쪽 위 MB까지)과 화면내 DC 예측(위 · 왼위)뿐이라 윗줄이 한 칸 앞서 있으면 된다.
//! ② 부호화(`encode`): ①이 MB 마다 남긴 수준값을 가로 띠마다 따로 범위 부호화한다 — 띠는 서로의 확률 · 이웃을 보지 않으므로 띠마다 다른 스레드다.
//!    디블로킹 · 참조 갱신은 그 뒤 평면마다 나눠 한다.
//! 띠는 장의 내용(후보 MB)으로만 정하고 두 단계 모두 이웃이 정해진 뒤에만 읽으므로 스레드 수와 무관하게 같은 비트열이 나온다.
//!
//! 결정은 실시간용이다: 조기 skip → 후보 벡터 + 다이아몬드 → 반 · 1/4 화소(쌍선형 근사 SAD) → 계수 영역 추정(데드존 양자화 + 표 비트).
//! 앞 장 참조(구조층의 나이 k 화면)는 찾지 않는다: 구조층 묶음 결정이 이 장에 앞 장 복사로 많이 쓴 (나이, 벡터)(`older_hints`, 많아야
//! 넷)만 MB 마다 시험한다. 그런 것이 없는 장은 장 머리 [앞 장 참조?] 를 0 으로 쓰고 지금과 같은 길로 간다.
//! 장 벡터 목록은 파면 전에 정한다 — 후보 MB 일부(넷 중 하나는 1/4 크기 성긴 탐색을 더해)에서 같은 탐색을 해 많이 나온 벡터.
//! 벡터 · [목록에서?] · 목록 번호 · [잔차 있음?] 의 비트는 장 시작 확률로 센다(`InterMacroblockPricing`).
//! 후보마다 밝기 비용을 먼저 재고, 색 비용은 0 이상이라 "밝기 비용 ≥ 지금 최선"인 후보는 색을 재지 않고 버린다(비용 하한).
//! 부동소수는 결정에만 쓴다 — 복원은 `transform_layer` 의 정수 경로뿐이다.
//!
//! 4:2:0(동영상 프로필): 색 왜곡은 "디코더가 올린 뒤의 4:4:4 화소 대 원본" 그대로 센다 — 후보(skip · 인터 · 화면내)마다 반 해상도 복원을
//! MB 안에서 올려(`upsample_chroma`) 내리기 전 원본 색과 견준다(`OriginalChroma`). 반 해상도 안의 오차만 세면 내리며 잃은 높은 대역을 못 봐
//! 글자 · 색 경계 MB 에서 변환이 무손실 묶음을 잘못 이긴다. 이 장에 바뀐(= 캔버스에 쓰일) 8x8 칸에서만 센다 — 바뀌지 않은 칸은 캔버스가
//! 그대로라 디코더 화면에 그 오차가 없다. 다 세면 창 테두리처럼 MB 의 바뀌지 않은 쪽에 날카로운 색 경계가 있는 MB 가 잘못 무손실로 가서
//! 영상 조각을 무손실로 보냈다(실측 video_window 눈금 40 무손실 블록 0.13% 가 장 바이트의 45%). 근사식(4 · 반 해상도 SSD + MB 마다 한 번 센
//! 내림 손실)과 견주면 BD 가 개발용 장면 대부분에서 ±0.2% 안이지만 ui_anim 에서 BD-Y −2.6 · BD-RGB −1.1% 라 정확한 값을 둔다.

use crate::binary_range_coder::{bit_cost_in_256ths, AdaptiveBit, BinaryCoder, RangeEncoder};
use crate::encoder_threads::EncoderThreads;
use crate::transform_coefficients::{WEIGHT_OFFSET_UNIT, ESTIMATED_BLOCK_BITS, ZIGZAG16, ZIGZAG4, ZIGZAG8, ZIGZAG_POSITION16, ZIGZAG_POSITION4, ZIGZAG_POSITION8};
use crate::transform_kernels::*;
use crate::transform_layer::*;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

/// 변환층 안의 λ = 0.136 · (양자화 간격 / 16)² (x4 화소 영역 SSE 단위).
const TRANSFORM_LAMBDA_SCALE: f32 = 0.136;
/// 조기 skip 문턱: 밝기 SAD x 64 <= 256 x (간격 / 16) x 이 값.
const EARLY_SKIP_SCALE: i64 = 6;
/// 한 MB 에서 견주는 인터 후보의 최대 수: 찾은 벡터 · 예측 벡터 · 장 벡터 목록에서 가장 싼 것 · 칸마다 벡터 넷, 그리고 벡터 셋
/// (찾은 · 0 · 예측)에 밝기 보상을 붙인 것.
const INTER_CANDIDATES_MAX: usize = 7 + MOTION_HINTS_PER_FRAME;
/// 그중 변환 · 양자화까지 해서 진짜 J 로 견주는 수(SATD 줄의 앞에서부터).
const INTER_CANDIDATES_MEASURED: usize = 3;
/// 진짜 J 로 잴 후보의 근사 비용(SATD + √λ · 벡터 비트) 상한: 줄의 첫 후보의 이 배수까지(JM 2003 의 SATD 비용). 1.2 는 창 끌기가
/// 0.8% 커졌고 1.5 는 영상 · 지도 · 창 끌기 · 슬라이드에서 크기가 같거나 작으면서 영상 인코드가 8% 빨랐다.
const INTER_RANK_SCALE: f32 = 1.5;
/// 장 벡터 목록에 넣을 벡터가 직전 장에서 쓰인 최소 MB 수 — 목록 한 칸(머리 4바이트)이 번호로 아끼는 비트를 넘을 만큼.
const FRAME_VECTOR_MIN_USES: usize = 8;
/// 성긴 전역 탐색이 벡터를 찾아 보는 후보 MB 의 간격(후보 차례로 이 수마다 하나).
const GLOBAL_SEARCH_SAMPLE_STEP: usize = 16;
/// 전역 탐색 표본에서 목록에 넣을 벡터가 나온 최소 MB 수와 표본 중 비율(1/n) — 목록 한 칸(머리 4바이트와 MB 마다의 [목록에서?])이
/// 값을 하려면 장의 꽤 많은 MB 가 그 벡터를 써야 한다(영상처럼 벡터가 흩어진 장에 우연히 둘 겹친 벡터를 싣지 않는다).
const GLOBAL_SEARCH_MIN_VOTES: usize = 2;
const GLOBAL_SEARCH_MIN_VOTE_SHARE: usize = 16;
/// 성긴 탐색: 표본 MB 중 이 수마다 하나에서, MB 를 둘러싼 32x32 를 1/4 크기(4x4 평균)로 줄여 ±`COARSE_RANGE` 칸(원래 화소로 ±64)을
/// 모두 본다 — 구조층 힌트 · 다이아몬드가 못 닿는 큰 움직임을 목록 후보로 데려온다.
const COARSE_SEARCH_SAMPLE_STEP: usize = 4;
const COARSE_RANGE: i32 = 16;
const COARSE_BLOCK: i32 = 8;

/// 칸마다 벡터 넷이 벡터 하나보다 더 쓰는 비트의 하한([넷?] 한 비트) — 탐색을 건너뛰는 비용 하한에 쓴다.
const FOUR_VECTORS_MIN_EXTRA_BITS: f32 = 1.0;

/// MB 하나의 결정(수준값 없이).
#[derive(Clone, Copy, Default)]
struct MacroblockPick {
    skip: bool,
    intra: bool,
    t16: bool,
    split4: [bool; 4],
    weighted: bool,
    weight_scale: i32,
    weight_offset: i32,
    mv: [i32; 2],
    four_vectors: Option<[[i32; 2]; 4]>,
    sharp_chroma: bool,
    reference: usize,
}

impl MacroblockPick {
    /// 8x8 칸(행 우선 2x2) 하나의 벡터.
    fn quadrant_vector(&self, quadrant: usize) -> [i32; 2] {
        self.four_vectors.map_or(self.mv, |v| v[quadrant])
    }
}

/// 파면 단계가 MB 하나에 남기는 것. 변환으로 보내기로 했으면 수준값 · 복원 화소 · 칸 DC 까지 들어 있다.
struct DecidedMacroblock {
    transform: bool,
    pick: MacroblockPick,
    /// 이 MB 를 고른 층의 비트 추정(보정 계수용)
    estimated_bits: u32,
    /// 변환 MB 가 계수를 쓴다(화면내, 또는 0 아닌 수준값이 있는 인터) — 오른쪽 · 아래 MB 의 [잔차 있음?] 문맥이 MB 마다 두 번 읽는다.
    /// 읽을 때마다 수준값 3KB 를 훑던 것을 정할 때 한 번만 센다
    residual: bool,
    /// 평면 · 칸(2x2)마다 복원 DC — 오른쪽 · 아래 MB 의 화면내 DC 예측이 읽는다
    dc: [[i32; 4]; 3],
    /// `transform_blocks` 순서의 블록마다 지그재그 순 수준값
    levels: [[i16; 256]; 6],
    pixels: MacroblockPixels,
}

/// 부호기만 쓰는 상태. 복호기에서는 비어 있다.
#[derive(Default)]
pub(crate) struct TransformSearchState {
    decided: Vec<OnceLock<DecidedMacroblock>>,
    /// 지난 `decide_frame` 이 채운 칸(그 장의 후보 MB). 칸 하나가 4.6KB 라 화면 전체 칸을 훑으면 글자 한 자 친 장에도 1ms 가까이 캐시를
    /// 놓친다 — 비울 때도 읽을 때도 후보 칸만 만진다.
    decided_last_frame: Vec<usize>,
    /// 이번 장의 가로 띠(MB 줄 범위) — `decide_frame` 이 정하고 `encode` 가 쓴다
    bands: Vec<Range<i32>>,
    /// 직전 `decide_frame` 이 허락한 띠 수(그 장의 추정 변환 비트로 정한 것). 새 층(초기화 장)은 None
    previous_frame_bands_allowed: Option<usize>,
    /// 구조층이 이번 장에 직전 화면 복사로 가장 많이 쓴 벡터(1/4 화소) — 스크롤 · 창 끌기 · 지도 이동의 전역 움직임이라 탐색 출발점에 넣는다
    motion_hints: Vec<[i32; 2]>,
    /// 직전 장의 그 벡터 — 이번 장 벡터와 함께 출발점에 넣는다. 이번 장 것만 넣으면 움직임이 멎는 장(대시보드 갱신)에서 직전 장 벡터로
    /// 찾던 MB 가 다른 국소 최적에 빠져 크기가 늘고 PSNR 이 떨어졌다(실측 dashboard q40 +1.7% · −1.3dB)
    previous_frame_hints: Vec<[i32; 2]>,
    /// 구조층이 이번 장에 앞 장(나이 ≥ 1) 복사로 가장 많이 쓴 (나이, 벡터 1/4 화소)
    older_hints: Vec<(usize, [i32; 2])>,
}

const MOTION_HINTS_PER_FRAME: usize = 4;

/// 인터 MB 하나의 비트 추정 재료: 목록 · 예측 벡터, 그리고 [목록에서?] · 목록 번호 · [잔차 있음?] 의 비트를 장 시작 확률과 이 MB 의
/// 문맥(이웃이 정해진 뒤라 문법과 같은 문맥이다)으로 센 값. 예측과의 차는 적응 확률 대신 길이 표로 센다.
#[derive(Clone, Copy)]
struct InterMacroblockPricing {
    list: FrameVectorList,
    predicted: [i32; 2],
    /// [목록에서?] 가 0 · 1 일 때
    from_list: [f32; 2],
    index: [f32; FRAME_VECTORS_MAX],
    /// [잔차 있음?] 이 0 · 1 일 때
    residual: [f32; 2],
    /// 참조 번호마다
    reference: [f32; TRANSFORM_REFERENCES_MAX],
}

impl InterMacroblockPricing {
    fn without_list(predicted: [i32; 2]) -> InterMacroblockPricing {
        InterMacroblockPricing { list: FrameVectorList::default(), predicted, from_list: [0.0; 2], index: [0.0; FRAME_VECTORS_MAX], residual: [1.0, 0.0], reference: [0.0; TRANSFORM_REFERENCES_MAX] }
    }

    fn bits(&self, mv: [i32; 2]) -> f32 {
        match self.list.position(mv) {
            Some(i) => self.from_list[1] + self.index[i],
            None => self.from_list[0] + vector_bits(mv[0] - self.predicted[0]) + vector_bits(mv[1] - self.predicted[1]),
        }
    }
}

fn adaptive_bit_cost(model: &AdaptiveBit, bit: bool) -> f32 {
    bit_cost_in_256ths(model.probability_of_one(), bit) as f32 / 256.0
}

/// 직전 장의 인터 MB 가 많이 쓴 벡터 순(같으면 벡터 값 순) — 이번 장 벡터 목록의 재료다. 결정이 결정적이라 목록도 스레드 수와 무관하다.
fn frequent_transform_vectors(decided: &[OnceLock<DecidedMacroblock>], macroblocks: &[usize]) -> Vec<[i32; 2]> {
    let used: Vec<[i32; 2]> = macroblocks
        .iter()
        .filter_map(|&mb| decided[mb].get())
        .filter(|d| d.transform && !d.pick.skip && !d.pick.intra)
        .flat_map(|d| d.pick.four_vectors.unwrap_or([d.pick.mv; 4]))
        .collect();
    most_used_vectors(used, FRAME_VECTOR_MIN_USES)
}

/// `min_uses` 번 이상 나온 벡터를 많이 나온 순(같으면 벡터 값 순)으로.
fn most_used_vectors(mut vectors: Vec<[i32; 2]>, min_uses: usize) -> Vec<[i32; 2]> {
    vectors.sort_unstable();
    let mut runs: Vec<(usize, [i32; 2])> = vectors.chunk_by(|a, b| a == b).map(|run| (run.len(), run[0])).filter(|&(n, _)| n >= min_uses).collect();
    runs.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    runs.into_iter().map(|(_, v)| v).collect()
}

fn vector_bits(d: i32) -> f32 {
    if d == 0 {
        1.0
    } else {
        3.0 + 2.0 * (32 - d.unsigned_abs().leading_zeros()) as f32
    }
}

/// 밝기 보상의 머리 비트 추정: 플래그 + 배율 + 오프셋(실린 단위로).
fn weight_value_bits(scale: i32, offset: i32) -> f32 {
    2.0 + vector_bits(scale - 64) + vector_bits(offset / WEIGHT_OFFSET_UNIT)
}

fn transform_lambda(q: u8) -> f32 {
    let step = transform_step(q as i32) as f32 / 16.0;
    TRANSFORM_LAMBDA_SCALE * step * step
}

/// 표로 잰 블록 비트(문맥 없음). `kind` = 0 밝기 8x8, 2 16x16.
fn estimated_block_bits(kind: usize, intra: bool, stats: &QuantizedBlockStats) -> f32 {
    let e = &ESTIMATED_BLOCK_BITS[kind * 2 + intra as usize];
    if stats.nonzero == 0 {
        e[0]
    } else {
        e[1] + e[2] * stats.nonzero as f32 + e[3] * stats.length_sum as f32 + e[4] * (stats.end - stats.nonzero) as f32
    }
}


/// 양자화한 블록을 후보 셋 — 그대로 · 고립된 ±1 을 지운 것 · 전부 0 — 중 J 가 가장 작은 것으로 줄인다(Ramchandran · Vetterli 1994,
/// Crouse · Ramchandran 1997 의 비용 기반 계수 버리기). 고립 = 지그재그 순서의 앞뒤 계수가 0 인 ±1(DC 는 빼고).
/// `levels` 는 행 우선, `zigzag` 은 지그재그 순번 → 행 우선 자리다. 고른 쪽의 재료를 돌려준다.
#[allow(clippy::too_many_arguments)]
fn reduce_quantized_block<const N: usize>(
    coefficients: &[i32; N],
    levels: &mut [i32; N],
    stats: QuantizedBlockStats,
    zigzag: &[usize],
    step: i32,
    kind: usize,
    intra: bool,
    lambda: f32,
) -> QuantizedBlockStats {
    if stats.nonzero == 0 {
        return stats;
    }
    let cost = |s: &QuantizedBlockStats| s.distortion as f32 + lambda * estimated_block_bits(kind, intra, s);
    let kept_cost = cost(&stats);
    let zero_distortion: i64 = coefficients.iter().map(|&c| (c.unsigned_abs().min(1 << 15) as i64).pow(2)).sum();
    let zero = QuantizedBlockStats { distortion: zero_distortion, nonzero: 0, length_sum: 0, end: 0 };
    let restored_one = ((step as u32 + 8) >> 4).min(32767) as i64;
    let mut thinned = stats;
    let mut isolated = 0u32;
    let mut last_kept = 0u32;
    for k in 0..stats.end as usize {
        let level = levels[zigzag[k]];
        if level == 0 {
            continue;
        }
        let quiet = |j: usize| zigzag.get(j).is_none_or(|&at| levels[at] == 0);
        if k > 0 && level.abs() == 1 && quiet(k - 1) && quiet(k + 1) {
            let magnitude = coefficients[zigzag[k]].unsigned_abs().min(1 << 15) as i64;
            thinned.distortion += magnitude * magnitude - (magnitude - restored_one).pow(2);
            isolated += 1;
        } else {
            last_kept = k as u32 + 1;
        }
    }
    thinned.nonzero -= isolated;
    thinned.length_sum -= isolated;
    thinned.end = last_kept;
    let thinned_cost = if isolated > 0 && thinned.nonzero > 0 { cost(&thinned) } else { f32::MAX };
    let zero_cost = cost(&zero);
    if kept_cost <= thinned_cost && kept_cost <= zero_cost {
        return stats;
    }
    if zero_cost <= thinned_cost {
        levels.fill(0);
        return zero;
    }
    for k in 1..stats.end as usize {
        let at = zigzag[k];
        if levels[at].abs() == 1 {
            let quiet = |j: usize| zigzag.get(j).is_none_or(|&b| levels[b] == 0);
            if quiet(k - 1) && quiet(k + 1) {
                levels[at] = 0;
            }
        }
    }
    thinned
}

/// `reduce_quantized_block` 과 같은 값을, 양자화가 덤으로 낸 0 아닌 자리 비트(`nonzero`, 행 우선)로 낸다. 0 아닌 계수만 한 번 훑어 지그재그 순
/// 비트(0 아님 · ±1)를 만들고 고립 ±1 은 비트 이동으로 찾는다. 다 0 으로 둘 때의 왜곡은 양자화 왜곡(`stats`)에 0 아닌 계수의 몫만 고쳐 센다 —
/// 0 인 칸은 복원도 0 이라 두 왜곡의 몫이 같다. 블록 전체 제곱합과 지그재그 두 번 훑기가 블록마다(후보 하나에 7 ~ 23번) 들던 것을 없앤다.
/// 실측(1080p · 눈금 40 · 한 스레드, 번갈아 세 번): 전체 화면 동영상 인코드 −4 ~ −5%.
#[allow(clippy::too_many_arguments)]
fn reduce_quantized_block_by_mask<const N: usize>(
    coefficients: &[i32; N],
    levels: &mut [i32; N],
    stats: QuantizedBlockStats,
    nonzero: &NonzeroMask,
    zigzag_position: &[u8; N],
    zigzag: &[usize],
    quantizer: &DeadzoneQuantizer,
    step: i32,
    kind: usize,
    intra: bool,
    lambda: f32,
) -> QuantizedBlockStats {
    if stats.nonzero == 0 {
        return stats;
    }
    let cost = |s: &QuantizedBlockStats| s.distortion as f32 + lambda * estimated_block_bits(kind, intra, s);
    let kept_cost = cost(&stats);
    let magnitude = |i: usize| coefficients[i].unsigned_abs().min(1 << 15) as i64;
    let (mut coded, mut ones) = ([0u64; 4], [0u64; 4]);
    let mut zero_distortion = stats.distortion;
    for (word, &bits) in nonzero.iter().enumerate() {
        let mut bits = bits;
        while bits != 0 {
            let i = word * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let (k, level) = (zigzag_position[i] as usize, levels[i].unsigned_abs());
            coded[k >> 6] |= 1 << (k & 63);
            ones[k >> 6] |= ((level == 1) as u64) << (k & 63);
            // 양자화 커널과 같은 복원
            let (m, restored) = (magnitude(i), ((level * quantizer.step as u32 + 8) >> 4).min(32767) as i64);
            zero_distortion += m * m - (m - restored) * (m - restored);
        }
    }
    let zero = QuantizedBlockStats { distortion: zero_distortion, nonzero: 0, length_sum: 0, end: 0 };
    // 고립 = ±1 이고 지그재그 앞뒤 자리가 0(블록 밖은 0 으로 본다), DC 는 빼고
    let isolated: [u64; 4] = std::array::from_fn(|w| {
        let before = (coded[w] << 1) | if w > 0 { coded[w - 1] >> 63 } else { 0 };
        let after = (coded[w] >> 1) | if w < 3 { coded[w + 1] << 63 } else { 0 };
        ones[w] & !before & !after & if w == 0 { !1 } else { !0 }
    });
    let isolated_count: u32 = isolated.iter().map(|w| w.count_ones()).sum();
    let restored_one = ((step as u32 + 8) >> 4).min(32767) as i64;
    let mut thinned = stats;
    for (word, &bits) in isolated.iter().enumerate() {
        let mut bits = bits;
        while bits != 0 {
            let m = magnitude(zigzag[word * 64 + bits.trailing_zeros() as usize]);
            bits &= bits - 1;
            thinned.distortion += m * m - (m - restored_one).pow(2);
        }
    }
    thinned.nonzero -= isolated_count;
    thinned.length_sum -= isolated_count;
    thinned.end = (0..4).rev().find(|&w| coded[w] & !isolated[w] != 0).map_or(0, |w| (w * 64 + 64 - (coded[w] & !isolated[w]).leading_zeros() as usize) as u32);
    let thinned_cost = if isolated_count > 0 && thinned.nonzero > 0 { cost(&thinned) } else { f32::MAX };
    let zero_cost = cost(&zero);
    if kept_cost <= thinned_cost && kept_cost <= zero_cost {
        return stats;
    }
    if zero_cost <= thinned_cost {
        levels.fill(0);
        return zero;
    }
    for (word, &bits) in isolated.iter().enumerate() {
        let mut bits = bits;
        while bits != 0 {
            levels[zigzag[word * 64 + bits.trailing_zeros() as usize]] = 0;
            bits &= bits - 1;
        }
    }
    thinned
}

/// 양자화하고 계수를 줄인다(`reduce_quantized_block`). 양자화가 0 아닌 자리 비트를 덤으로 낸 길(AVX2)은 그 비트로 줄인다 — 값은 같다(시험).
#[allow(clippy::too_many_arguments)]
fn quantize_and_reduce_block<const N: usize>(
    coefficients: &[i32; N],
    levels: &mut [i32; N],
    zigzag_position: &[u8; N],
    zigzag: &[usize],
    quantizer: &DeadzoneQuantizer,
    step: i32,
    kind: usize,
    intra: bool,
    lambda: f32,
) -> QuantizedBlockStats {
    let mut nonzero = [0; 4];
    match quantize_block_with_nonzero_mask(coefficients, levels, zigzag_position, quantizer, &mut nonzero) {
        (stats, true) => reduce_quantized_block_by_mask(coefficients, levels, stats, &nonzero, zigzag_position, zigzag, quantizer, step, kind, intra, lambda),
        (stats, false) => reduce_quantized_block(coefficients, levels, stats, zigzag, step, kind, intra, lambda),
    }
}

/// 블록 밝기 보상 a·p/64 + b(밝기만 b). 색은 a 만 — 복호기의 `apply_weight` 와 같은 식이다.
fn apply_weight_to_plane(plane: &mut MacroblockPlane, luma: bool, scale: i32, offset: i32) {
    for v in plane.iter_mut() {
        let scaled = (scale * *v as i32 + 32) >> 6;
        *v = if luma { (scaled + offset).clamp(0, 1020) } else { scaled.clamp(-512, 512) } as i16;
    }
}

/// 변환 · 양자화 전의 인터 후보: 밝기 예측(밝기 보상 전, `MacroblockWorkspace::lumas` 의 번호)과 줄 세우기 비용(SATD + √λ · 벡터 비트).
#[derive(Clone, Copy)]
struct InterProposal {
    mv: [i32; 2],
    reference: usize,
    weight: Option<(i32, i32)>,
    four_vectors: Option<[[i32; 2]; 4]>,
    vector_cost: f32,
    luma: usize,
    rank: f32,
}

/// 밝기 예측 칸: 벡터마다(찾은 · 예측 · 목록 · 0 — 많아야 넷), 칸 벡터 넷 하나, 앞 장 참조 힌트.
const VECTOR_LUMAS_MAX: usize = 4;
const FOUR_VECTOR_LUMA: usize = VECTOR_LUMAS_MAX;
const LUMA_PREDICTIONS_MAX: usize = VECTOR_LUMAS_MAX + 1 + MOTION_HINTS_PER_FRAME;

/// MB 하나를 정하는 동안 쓰는 큰 버퍼 — 스레드마다 하나를 두고 MB 마다 덮어쓴다. 후보 · 색 시험 · 화면내 시험을 값으로 돌려받아 옮기고
/// 정렬하던 때는 MB 하나에 수십 KB 를 복사해 L1 을 넘겼다. 여기 그 자리에 쓰고 후보는 번호로만 가리킨다 — 이번 MB 가 쓴 칸만 읽는다.
/// 실측(1080p · 눈금 40 · 한 스레드, 번갈아 세 번): 전체 화면 동영상 인코드 −3 ~ −4%, 지도 끌기 −6 ~ −8%.
struct MacroblockWorkspace {
    lumas: [MacroblockPlane; LUMA_PREDICTIONS_MAX],
    candidates: [InterCandidate; INTER_CANDIDATES_MEASURED],
    sharp_prediction: [MacroblockPlane; 2],
    sharp_levels: [[i32; 256]; 2],
    intra: IntraTrial,
    history: MacroblockPixels,
    /// 4:2:0 이면 이 MB 의 내리기 전 색(`decide_macroblock` 이 채운다)
    original: OriginalChroma,
}

/// 4:2:0 의 색 왜곡을 셀 원본: 내리기 전 4:4:4 색 둘과, 이 장에 바뀐(캔버스에 쓰일) 8x8 칸(행 우선 2x2).
#[derive(Clone, Copy)]
struct OriginalChroma {
    planes: [MacroblockPlane; 2],
    counted: [bool; 4],
}

impl OriginalChroma {
    /// 반 해상도 색 블록(왼쪽 위 8x8)을 MB 안에서 올려 원본과 견준 SSD(x4 영역) — 바뀐 칸에서만. `plane` = 1 · 2.
    fn error(&self, plane: usize, half: &MacroblockPlane) -> i64 {
        let mut restored = [0i16; 256];
        upsample_chroma(half, &mut restored);
        let original = &self.planes[plane - 1];
        let mut sum = 0;
        for (quadrant, _) in self.counted.iter().enumerate().filter(|(_, &c)| c) {
            let (ox, oy) = ((quadrant & 1) * 8, (quadrant >> 1) * 8);
            for y in oy..oy + 8 {
                sum += original[y * 16 + ox..y * 16 + ox + 8].iter().zip(&restored[y * 16 + ox..y * 16 + ox + 8]).map(|(&a, &b)| (a as i64 - b as i64).pow(2)).sum::<i64>();
            }
        }
        sum
    }

    /// 수준값(행 우선 8x8)을 예측 위에 복원해 `error` 를 센다.
    fn reconstruction_error(&self, plane: usize, raster: &[i32; 64], step: i32, prediction: BlockPrediction) -> i64 {
        let zigzag: [i32; 64] = std::array::from_fn(|k| raster[ZIGZAG8[k]]);
        let mut reconstruction = [0i16; 256];
        reconstruct_transform_block(plane, &zigzag, 64, 8, &ZIGZAG8, step, prediction, 0, 0, &mut reconstruction);
        self.error(plane, &reconstruction)
    }
}

impl MacroblockWorkspace {
    fn new() -> Box<MacroblockWorkspace> {
        Box::new(MacroblockWorkspace {
            lumas: [[0; 256]; LUMA_PREDICTIONS_MAX],
            candidates: [InterCandidate::EMPTY; INTER_CANDIDATES_MEASURED],
            sharp_prediction: [[0; 256]; 2],
            sharp_levels: [[0; 256]; 2],
            intra: IntraTrial { luma8_levels: [[0; 64]; 4], luma8_pixels: [0; 256], luma16_levels: [0; 256], chroma_levels: [[0; 256]; 2] },
            history: EMPTY_MACROBLOCK,
            original: OriginalChroma { planes: [[0; 256]; 2], counted: [false; 4] },
        })
    }
}

thread_local! {
    static MACROBLOCK_WORKSPACE: std::cell::RefCell<Option<Box<MacroblockWorkspace>>> = const { std::cell::RefCell::new(None) };
}

/// 벡터 하나짜리 인터 MB 의 머리 비트 추정: 벡터 + [잔차?] 몫 1, 밝기 보상이면 플래그와 a · b.
fn inter_vector_cost(pricing: &InterMacroblockPricing, mv: [i32; 2], weight: Option<(i32, i32)>) -> f32 {
    let mut cost = pricing.bits(mv) + 1.0;
    if let Some((scale, offset)) = weight {
        cost += weight_value_bits(scale, offset);
    }
    cost
}

/// 인터 후보 하나: 예측과 밝기 · 색 비용, 그 수준값(행 우선).
#[derive(Clone, Copy)]
struct InterCandidate {
    mv: [i32; 2],
    reference: usize,
    four_vectors: Option<[[i32; 2]; 4]>,
    sharp_chroma: bool,
    weighted: bool,
    weight_scale: i32,
    weight_offset: i32,
    vector_cost: f32,
    prediction: MacroblockPixels,
    luma_squared_error: i64,
    /// 밝기 8x8(블록 넷) · 16x16 의 (J, 비트, 왜곡)
    luma8: (f32, f32, i64),
    luma16: (f32, f32, i64),
    /// 밝기 8x8 블록마다 행 우선 수준값, 4x4 넷으로 나눈 블록(`luma8_split`)은 4x4 넷의 행 우선 16칸씩
    luma8_levels: [[i32; 64]; 4],
    luma8_split: [bool; 4],
    luma16_levels: [i32; 256],
    chroma_levels: [[i32; 256]; 2],
}

impl InterCandidate {
    const EMPTY: InterCandidate = InterCandidate {
        mv: [0, 0],
        reference: 0,
        four_vectors: None,
        sharp_chroma: false,
        weighted: false,
        weight_scale: 64,
        weight_offset: 0,
        vector_cost: 0.0,
        prediction: EMPTY_MACROBLOCK,
        luma_squared_error: 0,
        luma8: (0.0, 0.0, 0),
        luma16: (0.0, 0.0, 0),
        luma8_levels: [[0; 64]; 4],
        luma8_split: [false; 4],
        luma16_levels: [0; 256],
        chroma_levels: [[0; 256]; 2],
    };

    fn chroma_motion(&self) -> ChromaMotion {
        ChromaMotion { mv: self.mv, reference: self.reference, four_vectors: self.four_vectors, weight_scale: self.weighted.then_some(self.weight_scale) }
    }
}

/// 색 예측에 드는 후보의 움직임(후보에서 떼어 낸 값 — 색 예측 · 수준값을 후보 안에 바로 쓰려고).
#[derive(Clone, Copy)]
struct ChromaMotion {
    mv: [i32; 2],
    reference: usize,
    four_vectors: Option<[[i32; 2]; 4]>,
    /// 밝기 보상이면 배율
    weight_scale: Option<i32>,
}

/// 인터 후보 하나의 색 쪽(필터 하나) 비용: 잔차 없음의 오차, 잔차를 보낼 때의 비트 · 왜곡. 예측 · 수준값은 부른 쪽이 준 자리에 쓴다.
struct ChromaTrial {
    error: i64,
    bits: f32,
    distortion: i64,
}

/// 결정에서 지금까지 가장 싼 것.
#[derive(Clone, Copy, PartialEq)]
enum BestChoice {
    Skip,
    /// (후보 번호, 0 잔차 없음 · 8 · 16)
    Inter(usize, usize),
    Intra { t16: bool },
}

struct BestSoFar {
    choice: BestChoice,
    cost: f32,
    distortion: i64,
}

impl BestSoFar {
    fn consider(&mut self, choice: BestChoice, lambda: f32, bits: f32, distortion: i64) {
        let cost = distortion as f32 + lambda * bits;
        if cost < self.cost {
            *self = BestSoFar { choice, cost, distortion };
        }
    }
}

/// 묶음(구조층 명령 + 무손실 화소)으로 보낼 때의 MB 견적 — 부르는 쪽(`difference`)이 낸다. 비용 단위는 YCbCr 8비트 SSE.
#[derive(Clone, Copy)]
pub(crate) struct BundleQuote {
    /// 묶음의 비용(왜곡 0). 변환의 비용이 이보다 작을 때만 변환이다 — 같으면 화소까지 맞는 묶음
    pub(crate) cost: f64,
    /// 묶음으로 정할 때 이 MB 의 비트 추정(보정 계수용)
    pub(crate) exact_bits: u32,
    /// 변환 MB 의 방식 · 남김 비트 비용
    pub(crate) transform_syntax_cost: f64,
    /// 변환 비트 하나의 비용(λ x 실제/추정 비율)
    pub(crate) transform_bit_cost: f64,
}

impl BundleQuote {
    /// 변환 결정(비트 추정, x4 영역 SSE)의 비용.
    fn transform_cost(&self, bits: u32, distortion: i64) -> f64 {
        ((distortion + 8) >> 4) as f64 + self.transform_bit_cost * bits as f64 + self.transform_syntax_cost
    }

    /// 변환층의 J(= 왜곡 + λ · 비트, x4 영역) 상한: J 가 이 값 이상이면 `transform_cost` 가 `cost` 이상이다.
    /// transform_cost ≥ c · J − ½(1 + 비트 비용) + 남김 비용, c = min(1/16, 비트 비용 / λ) — 왜곡 · 비트의 반올림 몫을 뺀 하한이다.
    fn transform_ceiling(&self, lambda: f32) -> f32 {
        let c = (1.0 / 16.0f64).min(self.transform_bit_cost / lambda as f64);
        let room = self.cost - self.transform_syntax_cost + 0.5 * (1.0 + self.transform_bit_cost);
        if c <= 0.0 {
            return f32::INFINITY;
        }
        // 부동소수 반올림이 결정을 뒤집지 않게 조금 넉넉히
        (room / c * 1.001 + 1.0) as f32
    }
}

/// 화면내 결정의 재료: 밝기 두 배치와 색(공용)의 수준값 · 비용. 8x8 배치는 블록 차례 DC 예측 때문에 그 자리에서 복원까지 했다.
struct IntraTrial {
    luma8_levels: [[i32; 64]; 4],
    luma8_pixels: MacroblockPlane,
    luma16_levels: [i32; 256],
    chroma_levels: [[i32; 256]; 2],
}

/// 한 장의 파면 단계 공용 읽기 자료.
struct FrameDecision<'a> {
    layer: &'a TransformLayer,
    /// 이번 장 벡터 목록 — 성긴 전역 탐색 동안은 비어 있다
    frame_vectors: FrameVectorList,
    picture: &'a [u32],
    candidates: &'a [bool],
    decided: &'a [OnceLock<DecidedMacroblock>],
    /// MB 줄마다 그 줄이 든 가로 띠의 첫 줄 — 벡터 예측은 띠 위쪽 MB 를 보지 않는다(문법과 같다)
    band_top: &'a [i32],
    /// 초기화 장: 참조 평면이 빈 평면이라 움직임 후보를 만들지 않는다(MPEG-1 1993 의 I 장 — 장의 종류로 정한다)
    intra_only: bool,
    /// 구조층의 복원 화면(나이 0..) — 참조 k 의 예측을 읽는다
    history: [&'a [u32]; TRANSFORM_REFERENCES_MAX],
    /// 8x8 블록마다 이 장에 바뀌었나(변환 MB 면 캔버스에 쓰이는 칸)
    changed_blocks: &'a [bool],
    step: i32,
    lambda: f32,
    inter: DeadzoneQuantizer,
    intra: DeadzoneQuantizer,
}

impl TransformLayer {
    /// 구조층의 많이 쓴 복사 벡터(정수 화소, 직전 화면에서 블록 자리 + (dx, dy) — 이 층의 벡터와 같은 방향).
    /// 구조층이 앞 장(나이 1..) 복사에 많이 쓴 (나이, 정수 화소 벡터).
    pub(crate) fn set_older_motion_hints(&mut self, vectors: &[(u32, i32, i32)]) {
        let ages = 1..TRANSFORM_REFERENCES_MAX as u32;
        self.search.older_hints = vectors.iter().filter(|v| ages.contains(&v.0)).take(MOTION_HINTS_PER_FRAME).map(|&(age, dx, dy)| (age as usize, [dx.saturating_mul(4), dy.saturating_mul(4)])).collect();
    }

    pub(crate) fn set_motion_hints(&mut self, vectors: &[(i32, i32)]) {
        let current: Vec<[i32; 2]> = vectors.iter().take(MOTION_HINTS_PER_FRAME).map(|&(dx, dy)| [dx.saturating_mul(4), dy.saturating_mul(4)]).collect();
        let mut hints = current.clone();
        for &v in &self.search.previous_frame_hints {
            if !hints.contains(&v) {
                hints.push(v);
            }
        }
        self.search.motion_hints = hints;
        self.search.previous_frame_hints = current;
    }

    /// 파면 단계: 후보 MB(`candidates`)마다 변환 결정의 비용이 묶음 견적(`bundle_quote(mbx, mby, 비용 상한)`)보다 작으면 변환,
    /// 아니면 묶음으로 정한다. 어느 쪽을 먼저 셀지는 `decide_macroblock` 이 정한다(결과는 같고 시간만 다르다).
    /// 변환 MB 는 수준값 · 복원까지 마쳐 둔다 — 같은 장의 `encode` 가 쓴다.
    /// 가로 띠도 여기서 정한다. 띠 수는 이 장의 추정 변환 비트로 정하는데 그 값은 결정이 끝나야 나오므로, 결정은 직전 장의 띠 수(초기화 장은
    /// 상한)로 나눈 띠에서 벡터 예측 · 문맥 비용을 재고(벡터 예측이 띠 위쪽을 보지 않는다) 끝난 뒤 띠를 다시 나눈다. 두 수가 같으면 띠도 같고,
    /// 다르면 비용 추정만 조금 어긋난다 — 복원은 띠와 무관하다(화면내 DC 예측은 띠를 가리지 않는다).
    /// `intra_only` = 초기화 장(참조가 빈 평면): skip 과 화면내만 견준다.
    /// `transform` 을 채우고 (변환으로 고른 MB 의 변환 비트 추정 합, 무손실로 고른 MB 의 무손실 비트 추정 합)을 돌려준다.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decide_frame(
        &mut self,
        picture: &[u32],
        candidates: &[bool],
        intra_only: bool,
        q: u8,
        threads: &EncoderThreads,
        bundle_quote: &(dyn Fn(usize, usize, f64) -> BundleQuote + Sync),
        transform: &mut [bool],
        history: [&[u32]; TRANSFORM_REFERENCES_MAX],
        changed_blocks: &[bool],
    ) -> (u64, u64) {
        self.older_references_in_frame = !intra_only && !self.search.older_hints.is_empty();
        let mbs = (self.mbs_wide * self.mbs_high) as usize;
        let mut decided = std::mem::take(&mut self.search.decided);
        decided.resize_with(mbs, OnceLock::new);
        let frequent = frequent_transform_vectors(&decided, &self.search.decided_last_frame);
        for &mb in &self.search.decided_last_frame {
            decided[mb].take();
        }
        self.search.decided_last_frame.clear();
        self.search.decided_last_frame.extend(candidates.iter().enumerate().filter(|(_, &c)| c).map(|(mb, _)| mb));
        let mut band_top = vec![0; self.mbs_high as usize];
        let provisional_bands_allowed = self.search.previous_frame_bands_allowed.unwrap_or(TRANSFORM_BANDS_MAX);
        for band in &choose_transform_bands(candidates, self.mbs_wide as usize, provisional_bands_allowed) {
            band_top[band.start as usize..band.end as usize].fill(band.start);
        }
        let step = transform_step(q as i32);
        let mut frame = FrameDecision {
            layer: self,
            frame_vectors: FrameVectorList::default(),
            picture,
            candidates,
            decided: &decided,
            band_top: &band_top,
            intra_only,
            history,
            changed_blocks,
            step,
            lambda: transform_lambda(q),
            inter: DeadzoneQuantizer::new(step, false),
            intra: DeadzoneQuantizer::new(step, true),
        };
        // 목록 = 이번 장 표본 MB 에서 찾은 벡터, 남는 칸에 직전 장에 많이 쓴 벡터
        // (직전 장 것만 쓰면 움직임이 느려지는 지도 이동에서 MB 들이 한 장 늦은 벡터로 끌려가 화질을 잃었다)
        let sampled = if intra_only { Vec::new() } else { frame.sample_frame_motion(threads) };
        frame.frame_vectors = FrameVectorList::from_vectors(sampled.into_iter().chain(frequent));
        threads.run_wavefront(self.mbs_wide as usize, self.mbs_high as usize, 1, &|x, y| frame.decide_macroblock(x as i32, y as i32, bundle_quote));
        let frame_vectors = frame.frame_vectors;
        drop(frame);
        self.frame_vectors = frame_vectors;
        let (mut transform_bits, mut exact_bits) = (0u64, 0u64);
        transform.fill(false);
        for &mb in &self.search.decided_last_frame {
            if let Some(d) = decided[mb].get() {
                transform[mb] = d.transform;
                if d.transform {
                    transform_bits += d.estimated_bits as u64;
                } else {
                    exact_bits += d.estimated_bits as u64;
                }
            }
        }
        self.search.decided = decided;
        let bands_allowed = (transform_bits / 8 / TRANSFORM_BAND_MIN_ESTIMATED_BYTES) as usize;
        self.search.previous_frame_bands_allowed = Some(bands_allowed);
        self.search.bands = choose_transform_bands(candidates, self.mbs_wide as usize, bands_allowed);
        (transform_bits, exact_bits)
    }

    /// 변환 MB(`mask`)를 부호화해 `out` 에 쓰고 캔버스의 부호화 블록(`coded_blocks`)에 복원을 쓴다. 같은 장의 `decide_frame` 이
    /// 변환으로 정한 MB 만 받는다. 띠마다 다른 스레드가 장 시작 확률에서 부호화하고, 다음 장은 마지막 띠가 끝난 확률에서 시작한다.
    /// `alongside` 는 마무리(디블로킹)와 함께 돌릴 남의 일이다(`finish_frame`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &mut self,
        canvas: &mut [u32],
        mask: &[bool],
        coded_blocks: &[bool],
        q: u8,
        threads: &EncoderThreads,
        alongside: Option<&(dyn Fn() + Sync)>,
        out: &mut Vec<u8>,
    ) {
        self.begin_frame(q);
        let decided = std::mem::take(&mut self.search.decided);
        let bands = std::mem::take(&mut self.search.bands);
        let (mbs_wide, stamp, references, chroma_block) = (self.mbs_wide, self.stamp, self.references_available(), self.profile.chroma_block());
        let syntaxes: Vec<Mutex<TransformBandSyntax>> = band_syntaxes(&mut self.mb_info, &mut self.vectors, &mut self.grids, mbs_wide, stamp, &bands, &self.model, self.frame_vectors, references, chroma_block)
            .into_iter()
            .map(Mutex::new)
            .collect();
        let parts: Vec<Mutex<Vec<u8>>> = bands.iter().map(|_| Mutex::new(Vec::new())).collect();
        let decided_transform = |mb: usize| decided.get(mb).and_then(|slot| slot.get()).filter(|m| m.transform).expect("decide_frame chose this macroblock for the transform layer");
        threads.run(bands.len(), &|band| {
            let mut guard = syntaxes[band].lock().unwrap_or_else(|e| e.into_inner());
            let syntax = &mut *guard;
            let mut encoder = RangeEncoder::new(Vec::new());
            let mut corrupt = false;
            let mut d = MacroblockData::default();
            for mby in bands[band].clone() {
                for mbx in 0..mbs_wide {
                    let mb = (mby * mbs_wide + mbx) as usize;
                    if mask[mb] {
                        code_decided_macroblock(syntax, &mut encoder, mbx, mby, decided_transform(mb), &mut d, &mut corrupt);
                    }
                }
            }
            assert!(!corrupt, "transform encoder produced a value the syntax cannot carry");
            *parts[band].lock().unwrap_or_else(|e| e.into_inner()) = encoder.finish();
        });
        let mut syntaxes: Vec<TransformBandSyntax> = syntaxes.into_iter().map(|s| s.into_inner().unwrap_or_else(|e| e.into_inner())).collect();
        self.model = syntaxes.pop().expect("at least one band").model;
        drop(syntaxes);
        let parts: Vec<Vec<u8>> = parts.into_iter().map(|p| p.into_inner().unwrap_or_else(|e| e.into_inner())).collect();
        out.push(self.older_references_in_frame as u8);
        put_frame_vector_list(out, &self.frame_vectors);
        put_transform_band_header(out, &bands, &parts);
        for part in &parts {
            out.extend_from_slice(part);
        }
        self.store_decided_pixels(&decided, mask, threads);
        self.search.decided = decided;
        self.finish_frame(canvas, mask, coded_blocks, Some(threads), alongside);
    }

    /// 변환 MB 의 결정 단계 복원 화소를 현재 평면에 옮긴다(디블로킹 전 모습 — 복호기가 MB 마다 쓰는 것과 같다). MB 줄마다 나눠 한다.
    fn store_decided_pixels(&mut self, decided: &[OnceLock<DecidedMacroblock>], mask: &[bool], threads: &EncoderThreads) {
        let (mbs_wide, mbs_high) = (self.mbs_wide as usize, self.mbs_high as usize);
        // 평면마다 (줄 간격, 여백, MB 한 변)
        let layout = self.current.each_ref().map(|p| (p.stride, PLANE_MARGIN as usize, p.macroblock as usize));
        let [a, b, c] = &mut self.current;
        let rows: Vec<Mutex<[&mut [i16]; 3]>> =
            a.macroblock_rows(mbs_high).into_iter().zip(b.macroblock_rows(mbs_high)).zip(c.macroblock_rows(mbs_high)).map(|((a, b), c)| Mutex::new([a, b, c])).collect();
        threads.run(rows.len(), &|mby| {
            let mut planes = rows[mby].lock().unwrap_or_else(|e| e.into_inner());
            for mbx in 0..mbs_wide {
                let mb = mby * mbs_wide + mbx;
                let Some(m) = mask[mb].then(|| decided[mb].get()).flatten() else {
                    continue;
                };
                for ((plane, from), &(stride, margin, size)) in planes.iter_mut().zip(&m.pixels.planes).zip(&layout) {
                    put_macroblock_rows(plane, stride, margin + mbx * size, size, from);
                }
            }
        });
    }
}

fn code_decided_macroblock<C: BinaryCoder>(syntax: &mut TransformBandSyntax, encoder: &mut C, mbx: i32, mby: i32, m: &DecidedMacroblock, d: &mut MacroblockData, corrupt: &mut bool) {
    let p = &m.pick;
    (d.skip, d.intra, d.t16, d.weighted, d.weight_scale, d.weight_offset, d.mv, d.four_vectors) =
        (p.skip, p.intra, p.t16, p.weighted, p.weight_scale, p.weight_offset, p.mv, p.four_vectors);
    (d.sharp_chroma, d.split4, d.reference) = (p.sharp_chroma, p.split4, p.reference);
    let (blocks, count) = transform_blocks(mbx, mby, p.t16, syntax.chroma_block);
    for (b, block) in blocks[..count].iter().enumerate() {
        let n = block.5;
        for (to, &from) in d.levels[b][..n * n].iter_mut().zip(&m.levels[b][..n * n]) {
            *to = from as i32;
        }
    }
    syntax.code_macroblock(encoder, mbx, mby, d, corrupt);
}

/// 시험용: 지난 장에 변환으로 정한 MB 마다 (화면내?, 밝기 보상?, 칸 벡터 넷?, 참조 번호).
#[cfg(test)]
impl TransformLayer {
    pub(crate) fn decided_tools(&self) -> Vec<(bool, bool, bool, usize)> {
        let decided = self.search.decided_last_frame.iter().filter_map(|&mb| self.search.decided.get(mb).and_then(|slot| slot.get()));
        decided.filter(|d| d.transform && !d.pick.skip).map(|d| (d.pick.intra, d.pick.weighted, d.pick.four_vectors.is_some(), d.pick.reference)).collect()
    }
}

/// 시작 확률 표 학습용: 방금 부호화한 장의 변환 MB(`mask`)를 새 모델 · 띠 하나로 다시 부호화하며 적응 비트마다 (0 의 수, 1 의 수)를 센다
/// (차례는 `TransformModel::tables_mut`).
#[cfg(test)]
pub(crate) fn count_initial_transform_events(layer: &mut TransformLayer, mask: &[bool]) -> Vec<[u64; 2]> {
    let model = crate::transform_coefficients::TransformModel::untrained();
    let (mbs_wide, mbs_high, stamp, frame_vectors) = (layer.mbs_wide, layer.mbs_high, layer.stamp, layer.frame_vectors);
    let decided = std::mem::take(&mut layer.search.decided);
    let (references, chroma_block) = (layer.references_available(), layer.profile.chroma_block());
    let mut syntax =
        band_syntaxes(&mut layer.mb_info, &mut layer.vectors, &mut layer.grids, mbs_wide, stamp, std::slice::from_ref(&(0..mbs_high)), &model, frame_vectors, references, chroma_block).pop().expect("one band");
    let mut encoder = crate::initial_probability_table::training::CountingEncoder::new();
    let (mut d, mut corrupt) = (MacroblockData::default(), false);
    for (mb, _) in mask.iter().enumerate().filter(|(_, &m)| m) {
        let (mbx, mby) = ((mb as i32) % mbs_wide, (mb as i32) / mbs_wide);
        let m = decided[mb].get().expect("decided macroblock");
        code_decided_macroblock(&mut syntax, &mut encoder, mbx, mby, m, &mut d, &mut corrupt);
    }
    let counts = syntax.model.tables_mut().iter().flat_map(|table| encoder.counts_of(table)).collect();
    layer.search.decided = decided;
    counts
}

impl FrameDecision<'_> {
    /// 이번 장에 이미 변환으로 정해진 MB(왼쪽 · 위 줄은 파면 순서가 보장한다).
    fn transform_neighbour(&self, mbx: i32, mby: i32) -> Option<&DecidedMacroblock> {
        let l = self.layer;
        if mbx < 0 || mby < 0 || mbx >= l.mbs_wide || mby >= l.mbs_high {
            return None;
        }
        let mb = (mby * l.mbs_wide + mbx) as usize;
        self.candidates[mb].then(|| self.decided[mb].get()).flatten().filter(|d| d.transform)
    }

    /// 동영상 프로필: 변환층의 색이 4:2:0 이다.
    fn subsampled(&self) -> bool {
        self.layer.profile.chroma_block() == SUBSAMPLED_BLOCK
    }

    /// 원본 MB 와 복원(예측) MB 의 왜곡(x4 영역 SSE, 세 평면). 4:2:0 색은 올린 4:4:4 화소를 내리기 전 원본과 견준다(`OriginalChroma`).
    fn macroblock_error(&self, original: &OriginalChroma, source: &MacroblockPixels, reconstruction: &MacroblockPixels) -> i64 {
        if !self.subsampled() {
            return squared_error(source, reconstruction);
        }
        sum_of_squared_differences(&source.planes[0], &reconstruction.planes[0]) + (1..3).map(|p| original.error(p, &reconstruction.planes[p])).sum::<i64>()
    }

    /// `is_nearly_unchanged` 를 평면 하나에: 4:2:0 색은 8x8 의 SAD 를 x4 해 같은 평균 오차 문턱에 견준다.
    fn plane_is_nearly_unchanged(&self, plane: usize, source: &MacroblockPlane, previous: &MacroblockPlane) -> bool {
        if plane == 0 || !self.subsampled() {
            return self.is_nearly_unchanged(source, previous);
        }
        sum_of_absolute_differences8(source, previous) as i64 * 4 * 64 <= 256 * (self.step as i64 / 16) * EARLY_SKIP_SCALE
    }

    /// 평면 하나에서 어느 화소의 오차도 `max_error` 를 넘지 않는다(4:2:0 색은 8x8 칸만 본다).
    fn plane_within(&self, plane: usize, a: &MacroblockPlane, b: &MacroblockPlane, max_error: i32) -> bool {
        let side = if plane > 0 && self.subsampled() { SUBSAMPLED_BLOCK } else { 16 };
        a.chunks_exact(16).zip(b.chunks_exact(16)).take(side).all(|(x, y)| x[..side].iter().zip(&y[..side]).all(|(&p, &q)| (p as i32 - q as i32).abs() <= max_error))
    }

    /// MB 의 8x8 칸(행 우선 2x2)마다 이 장에 바뀌었나(화면 밖 칸은 false).
    fn changed_quadrants(&self, mbx: i32, mby: i32) -> [bool; 4] {
        let (blocks_wide, blocks_high) = ((self.layer.width / 8) as usize, (self.layer.height / 8) as usize);
        std::array::from_fn(|q| {
            let (bx, by) = (mbx as usize * 2 + (q & 1), mby as usize * 2 + (q >> 1));
            bx < blocks_wide && by < blocks_high && self.changed_blocks[by * blocks_wide + bx]
        })
    }

    /// 4:2:0 색 8x8 의 화면내 DC 예측: 이웃 = 왼쪽 · 왼위 · 위 MB 의 색 블록(이번 장 변환 MB 의 것) — 복호기의 `subsampled_chroma_dc` 와 같은 규칙.
    fn predicted_subsampled_dc(&self, plane: usize, mbx: i32, mby: i32) -> i32 {
        let dc = |x: i32, y: i32| self.transform_neighbour(x, y).map(|d| d.dc[plane][0]);
        dc_prediction(plane, dc(mbx - 1, mby), dc(mbx - 1, mby - 1), dc(mbx, mby - 1))
    }

    /// 문법의 벡터 예측(`TransformBandSyntax::predicted_vector`)과 같은 값: 같은 띠의 왼쪽 MB 오른쪽 위 칸 · 위 MB 왼쪽 아래 칸 ·
    /// 오른쪽 위 MB 왼쪽 아래 칸 벡터의 중앙값, 인터가 아니면 0.
    fn predicted_vector(&self, mbx: i32, mby: i32) -> [i32; 2] {
        let top = self.band_top[mby as usize];
        let get = |x: i32, y: i32, quadrant: usize| {
            (y >= top).then(|| self.transform_neighbour(x, y)).flatten().filter(|d| !d.pick.skip && !d.pick.intra).map_or([0, 0], |d| d.pick.quadrant_vector(quadrant))
        };
        let (a, b, c) = (get(mbx - 1, mby, 1), get(mbx, mby - 1, 2), get(mbx + 1, mby - 1, 2));
        [median(a[0], b[0], c[0]), median(a[1], b[1], c[1])]
    }

    /// 8x8 칸(cx, cy)의 복원 DC. 이 MB 안의 칸은 `local`(이미 복원한 블록만 Some), 바깥은 이번 장 변환 MB 의 기록.
    fn cell_dc(&self, plane: usize, cx: i32, cy: i32, mbx: i32, mby: i32, local: &[Option<i32>; 4]) -> Option<i32> {
        if cx < 0 || cy < 0 {
            return None;
        }
        let quadrant = ((cy & 1) * 2 + (cx & 1)) as usize;
        if (cx >> 1, cy >> 1) == (mbx, mby) {
            local[quadrant]
        } else {
            self.transform_neighbour(cx >> 1, cy >> 1).map(|d| d.dc[plane][quadrant])
        }
    }

    /// 복호기의 `predicted_dc` 와 같은 규칙.
    fn predicted_dc(&self, plane: usize, cx: i32, cy: i32, mbx: i32, mby: i32, local: &[Option<i32>; 4]) -> i32 {
        let dc = |x, y| self.cell_dc(plane, x, y, mbx, mby, local);
        dc_prediction(plane, dc(cx - 1, cy), dc(cx - 1, cy - 1), dc(cx, cy - 1))
    }

    /// 벡터 비트 추정 재료(`InterMacroblockPricing`). 문맥은 문법(`TransformBandSyntax::code_vector`)과 같다: 같은 띠의 왼쪽 · 위 변환 MB 가
    /// 각각 목록 벡터를 썼나, 왼쪽 MB 가 쓴 목록 번호.
    fn inter_macroblock_pricing(&self, mbx: i32, mby: i32, predicted: [i32; 2]) -> InterMacroblockPricing {
        let list = self.frame_vectors;
        let top = self.band_top[mby as usize];
        let model = &self.layer.model;
        let has_residual = |x: i32, y: i32| -> bool { (y >= top).then(|| self.transform_neighbour(x, y)).flatten().is_some_and(|d| d.residual) };
        let residual_flag = &model.inter_residual[has_residual(mbx - 1, mby) as usize + 2 * has_residual(mbx, mby - 1) as usize];
        let residual = [adaptive_bit_cost(residual_flag, false), adaptive_bit_cost(residual_flag, true)];
        // 참조 번호: 문법(`TransformBandSyntax::code_macroblock`)과 같은 나무 · 문맥(왼쪽 MB 의 참조 번호)
        let references = self.layer.references_available();
        let left_reference = self.transform_neighbour(mbx - 1, mby).filter(|d| !d.pick.skip && !d.pick.intra).map_or(TRANSFORM_REFERENCES_MAX, |d| d.pick.reference);
        let nodes = &model.reference_index[left_reference];
        let mut reference = [0.0; TRANSFORM_REFERENCES_MAX];
        for (k, bits) in reference.iter_mut().enumerate().take(references) {
            *bits = if references > 1 { adaptive_bit_cost(&nodes[0], k >> 1 == 1) + adaptive_bit_cost(&nodes[1 + (k >> 1)], k & 1 == 1) } else { 0.0 };
        }
        if list.as_slice().is_empty() {
            return InterMacroblockPricing { residual, reference, ..InterMacroblockPricing::without_list(predicted) };
        }
        let list_index = |x: i32, y: i32| -> Option<usize> {
            (y >= top)
                .then(|| self.transform_neighbour(x, y))
                .flatten()
                .filter(|d| !d.pick.skip && !d.pick.intra && d.pick.four_vectors.is_none())
                .and_then(|d| list.position(d.pick.mv))
        };
        let left = list_index(mbx - 1, mby);
        let listed_neighbours = left.is_some() as usize + 2 * list_index(mbx, mby - 1).is_some() as usize;
        let flag = &model.vector_from_list[listed_neighbours];
        let nodes = &model.vector_list_index[left.unwrap_or(FRAME_VECTORS_MAX)];
        let mut index = [0.0; FRAME_VECTORS_MAX];
        for (i, bits) in index.iter_mut().enumerate().take(list.as_slice().len()) {
            *bits = match list.index_bits() {
                0 => 0.0,
                1 => adaptive_bit_cost(&nodes[0], i == 1),
                _ => adaptive_bit_cost(&nodes[0], i >> 1 == 1) + adaptive_bit_cost(&nodes[1 + (i >> 1)], i & 1 == 1),
            };
        }
        InterMacroblockPricing { list, predicted, from_list: [adaptive_bit_cost(flag, false), adaptive_bit_cost(flag, true)], index, residual, reference }
    }

    /// 칸마다 벡터 넷: 후보 벡터(찾은 · 예측 · 0 · 목록 · 구조층 힌트 · 직전 장 이 칸 벡터)마다 쌍선형 예측의 칸별 SAD 를 재서
    /// 칸마다 SAD + √λ · 벡터 비트가 가장 싼 것을 고른다. 칸 비용 합 + [넷?] 비트가 벡터 하나의 비용(`sad16` + 비트)보다 작을 때만
    /// 넷을 돌려준다(그 뒤 다른 후보와 J 로 견준다). 넷을 써서 아낄 수 있는 것은 SAD 전부뿐이라, 벡터 하나의 비용이 넷의 최소
    /// 추가 비트보다 작으면 재지 않는다(비용 하한).
    #[allow(clippy::too_many_arguments)]
    fn four_vector_search(&self, source: &MacroblockPixels, mbx: i32, mby: i32, mv: [i32; 2], sad16: u32, pricing: &InterMacroblockPricing, lambda_sad: f32) -> Option<[[i32; 2]; 4]> {
        let l = self.layer;
        let (x0, y0) = (mbx * 16, mby * 16);
        let single = sad16 as f32 + lambda_sad * pricing.bits(mv);
        if single <= lambda_sad * FOUR_VECTORS_MIN_EXTRA_BITS {
            return None;
        }
        let mut tried = [[0i32; 2]; 4 + FRAME_VECTORS_MAX + 4];
        let mut count = 0;
        let (gx, gy) = (mbx * 2, mby * 2);
        let previous = [(gx, gy), (gx + 1, gy), (gx, gy + 1), (gx + 1, gy + 1)].map(|(x, y)| l.vectors[(y * l.mbs_wide * 2 + x) as usize]);
        let hint = l.search.motion_hints.first().copied();
        let mut best = [(f32::MAX, [0i32; 2]); 4];
        let mut prediction = [0i16; 256];
        for v in [mv, pricing.predicted, [0, 0]].into_iter().chain(pricing.list.as_slice().iter().copied()).chain(hint).chain(previous) {
            if tried[..count].contains(&v) || !l.vector_in_range(x0, y0, 16, v) {
                continue;
            }
            tried[count] = v;
            count += 1;
            interpolate_bilinear(&l.reference[0], x0, y0, v, &mut prediction);
            let bits = pricing.bits(v);
            for (quadrant, best) in best.iter_mut().enumerate() {
                let cost = quadrant_sum_of_absolute_differences(&source.planes[0], &prediction, quadrant) as f32 + lambda_sad * bits;
                if cost < best.0 {
                    *best = (cost, v);
                }
            }
        }
        let vectors = best.map(|(_, v)| v);
        if vectors.iter().all(|&v| v == vectors[0]) {
            return None;
        }
        let split: f32 = best.iter().map(|b| b.0).sum::<f32>() + lambda_sad;
        (split < single).then_some(vectors)
    }

    /// 탐색 출발점: 0 · 예측 벡터 · 직전 장 이 자리 벡터 · 구조층 힌트.
    fn search_starts(&self, mbx: i32, mby: i32, predicted: [i32; 2]) -> ([[i32; 2]; 4 + 2 * MOTION_HINTS_PER_FRAME], usize) {
        let l = self.layer;
        let previous = l.vectors[((mby * 2) * (l.mbs_wide * 2) + mbx * 2) as usize];
        let mut starts = [[0, 0]; 4 + 2 * MOTION_HINTS_PER_FRAME];
        let hints = &l.search.motion_hints;
        starts[1..3].copy_from_slice(&[predicted, previous]);
        starts[3..3 + hints.len()].copy_from_slice(hints);
        (starts, 3 + hints.len())
    }

    /// 성긴 전역 탐색: 후보 MB 를 `GLOBAL_SEARCH_SAMPLE_STEP` 마다 하나씩 골라 MB 결정과 같은 벡터 탐색을 하고(조기 skip 인 MB 는 빼고),
    /// 많이 나온 벡터 순(같으면 벡터 값 순)으로 돌려준다 — 이번 장의 지배 움직임을 결정 전에 알려는 것이다(MPEG-4 Visual 1999 의
    /// 전역 움직임 추정처럼 표본 블록의 벡터로 정한다). 표본마다 결과가 정해져 있어 스레드 수와 무관하다.
    fn sample_frame_motion(&self, threads: &EncoderThreads) -> Vec<[i32; 2]> {
        let l = self.layer;
        let sampled: Vec<usize> = self.candidates.iter().enumerate().filter(|(_, &c)| c).map(|(mb, _)| mb).step_by(GLOBAL_SEARCH_SAMPLE_STEP).collect();
        let found: Vec<OnceLock<Option<[i32; 2]>>> = sampled.iter().map(|_| OnceLock::new()).collect();
        threads.run(sampled.len(), &|k| {
            let (mbx, mby) = ((sampled[k] % l.mbs_wide as usize) as i32, (sampled[k] / l.mbs_wide as usize) as i32);
            let mut source = EMPTY_MACROBLOCK;
            load_macroblock_pixels(self.picture, l.width, l.height, mbx, mby, &mut source);
            let mut still = [0i16; 256];
            copy_macroblock_plane(&l.reference[0], mbx * 16, mby * 16, &mut still);
            let vector = (!self.is_nearly_unchanged(&source.planes[0], &still)).then(|| {
                let (mut starts, mut count) = self.search_starts(mbx, mby, [0, 0]);
                if let Some(v) = (k % COARSE_SEARCH_SAMPLE_STEP == 0).then(|| self.coarse_vector(mbx, mby)).flatten() {
                    starts[count] = v;
                    count += 1;
                }
                self.search_vector(&source.planes[0], mbx * 16, mby * 16, &starts[..count], &InterMacroblockPricing::without_list([0, 0]), self.lambda.sqrt()).0
            });
            let _ = found[k].set(vector);
        });
        let votes: Vec<[i32; 2]> = found.into_iter().filter_map(|f| f.into_inner().flatten()).collect();
        most_used_vectors(votes, GLOBAL_SEARCH_MIN_VOTES.max(sampled.len() / GLOBAL_SEARCH_MIN_VOTE_SHARE))
    }

    /// 성긴 탐색(`COARSE_SEARCH_SAMPLE_STEP`): MB 를 가운데 둔 32x32(화면 안으로 민 것)의 4x4 평균 밝기 8x8 을 참조 평면의 같은 크기
    /// 평균과 ±`COARSE_RANGE` 칸에서 SAD 로 견준다. 참조 영역은 화면 안만 본다. 반환 = 가장 작은 SAD 의 벡터(1/4 화소, 4화소 단위).
    fn coarse_vector(&self, mbx: i32, mby: i32) -> Option<[i32; 2]> {
        let l = self.layer;
        let (side, cell) = (COARSE_BLOCK * 4, 4);
        if l.width < side || l.height < side {
            return None;
        }
        let bx0 = (mbx * 16 - 8).clamp(0, l.width - side);
        let by0 = (mby * 16 - 8).clamp(0, l.height - side);
        let mut source = [0i32; (COARSE_BLOCK * COARSE_BLOCK) as usize];
        for (i, s) in source.iter_mut().enumerate() {
            let (cx, cy) = (bx0 + (i as i32 % COARSE_BLOCK) * cell, by0 + (i as i32 / COARSE_BLOCK) * cell);
            for y in cy..cy + cell {
                let row = &self.picture[(y * l.width) as usize..][..l.width as usize];
                *s += row[cx as usize..(cx + cell) as usize].iter().map(|&v| rgb_to_ycbcr(v)[0] as i32).sum::<i32>();
            }
        }
        // 참조의 4x4 평균 격자: 영역의 왼쪽 위 = 블록 자리 - 범위, 화면 밖 칸은 쓰지 않는다
        let span = COARSE_BLOCK + 2 * COARSE_RANGE;
        let (ax, ay) = (bx0 - COARSE_RANGE * cell, by0 - COARSE_RANGE * cell);
        let reference = &l.reference[0];
        let mut area = vec![i32::MIN; (span * span) as usize];
        for gy in 0..span {
            for gx in 0..span {
                let (x, y) = (ax + gx * cell, ay + gy * cell);
                if x < 0 || y < 0 || x + cell > l.width || y + cell > l.height {
                    continue;
                }
                let mut sum = 0i32;
                for r in y..y + cell {
                    let i = reference.index(x, r);
                    sum += reference.data[i..i + cell as usize].iter().map(|&v| v as i32).sum::<i32>();
                }
                area[(gy * span + gx) as usize] = sum;
            }
        }
        let mut best: Option<(u32, i32, [i32; 2])> = None;
        for dy in -COARSE_RANGE..=COARSE_RANGE {
            for dx in -COARSE_RANGE..=COARSE_RANGE {
                let mut sad = 0u32;
                let mut inside = true;
                'block: for by in 0..COARSE_BLOCK {
                    for bx in 0..COARSE_BLOCK {
                        let r = area[((by + dy + COARSE_RANGE) * span + bx + dx + COARSE_RANGE) as usize];
                        if r == i32::MIN {
                            inside = false;
                            break 'block;
                        }
                        sad += (source[(by * COARSE_BLOCK + bx) as usize] - r).unsigned_abs();
                    }
                }
                let key = (sad, dx.abs() + dy.abs(), [dx * cell * 4, dy * cell * 4]);
                if inside && best.is_none_or(|b| (key.0, key.1) < (b.0, b.1)) {
                    best = Some(key);
                }
            }
        }
        best.map(|b| b.2)
    }

    /// 앞 장 그대로여도 되는 평면: 평균 오차가 양자화 간격의 6/64 보다 작다(변환 방식 안의 가지치기에 쓰는 근사 문턱이다).
    fn is_nearly_unchanged(&self, source: &MacroblockPlane, previous: &MacroblockPlane) -> bool {
        sum_of_absolute_differences(source, previous) as i64 * 64 <= 256 * (self.step as i64 / 16) * EARLY_SKIP_SCALE
    }

    /// 평균 오차 문턱을 넘은 MB 를 두 가지로 한 번 더 거른다(둘 다 비용 비교 없이 결정을 건너뛰는 탐색 가지치기다).
    /// ① 어느 화소의 오차도 양자화 간격(/16)을 넘지 않는다 — 평평한 바탕 위의 선 · 글자 가장자리가 움직인 MB 는 오차가 몇 화소에 몰려
    ///    평균은 작은데, 그대로 두면 옛 자리에 잔상이 남아 뒤 장이 더 비싸게 고친다(반투명 창 · 화면 전환 애니메이션).
    /// ② 장 벡터 목록의 첫 벡터(이 장의 지배 움직임)가 0 이 아니면 그 벡터로 옮긴 예측의 밝기 SAD 가 그대로보다 작을 때 건너뛰지 않는다 —
    ///    지도를 끄는 장의 매끈한 영역은 그대로여도 평균 오차가 작지만 목록 벡터 하나(잔차 없음)가 거의 정확하다.
    fn early_skip_survives(&self, x0: i32, y0: i32, source: &MacroblockPixels, skip_prediction: &MacroblockPixels) -> bool {
        let l = self.layer;
        let max_error = self.step / 16;
        let within = if self.subsampled() {
            (0..3).all(|p| self.plane_within(p, &source.planes[p], &skip_prediction.planes[p], max_error))
        } else {
            source.planes.iter().zip(&skip_prediction.planes).all(|(a, b)| a.iter().zip(b).all(|(&x, &y)| (x as i32 - y as i32).abs() <= max_error))
        };
        if !within || self.intra_only {
            return within;
        }
        match self.frame_vectors.as_slice().first() {
            Some(&v) if v != [0, 0] && l.vector_in_range(x0, y0, 16, v) => {
                let mut moved = [0i16; 256];
                interpolate_bilinear(&l.reference[0], x0, y0, v, &mut moved);
                sum_of_absolute_differences(&source.planes[0], &moved) >= sum_of_absolute_differences(&source.planes[0], &skip_prediction.planes[0])
            }
            _ => true,
        }
    }

    /// 조기 skip 에서 풀려난 MB 에, 조기 skip 이 0 벡터에 하는 일을 장 벡터 목록의 첫 벡터에 한다: 그 벡터로 옮긴 실제 예측이 세 평면 모두
    /// 조기 skip 과 같은 문턱(평균 오차 · 화소 최대 오차) 안이면 탐색 없이 "인터 · 목록 첫 벡터 · 잔차 없음"으로 정한다. 지도를 끄는 장에서
    /// 풀려난 MB 의 대부분이 끝까지 재도 이 결정으로 갔다 — 전역 움직임을 따르는 MB 를 따로 재지 않는 것은 MPEG-4 Visual(1999)의 전역 움직임
    /// 보상과 같은 생각이고, 비트열은 그대로다. 색은 쌍선형부터 시험한다: 8탭부터 시험하면 장마다 다시 보간한 색이 날카로워지며 어긋나
    /// map_pan 이득의 2/3 를 잃었다. 풀려나지 않은 MB(0 벡터로 문턱을 못 넘은 MB)까지 이렇게 정하면 잔차로 고쳤어야 할 MB 가 잔차 없이 나가
    /// 지도 장면 이득의 대부분을 잃었다.
    fn early_list_vector(&self, mbx: i32, mby: i32, source: &MacroblockPixels, original: &OriginalChroma, out: &mut DecidedMacroblock) -> Option<(f32, i64)> {
        let l = self.layer;
        let (x0, y0) = (mbx * 16, mby * 16);
        let v = *self.frame_vectors.as_slice().first()?;
        if self.intra_only || v == [0, 0] || !l.vector_in_range(x0, y0, 16, v) {
            return None;
        }
        let max_error = self.step / 16;
        let close = |plane: usize, a: &MacroblockPlane, b: &MacroblockPlane| self.plane_is_nearly_unchanged(plane, a, b) && self.plane_within(plane, a, b, max_error);
        let mut prediction = EMPTY_MACROBLOCK;
        interpolate_luma_quarter_pel(&l.reference[0], x0, y0, v, &mut prediction.planes[0]);
        if !close(0, &source.planes[0], &prediction.planes[0]) {
            return None;
        }
        // 4:2:0 의 색은 쌍선형 하나뿐이고 [색 8탭?] 비트가 없다
        let fraction = has_fraction(&[v]) && !self.subsampled();
        let sharp = [false, true].into_iter().take(1 + fraction as usize).find(|&sharp| {
            if self.subsampled() {
                predict_subsampled_chroma(&l.reference, x0, y0, chroma_vector(v, None), &mut prediction);
            } else {
                for plane in 1..3 {
                    chroma_interpolation(sharp)(&l.reference[plane], x0, y0, v, &mut prediction.planes[plane]);
                }
            }
            (1..3).all(|p| close(p, &source.planes[p], &prediction.planes[p]))
        })?;
        // 비트 추정은 끝까지 잰 결정의 잔차 없는 인터(`consider_chroma` 의 배치 0)와 같은 셈이다 — 무손실 묶음과 같은 저울로 견주게
        let pricing = self.inter_macroblock_pricing(mbx, mby, self.predicted_vector(mbx, mby));
        let filter_bits = if fraction { adaptive_bit_cost(&l.model.sharp_chroma_prediction, sharp) } else { 0.0 };
        let bits = pricing.reference[0] + inter_vector_cost(&pricing, v, None) + filter_bits + pricing.residual[0];
        out.pick = MacroblockPick { t16: true, weight_scale: 64, mv: v, sharp_chroma: sharp, ..MacroblockPick::default() };
        out.pixels = prediction;
        Some((bits, self.macroblock_error(original, source, &prediction)))
    }

    /// 이웃(왼쪽, 줄 첫 MB 는 위)이 변환이면 변환부터 재고 그 비용을 묶음 추정의 상한으로, 아니면 묶음부터 세고 그 비용을 변환 탐색의
    /// 상한으로 넘긴다. 어느 차례든 상한은 비용 하한 비교라 결정은 같다 — 무손실 추정과 변환 탐색 중 질 쪽을 일찍 멈추려는 것이다.
    fn decide_macroblock(&self, mbx: i32, mby: i32, bundle_quote: &(dyn Fn(usize, usize, f64) -> BundleQuote + Sync)) {
        let l = self.layer;
        let mb = (mby * l.mbs_wide + mbx) as usize;
        if !self.candidates[mb] {
            return;
        }
        let mut source = EMPTY_MACROBLOCK;
        load_macroblock_pixels(self.picture, l.width, l.height, mbx, mby, &mut source);
        // 수준값은 여기서 한 번만 비운다 — `choose` 의 복원은 고른 배치의 블록만 채운다
        let mut decided = DecidedMacroblock {
            transform: false,
            pick: MacroblockPick::default(),
            estimated_bits: 0,
            residual: false,
            dc: [[0; 4]; 3],
            levels: [[0; 256]; 6],
            pixels: EMPTY_MACROBLOCK,
        };
        let (x, y) = (mbx as usize, mby as usize);
        let neighbour_is_transform = if mbx > 0 { self.transform_neighbour(mbx - 1, mby) } else { self.transform_neighbour(mbx, mby - 1) }.is_some();
        let (quote, transform_bits, distortion) = MACROBLOCK_WORKSPACE.with_borrow_mut(|work| {
            let work = work.get_or_insert_with(MacroblockWorkspace::new);
            if self.subsampled() {
                // 내리기 전 색을 왜곡 셈에 남기고 원본을 디코더가 참조로 내리는 것과 같은 식으로 내린다
                work.original = OriginalChroma { planes: [source.planes[1], source.planes[2]], counted: self.changed_quadrants(mbx, mby) };
                subsample_macroblock_chroma(&mut source);
            }
            if neighbour_is_transform {
                let (bits, distortion) = self.choose(mbx, mby, &source, f32::INFINITY, &mut decided, work);
                let transform_bits = bits.round() as u32;
                // 상한 −1 = 무손실 추정 없이 변환 쪽 단가만 받는다
                let transform_cost = bundle_quote(x, y, -1.0).transform_cost(transform_bits, distortion);
                (bundle_quote(x, y, transform_cost), transform_bits, distortion)
            } else {
                let quote = bundle_quote(x, y, f64::INFINITY);
                let (bits, distortion) = self.choose(mbx, mby, &source, quote.transform_ceiling(self.lambda), &mut decided, work);
                (quote, bits.round() as u32, distortion)
            }
        });
        if quote.transform_cost(transform_bits, distortion) >= quote.cost {
            decided.estimated_bits = quote.exact_bits;
        } else {
            decided.transform = true;
            decided.estimated_bits = transform_bits;
            let p = &decided.pick;
            decided.residual = !p.skip && (p.intra || decided.levels.as_flattened().iter().fold(0, |any, &v| any | v) != 0);
            for (plane, dc) in decided.dc.iter_mut().enumerate() {
                for (quadrant, v) in dc.iter_mut().enumerate() {
                    *v = quadrant_dc(&decided.pixels.planes[plane], quadrant);
                }
            }
        }
        // 파면 순서상 이 칸은 이 스레드만 채운다
        let _ = self.decided[mb].set(decided);
    }

    /// MB 하나의 결정. `out` 에 결정과(변환으로 보낼 때 쓸) 수준값 · 복원 화소를 남긴다. 반환 = (비트 추정, 왜곡 SSE(x4 영역)).
    /// `ceiling` = 이 값(J) 이상인 변환 결정은 묶음에 지므로 그런 후보는 끝까지 재지 않는다(`BundleQuote::transform_ceiling`).
    fn choose(&self, mbx: i32, mby: i32, source: &MacroblockPixels, ceiling: f32, out: &mut DecidedMacroblock, work: &mut MacroblockWorkspace) -> (f32, i64) {
        let l = self.layer;
        let (x0, y0) = (mbx * 16, mby * 16);
        let lambda = self.lambda;
        let mut skip_prediction = EMPTY_MACROBLOCK;
        if self.subsampled() {
            predict_unweighted(&l.reference, x0, y0, [0, 0], false, &mut skip_prediction);
        } else {
            for (plane, p) in skip_prediction.planes.iter_mut().enumerate() {
                copy_macroblock_plane(&l.reference[plane], x0, y0, p);
            }
        }
        let skip_error = self.macroblock_error(&work.original, source, &skip_prediction);
        // 조기 skip 은 세 평면을 다 본다 — 밝기만 보면 밝기가 같고 색만 바뀐 화면이 영영 안 나간다
        let nearly_unchanged = (0..3).all(|p| self.plane_is_nearly_unchanged(p, &source.planes[p], &skip_prediction.planes[p]));
        let freed = nearly_unchanged && !self.early_skip_survives(x0, y0, source, &skip_prediction);
        out.pick = MacroblockPick { skip: true, ..MacroblockPick::default() };
        out.pixels = skip_prediction;
        if nearly_unchanged && !freed {
            return (1.0, skip_error);
        }
        if freed {
            if let Some(decided) = self.early_list_vector(mbx, mby, source, &work.original, out) {
                return decided;
            }
        }
        let mut best = BestSoFar { choice: BestChoice::Skip, cost: f32::MAX, distortion: 0 };
        best.consider(BestChoice::Skip, lambda, 1.0, skip_error);

        let inter_sad = if self.intra_only { u32::MAX } else { self.choose_inter(mbx, mby, source, ceiling, freed, &mut best, work) };
        let intra = self.intra_trial(mbx, mby, source, &work.original, inter_sad, ceiling, &mut best, &mut work.intra);
        let bits = (best.cost - best.distortion as f32) / lambda;
        match best.choice {
            BestChoice::Skip => {}
            BestChoice::Inter(k, layout) => {
                let c = &work.candidates[k];
                out.pick = MacroblockPick {
                    // 잔차 없음(layout 0)은 문법으로 16x16 플래그 + 빈 블록 셋이다
                    t16: layout != 8,
                    split4: if layout == 8 { c.luma8_split } else { [false; 4] },
                    weighted: c.weighted,
                    weight_scale: c.weight_scale,
                    weight_offset: c.weight_offset,
                    mv: c.mv,
                    four_vectors: c.four_vectors,
                    sharp_chroma: c.sharp_chroma,
                    reference: c.reference,
                    ..MacroblockPick::default()
                };
                self.reconstruct_inter(mbx, mby, c, layout, out);
            }
            BestChoice::Intra { t16 } => {
                assert!(intra, "intra was tried");
                out.pick = MacroblockPick { intra: true, t16, ..MacroblockPick::default() };
                self.reconstruct_intra(mbx, mby, &work.intra, t16, out);
            }
        }
        (bits, best.distortion)
    }

    /// 인터 후보를 재서 `best` 에 견주고 `candidates` 에 남긴다. 반환 = 인터의 가장 작은 밝기 SAD(화면내를 잴지 정하는 하한).
    /// `freed` = 조기 skip 에서 풀려난(거의 그대로인) MB: 탐색 · 칸 벡터 넷 · 밝기 보상 · 앞 장 참조 없이 0 · 예측 · 목록 첫 벡터만 진짜 J 로
    /// 견준다. 풀려난 MB 가 탐색과 후보 측정을 다 돌면 인코드 시간이 기준보다 늘었다(map_pan x1.05, ui_anim x1.18).
    fn choose_inter(
        &self,
        mbx: i32,
        mby: i32,
        source: &MacroblockPixels,
        ceiling: f32,
        freed: bool,
        best: &mut BestSoFar,
        work: &mut MacroblockWorkspace,
    ) -> u32 {
        let l = self.layer;
        let (x0, y0) = (mbx * 16, mby * 16);
        let lambda = self.lambda;
        let lambda_sad = lambda.sqrt();
        let predicted = self.predicted_vector(mbx, mby);
        let pricing = self.inter_macroblock_pricing(mbx, mby, predicted);
        let (starts, start_count) = self.search_starts(mbx, mby, predicted);
        let (mv, sad16, cheapest_listed) = if freed {
            let mut still = [0i16; 256];
            copy_macroblock_plane(&l.reference[0], x0, y0, &mut still);
            let listed = self.frame_vectors.as_slice().first().copied().filter(|&v| v != [0, 0] && l.vector_in_range(x0, y0, 16, v));
            ([0, 0], sum_of_absolute_differences(&source.planes[0], &still), listed)
        } else {
            self.search_vector(&source.planes[0], x0, y0, &starts[..start_count], &pricing, lambda_sad)
        };
        // 후보(벡터 · 밝기 보상 · 칸 벡터 넷)마다 밝기 예측을 만들고 SATD + √λ · 벡터 비트로 줄을 세워, 앞의 `INTER_CANDIDATES_MEASURED` 개만
        // 변환 · 양자화까지 한 진짜 J 로 견준다 — 후보 셋 넷의 변환이 MB 결정 시간의 대부분이었다
        let MacroblockWorkspace { lumas, candidates, sharp_prediction, sharp_levels, history, original, .. } = work;
        let mut proposals = [None::<InterProposal>; INTER_CANDIDATES_MAX];
        let mut proposed = 0;
        let mut inter_sad = sad16;
        let mut propose = |mv: [i32; 2], weight: Option<(i32, i32)>, four_vectors: Option<[[i32; 2]; 4]>, luma: usize, plane: &MacroblockPlane, reference: usize| {
            let vector_cost = pricing.reference[reference]
                + match four_vectors {
                    Some(vectors) => 1.0 + four_vector_bits(&pricing, &vectors) + 1.0,
                    None => inter_vector_cost(&pricing, mv, weight),
                };
            let satd = match weight {
                Some((scale, offset)) => {
                    let mut weighted = *plane;
                    apply_weight_to_plane(&mut weighted, true, scale, offset);
                    sum_of_absolute_transformed_differences(&source.planes[0], &weighted)
                }
                None => sum_of_absolute_transformed_differences(&source.planes[0], plane),
            };
            let rank = satd as f32 + lambda_sad * vector_cost;
            proposals[proposed] = Some(InterProposal { mv, reference, weight, four_vectors, vector_cost, luma, rank });
            proposed += 1;
        };
        // 밝기 예측(8탭)은 벡터마다 한 번 — 밝기 보상 후보는 같은 예측에 a · b 만 입힌다
        let mut predicted_vectors = [[0i32; 2]; VECTOR_LUMAS_MAX];
        let mut predicted_count = 0;
        let mut luma_prediction_for = |lumas: &mut [MacroblockPlane; LUMA_PREDICTIONS_MAX], v: [i32; 2]| -> usize {
            if let Some(i) = predicted_vectors[..predicted_count].iter().position(|&w| w == v) {
                return i;
            }
            interpolate_luma_quarter_pel(&l.reference[0], x0, y0, v, &mut lumas[predicted_count]);
            predicted_vectors[predicted_count] = v;
            predicted_count += 1;
            predicted_count - 1
        };
        let i = luma_prediction_for(lumas, mv);
        propose(mv, None, None, i, &lumas[i], 0);
        // 예측 벡터 그대로(벡터 차분 0)도 따로 비교한다 — 잡음 속 ±1/4 화소 흔들림이 벡터 비트를 먹는다
        if predicted != mv && l.vector_in_range(x0, y0, 16, predicted) {
            let i = luma_prediction_for(lumas, predicted);
            propose(predicted, None, None, i, &lumas[i], 0);
        }
        // 목록 벡터는 번호 비트가 싸다 — 탐색이 1/4 화소 옆을 골랐어도 비용으로 다시 견준다
        if let Some(v) = cheapest_listed.filter(|&v| v != mv && v != predicted) {
            let i = luma_prediction_for(lumas, v);
            propose(v, None, None, i, &lumas[i], 0);
        }
        if let Some(vectors) = (!freed).then(|| self.four_vector_search(source, mbx, mby, mv, sad16, &pricing, lambda_sad)).flatten() {
            four_vector_plane(&l.reference[0], x0, y0, &vectors, interpolate_luma_quarter_pel, &mut lumas[FOUR_VECTOR_LUMA]);
            propose(vectors[0], None, Some(vectors), FOUR_VECTOR_LUMA, &lumas[FOUR_VECTOR_LUMA], 0);
        }
        // 밝기 보상은 찾은 벡터 · 0 벡터 · 예측 벡터 셋에 각각 시험한다: 밝기가 바뀌면 보상 없는 SAD 탐색이 엉뚱한 벡터를 고르기 쉽다
        let mut tried: [[i32; 2]; 3] = [[i32::MIN; 2]; 3];
        for (k, v) in [mv, [0, 0], predicted].into_iter().enumerate() {
            if freed || tried.contains(&v) || !l.vector_in_range(x0, y0, 16, v) {
                continue;
            }
            tried[k] = v;
            let i = luma_prediction_for(lumas, v);
            if let Some((scale, offset, weighted_sad)) = weighted_prediction_fit(&source.planes[0], &lumas[i], lambda_sad, sad16) {
                inter_sad = inter_sad.min(weighted_sad);
                propose(v, Some((scale, offset)), None, i, &lumas[i], 0);
            }
        }
        if l.older_references_in_frame && !freed {
            for (h, &(age, v)) in l.search.older_hints.iter().enumerate() {
                if l.vector_in_range(x0, y0, 16, v) {
                    load_history_macroblock(self.history[age], l.width, l.height, x0 + (v[0] >> 2), y0 + (v[1] >> 2), history);
                    let i = FOUR_VECTOR_LUMA + 1 + h;
                    lumas[i] = history.planes[0];
                    propose(v, None, None, i, &lumas[i], age);
                }
            }
        }
        let proposals = &mut proposals[..proposed];
        proposals.sort_by(|a, b| a.as_ref().expect("proposed").rank.total_cmp(&b.as_ref().expect("proposed").rank));
        // 줄의 첫 후보보다 근사 비용이 `INTER_RANK_SCALE` 배 넘게 큰 후보는 진짜 J 를 재지 않는다
        let first_rank = proposals.first().and_then(|p| p.as_ref()).map_or(0.0, |p| p.rank);
        let within_reach = |p: &Option<InterProposal>| p.as_ref().is_some_and(|p| p.rank <= first_rank * INTER_RANK_SCALE);
        let count = proposals.iter().take(INTER_CANDIDATES_MEASURED).take_while(|p| within_reach(p)).count();
        for (c, p) in candidates.iter_mut().zip(proposals.iter().flatten().take(count)) {
            self.inter_candidate(source, p, &lumas[p.luma], c);
        }
        let candidates = &mut candidates[..count];
        // 밝기 비용(+ 벡터 비트)이 하한이다 — 싼 후보부터 색을 더해 보고, 하한이 지금 최선 이상이면 색을 재지 않는다
        let lower_bound = |c: &InterCandidate| -> f32 {
            let no_residual = c.luma_squared_error as f32 + lambda * pricing.residual[0];
            lambda * c.vector_cost + (c.luma8.0.min(c.luma16.0) + lambda * pricing.residual[1]).min(no_residual)
        };
        let mut order: [usize; INTER_CANDIDATES_MEASURED] = std::array::from_fn(|i| i);
        let order = &mut order[..count];
        order.sort_by(|&a, &b| lower_bound(&candidates[a]).total_cmp(&lower_bound(&candidates[b])));
        for &k in order.iter() {
            let c = &mut candidates[k];
            if lower_bound(c) >= best.cost.min(ceiling) {
                continue;
            }
            let filter_bits = self.chroma_filter_bits(c, false);
            let motion = c.chroma_motion();
            let [_, cb, cr] = &mut c.prediction.planes;
            let chroma = self.chroma_trial(source, original, motion, x0, y0, false, [cb, cr], &mut c.chroma_levels);
            self.consider_chroma(k, c, &chroma, filter_bits, &pricing, best);
        }
        // 8탭 색은 쌍선형으로 고른 가장 싼 인터 후보에서만 더 잰다(벡터를 먼저 고르고 필터를 고르는 두 단계 — Wedi 2002 의 필터 선택 차례).
        // 4:2:0 에는 8탭 색이 없다
        if let (BestChoice::Inter(k, _), false) = (best.choice, self.subsampled()) {
            let c = &mut candidates[k];
            if has_fraction(&c.four_vectors.unwrap_or([c.mv; 4])) {
                let before = best.cost;
                let [sharp_cb, sharp_cr] = &mut *sharp_prediction;
                let sharp = self.chroma_trial(source, original, c.chroma_motion(), x0, y0, true, [sharp_cb, sharp_cr], sharp_levels);
                self.consider_chroma(k, c, &sharp, self.chroma_filter_bits(c, true), &pricing, best);
                if best.cost < before {
                    c.sharp_chroma = true;
                    c.prediction.planes[1..3].copy_from_slice(sharp_prediction);
                    c.chroma_levels = *sharp_levels;
                }
            }
        }
        inter_sad
    }

    /// 이 장의 양자화기(화면내 · 인터)와 λ 로 `quantize_and_reduce_block`.
    fn quantize_and_reduce<const N: usize>(&self, coefficients: &[i32; N], levels: &mut [i32; N], zigzag_position: &[u8; N], zigzag: &[usize], kind: usize, intra: bool) -> QuantizedBlockStats {
        let quantizer = if intra { &self.intra } else { &self.inter };
        quantize_and_reduce_block(coefficients, levels, zigzag_position, zigzag, quantizer, self.step, kind, intra, self.lambda)
    }

    /// [색 8탭?] 의 비트(장 시작 확률) — 벡터에 부화소 몫이 없거나 4:2:0 이면 문법에 없다.
    fn chroma_filter_bits(&self, c: &InterCandidate, sharp: bool) -> f32 {
        if !self.subsampled() && has_fraction(&c.four_vectors.unwrap_or([c.mv; 4])) {
            adaptive_bit_cost(&self.layer.model.sharp_chroma_prediction, sharp)
        } else {
            0.0
        }
    }

    /// 후보 k 의 배치 셋(잔차 없음 · 8x8 · 16x16)을 이 색 예측으로 견준다.
    fn consider_chroma(&self, k: usize, c: &InterCandidate, chroma: &ChromaTrial, filter_bits: f32, pricing: &InterMacroblockPricing, best: &mut BestSoFar) {
        let lambda = self.lambda;
        let vector_bits = c.vector_cost + filter_bits;
        let residual_bits = vector_bits + pricing.residual[1] + chroma.bits;
        best.consider(BestChoice::Inter(k, 0), lambda, vector_bits + pricing.residual[0], c.luma_squared_error + chroma.error);
        best.consider(BestChoice::Inter(k, 8), lambda, residual_bits + c.luma8.1, c.luma8.2 + chroma.distortion);
        best.consider(BestChoice::Inter(k, 16), lambda, residual_bits + c.luma16.1, c.luma16.2 + chroma.distortion);
    }

    /// 인터 후보의 색 예측(필터 하나)을 `predictions` 에, 그 잔차의 수준값(행 우선)을 `levels` 에 쓰고 비용을 돌려준다.
    #[allow(clippy::too_many_arguments)]
    fn chroma_trial(
        &self,
        source: &MacroblockPixels,
        original: &OriginalChroma,
        c: ChromaMotion,
        x0: i32,
        y0: i32,
        sharp: bool,
        predictions: [&mut MacroblockPlane; 2],
        levels: &mut [[i32; 256]; 2],
    ) -> ChromaTrial {
        if self.subsampled() {
            return self.subsampled_chroma_trial(source, original, c, x0, y0, predictions, levels);
        }
        let mut trial = ChromaTrial { error: 0, bits: 0.0, distortion: 0 };
        for (k, (prediction, levels)) in predictions.into_iter().zip(levels.iter_mut()).enumerate() {
            let plane = k + 1;
            if c.reference > 0 {
                let mut pixels = EMPTY_MACROBLOCK;
                load_history_macroblock(self.history[c.reference], self.layer.width, self.layer.height, x0 + (c.mv[0] >> 2), y0 + (c.mv[1] >> 2), &mut pixels);
                *prediction = pixels.planes[plane];
            }
            let reference = &self.layer.reference[plane];
            match c.four_vectors {
                _ if c.reference > 0 => {}
                None => chroma_interpolation(sharp)(reference, x0, y0, c.mv, prediction),
                Some(vectors) => four_vector_plane(reference, x0, y0, &vectors, chroma_interpolation(sharp), prediction),
            }
            if let Some(scale) = c.weight_scale {
                // 색에는 오프셋이 없다
                apply_weight_to_plane(prediction, false, scale, 0);
            }
            trial.error += sum_of_squared_differences(&source.planes[plane], prediction);
            let coefficients = forward_dct16_of_residual(&source.planes[plane], Some(prediction));
            let stats = self.quantize_and_reduce(&coefficients, levels, &ZIGZAG_POSITION16, &ZIGZAG16, 2, false);
            trial.bits += estimated_block_bits(2, false, &stats);
            trial.distortion += stats.distortion;
        }
        trial
    }

    /// `chroma_trial` 의 4:2:0 판: 색 8x8 둘(쌍선형 하나, 앞 장 참조는 내린 화면), 왜곡은 올린 4:4:4 화소 대 원본(`OriginalChroma`).
    #[allow(clippy::too_many_arguments)]
    fn subsampled_chroma_trial(
        &self,
        source: &MacroblockPixels,
        original: &OriginalChroma,
        c: ChromaMotion,
        x0: i32,
        y0: i32,
        predictions: [&mut MacroblockPlane; 2],
        levels: &mut [[i32; 256]; 2],
    ) -> ChromaTrial {
        let mut pixels = EMPTY_MACROBLOCK;
        if c.reference > 0 {
            load_history_macroblock(self.history[c.reference], self.layer.width, self.layer.height, x0 + (c.mv[0] >> 2), y0 + (c.mv[1] >> 2), &mut pixels);
            subsample_macroblock_chroma(&mut pixels);
        } else {
            predict_subsampled_chroma(&self.layer.reference, x0, y0, chroma_vector(c.mv, c.four_vectors.as_ref()), &mut pixels);
        }
        let mut trial = ChromaTrial { error: 0, bits: 0.0, distortion: 0 };
        for (k, (prediction, levels)) in predictions.into_iter().zip(levels.iter_mut()).enumerate() {
            let plane = k + 1;
            *prediction = pixels.planes[plane];
            if let Some(scale) = c.weight_scale {
                // 색에는 오프셋이 없다
                apply_weight_to_plane(prediction, false, scale, 0);
            }
            trial.error += original.error(plane, prediction);
            let coefficients = forward_dct8_of_residual(&source.planes[plane], Some(prediction), 0, 0);
            let levels: &mut [i32; 64] = (&mut levels[..64]).try_into().expect("64 levels");
            let stats = self.quantize_and_reduce(&coefficients, levels, &ZIGZAG_POSITION8, &ZIGZAG8, 0, false);
            trial.bits += estimated_block_bits(0, false, &stats);
            trial.distortion += original.reconstruction_error(plane, levels, self.step, BlockPrediction::Inter(prediction));
        }
        trial
    }

    /// 인터 후보의 밝기 쪽 비용까지를 `c` 에 쓴다. 색 예측 · 색 비용은 하한을 넘긴 뒤에만 채운다.
    fn inter_candidate(&self, source: &MacroblockPixels, p: &InterProposal, luma: &MacroblockPlane, c: &mut InterCandidate) {
        let lambda = self.lambda;
        let (weight_scale, weight_offset) = p.weight.unwrap_or((64, 0));
        (c.mv, c.reference, c.four_vectors, c.vector_cost) = (p.mv, p.reference, p.four_vectors, p.vector_cost);
        (c.sharp_chroma, c.weighted, c.weight_scale, c.weight_offset) = (false, p.weight.is_some(), weight_scale, weight_offset);
        c.luma8_split = [false; 4];
        let prediction = &mut c.prediction.planes[0];
        *prediction = *luma;
        if p.weight.is_some() {
            apply_weight_to_plane(prediction, true, weight_scale, weight_offset);
        }
        let prediction = &c.prediction.planes[0];
        c.luma_squared_error = sum_of_squared_differences(&source.planes[0], prediction);
        // 비트에 8x8 은 0.5, 16x16 은 1 비트(배치 플래그 몫)를 더한다
        let (mut bits8, mut distortion8) = (0.5, 0i64);
        for (b, levels) in c.luma8_levels.iter_mut().enumerate() {
            let (ox, oy) = ((b & 1) * 8, (b >> 1) * 8);
            let coefficients = forward_dct8_of_residual(&source.planes[0], Some(prediction), ox, oy);
            let stats = self.quantize_and_reduce(&coefficients, levels, &ZIGZAG_POSITION8, &ZIGZAG8, 0, false);
            let (mut bits, mut distortion) = (estimated_block_bits(0, false, &stats), stats.distortion);
            if let Some((split_levels, split_bits, split_distortion)) = self.split_trial(&source.planes[0], prediction, ox, oy, distortion as f32 + lambda * bits) {
                *levels = split_levels;
                c.luma8_split[b] = true;
                (bits, distortion) = (split_bits, split_distortion);
            }
            bits8 += bits;
            distortion8 += distortion;
        }
        let coefficients = forward_dct16_of_residual(&source.planes[0], Some(prediction));
        let stats = self.quantize_and_reduce(&coefficients, &mut c.luma16_levels, &ZIGZAG_POSITION16, &ZIGZAG16, 2, false);
        let bits16 = 1.0 + estimated_block_bits(2, false, &stats);
        c.luma8 = (distortion8 as f32 + lambda * bits8, bits8, distortion8);
        c.luma16 = (stats.distortion as f32 + lambda * bits16, bits16, stats.distortion);
    }

    /// 인터 밝기 8x8 하나를 4x4 넷으로: 나눈 쪽의 J 가 `unsplit_cost` 보다 작을 때만 (4x4 넷의 행 우선 수준값, 비트, 왜곡).
    /// 4x4 의 비트는 8x8 표로 잰다(같은 문법의 작은 블록). 나눔 플래그 몫 1비트 + 빈 블록 넷이 하한이라 그것도 못 이기면 재지 않는다.
    fn split_trial(&self, source: &MacroblockPlane, prediction: &MacroblockPlane, ox: usize, oy: usize, unsplit_cost: f32) -> Option<([i32; 64], f32, i64)> {
        let lambda = self.lambda;
        let empty = ESTIMATED_BLOCK_BITS[0][0];
        if unsplit_cost <= lambda * (1.0 + 4.0 * empty) {
            return None;
        }
        let (mut levels, mut bits, mut distortion) = ([0i32; 64], 1.0f32, 0i64);
        let quad = forward_dct4_quad_of_residual(source, Some(prediction), ox, oy);
        for (coefficients, part) in quad.iter().zip(levels.chunks_exact_mut(16)) {
            let part: &mut [i32; 16] = part.try_into().expect("16 levels");
            let stats = self.quantize_and_reduce(coefficients, part, &ZIGZAG_POSITION4, &ZIGZAG4, 0, false);
            bits += estimated_block_bits(0, false, &stats);
            distortion += stats.distortion;
        }
        (distortion as f32 + lambda * bits < unsplit_cost).then_some((levels, bits, distortion))
    }

    /// 화면내 후보: 8x8 평균에서의 SAD 가 인터보다 작을 때만 잰다(화면내 잔차가 인터보다 클 것으로 보이는 MB 를 건너뛰는 근사 가지치기).
    /// 밝기 두 배치를 먼저 재고, 밝기 비용만으로 지금 최선을 못 이기면 색은 재지 않는다. 견주었으면(`trial` 을 다 채웠으면) true.
    #[allow(clippy::too_many_arguments)]
    fn intra_trial(&self, mbx: i32, mby: i32, source: &MacroblockPixels, original: &OriginalChroma, inter_sad: u32, ceiling: f32, best: &mut BestSoFar, trial: &mut IntraTrial) -> bool {
        let lambda = self.lambda;
        let mut intra_sad = 0u32;
        for b in 0..4 {
            let (ox, oy) = ((b & 1) * 8, (b >> 1) * 8);
            let mut sum = 0i32;
            for y in 0..8 {
                for x in 0..8 {
                    sum += source.planes[0][(oy + y) * 16 + ox + x] as i32;
                }
            }
            let mean = (sum + 32) >> 6;
            for y in 0..8 {
                for x in 0..8 {
                    intra_sad += (source.planes[0][(oy + y) * 16 + ox + x] as i32 - mean).unsigned_abs();
                }
            }
        }
        if intra_sad >= inter_sad {
            return false;
        }
        let (cx, cy) = (mbx * 2, mby * 2);
        // 8x8: 블록 차례로 양자화 → 복원(다음 블록의 DC 예측이 이 블록의 복원 DC 를 읽는다)
        let (mut bits8, mut distortion8) = (0.5f32, 0i64);
        let mut local = [None; 4];
        for b in 0..4 {
            let (ox, oy) = ((b & 1) * 8, (b >> 1) * 8);
            let dc = self.predicted_dc(0, cx + (b & 1) as i32, cy + (b >> 1) as i32, mbx, mby, &local);
            let mut coefficients = forward_dct8_of_residual(&source.planes[0], None, ox, oy);
            coefficients[0] -= dc;
            let mut raster = [0i32; 64];
            let stats = self.quantize_and_reduce(&coefficients, &mut raster, &ZIGZAG_POSITION8, &ZIGZAG8, 0, true);
            bits8 += estimated_block_bits(0, true, &stats);
            distortion8 += stats.distortion;
            for (k, &at) in ZIGZAG8.iter().enumerate() {
                trial.luma8_levels[b][k] = raster[at];
            }
            reconstruct_transform_block(0, &trial.luma8_levels[b], 64, 8, &ZIGZAG8, self.step, BlockPrediction::Intra(dc), ox, oy, &mut trial.luma8_pixels);
            local[b] = Some(quadrant_dc(&trial.luma8_pixels, b));
        }
        let none = [None; 4];
        let dc16 = self.predicted_dc(0, cx, cy, mbx, mby, &none);
        let mut coefficients = forward_dct16_of_residual(&source.planes[0], None);
        coefficients[0] -= dc16 * 2;
        let stats = self.quantize_and_reduce(&coefficients, &mut trial.luma16_levels, &ZIGZAG_POSITION16, &ZIGZAG16, 2, true);
        let bits16 = 1.0 + estimated_block_bits(2, true, &stats);
        let luma_cost = (distortion8 as f32 + lambda * bits8).min(stats.distortion as f32 + lambda * bits16);
        if luma_cost + lambda * 2.0 >= best.cost.min(ceiling) {
            return false;
        }
        let (mut chroma_bits, mut chroma_distortion) = (0.0, 0i64);
        for plane in (1..3).filter(|_| self.subsampled()) {
            let dc = self.predicted_subsampled_dc(plane, mbx, mby);
            let mut coefficients = forward_dct8_of_residual(&source.planes[plane], None, 0, 0);
            coefficients[0] -= dc;
            let levels: &mut [i32; 64] = (&mut trial.chroma_levels[plane - 1][..64]).try_into().expect("64 levels");
            let stats = self.quantize_and_reduce(&coefficients, levels, &ZIGZAG_POSITION8, &ZIGZAG8, 0, true);
            chroma_bits += estimated_block_bits(0, true, &stats);
            chroma_distortion += original.reconstruction_error(plane, levels, self.step, BlockPrediction::Intra(dc));
        }
        for plane in (1..3).filter(|_| !self.subsampled()) {
            let mut coefficients = forward_dct16_of_residual(&source.planes[plane], None);
            coefficients[0] -= self.predicted_dc(plane, cx, cy, mbx, mby, &none) * 2;
            let levels = &mut trial.chroma_levels[plane - 1];
            let stats = self.quantize_and_reduce(&coefficients, levels, &ZIGZAG_POSITION16, &ZIGZAG16, 2, true);
            chroma_bits += estimated_block_bits(2, true, &stats);
            chroma_distortion += stats.distortion;
        }
        best.consider(BestChoice::Intra { t16: false }, lambda, bits8 + chroma_bits + 2.0, distortion8 + chroma_distortion);
        best.consider(BestChoice::Intra { t16: true }, lambda, bits16 + chroma_bits + 2.0, stats.distortion + chroma_distortion);
        true
    }

    /// 행 우선 수준값을 지그재그 순 i16 으로.
    fn store_levels(raster: &[i32], zigzag: &[usize], out: &mut [i16; 256]) {
        for (o, &at) in out.iter_mut().zip(zigzag) {
            *o = raster[at] as i16;
        }
    }

    fn reconstruct_inter(&self, mbx: i32, mby: i32, c: &InterCandidate, layout: usize, out: &mut DecidedMacroblock) {
        if layout == 0 {
            out.pixels = c.prediction;
            return;
        }
        let (blocks, count) = transform_blocks(mbx, mby, layout == 16, self.layer.profile.chroma_block());
        for (b, &(plane, ox, oy, _, _, n)) in blocks[..count].iter().enumerate() {
            let prediction = BlockPrediction::Inter(&c.prediction.planes[plane]);
            if plane == 0 && n == 8 && c.luma8_split[b] {
                for (s, raster) in c.luma8_levels[b].chunks_exact(16).enumerate() {
                    for (k, &at) in ZIGZAG4.iter().enumerate() {
                        out.levels[b][s * 16 + k] = raster[at] as i16;
                    }
                }
                let levels: [i32; 64] = std::array::from_fn(|k| out.levels[b][k] as i32);
                reconstruct_split_block(&levels, self.step, prediction, ox as usize, oy as usize, &mut out.pixels.planes[0]);
                continue;
            }
            let zigzag: &[usize] = if n == 16 { &ZIGZAG16 } else { &ZIGZAG8 };
            let raster: &[i32] = match (plane, n) {
                (0, 8) => &c.luma8_levels[b],
                (0, _) => &c.luma16_levels,
                _ => &c.chroma_levels[plane - 1],
            };
            Self::store_levels(raster, zigzag, &mut out.levels[b]);
            let levels: [i32; 256] = std::array::from_fn(|k| out.levels[b][k] as i32);
            reconstruct_transform_block(plane, &levels, n * n, n, zigzag, self.step, prediction, ox as usize, oy as usize, &mut out.pixels.planes[plane]);
        }
    }

    fn reconstruct_intra(&self, mbx: i32, mby: i32, trial: &IntraTrial, t16: bool, out: &mut DecidedMacroblock) {
        let (cx, cy) = (mbx * 2, mby * 2);
        let none = [None; 4];
        let mut b = 0;
        if t16 {
            Self::store_levels(&trial.luma16_levels, &ZIGZAG16, &mut out.levels[0]);
            let levels: [i32; 256] = std::array::from_fn(|k| out.levels[0][k] as i32);
            let dc = self.predicted_dc(0, cx, cy, mbx, mby, &none);
            reconstruct_transform_block(0, &levels, 256, 16, &ZIGZAG16, self.step, BlockPrediction::Intra(dc), 0, 0, &mut out.pixels.planes[0]);
            b = 1;
        } else {
            for (k, levels) in trial.luma8_levels.iter().enumerate() {
                for (o, &v) in out.levels[k].iter_mut().zip(levels) {
                    *o = v as i16;
                }
            }
            out.pixels.planes[0] = trial.luma8_pixels;
            b += 4;
        }
        for plane in 1..3 {
            let (n, zigzag, dc): (usize, &[usize], i32) =
                if self.subsampled() { (8, &ZIGZAG8, self.predicted_subsampled_dc(plane, mbx, mby)) } else { (16, &ZIGZAG16, self.predicted_dc(plane, cx, cy, mbx, mby, &none)) };
            Self::store_levels(&trial.chroma_levels[plane - 1], zigzag, &mut out.levels[b]);
            let levels: [i32; 256] = std::array::from_fn(|k| out.levels[b][k] as i32);
            reconstruct_transform_block(plane, &levels, n * n, n, zigzag, self.step, BlockPrediction::Intra(dc), 0, 0, &mut out.pixels.planes[plane]);
            b += 1;
        }
    }

    /// 인터 탐색 비용: 쌍선형 1/4 화소 근사 SAD + √λ · 벡터 비트.
    fn vector_cost(&self, source: &MacroblockPlane, x0: i32, y0: i32, mv: [i32; 2], pricing: &InterMacroblockPricing, lambda_sad: f32) -> f32 {
        if !self.layer.vector_in_range(x0, y0, 16, mv) {
            return f32::MAX;
        }
        let sad = bilinear_sum_of_absolute_differences(&self.layer.reference[0], x0, y0, mv, source);
        sad as f32 + lambda_sad * pricing.bits(mv)
    }

    /// 장 벡터 목록(1/4 화소 그대로)과 후보(정수 화소로 내림) → 큰 단계(8) 다이아몬드 → 정수 화소 다이아몬드 → 반 → 1/4 화소.
    /// 반환 = (벡터, 그 SAD, 목록에서 SAD + 벡터 비용이 가장 싼 벡터).
    fn search_vector(&self, source: &MacroblockPlane, x0: i32, y0: i32, starts: &[[i32; 2]], pricing: &InterMacroblockPricing, lambda_sad: f32) -> ([i32; 2], u32, Option<[i32; 2]>) {
        let mut best = ([0, 0], f32::MAX);
        for &v in pricing.list.as_slice() {
            let c = self.vector_cost(source, x0, y0, v, pricing, lambda_sad);
            if c < best.1 {
                best = (v, c);
            }
        }
        let cheapest_listed = (best.1 < f32::MAX).then_some(best.0);
        for &c in starts {
            let c = [c[0] & !3, c[1] & !3];
            if c == best.0 && best.1 < f32::MAX {
                continue;
            }
            let v = self.vector_cost(source, x0, y0, c, pricing, lambda_sad);
            if v < best.1 {
                best = (c, v);
            }
        }
        let diamond = [(1, 0), (-1, 0), (0, 1), (0, -1)];
        for step in [8, 4] {
            for _ in 0..8 {
                let centre = best.0;
                let mut improved = false;
                for (dx, dy) in diamond {
                    let c = [centre[0] + dx * step, centre[1] + dy * step];
                    let v = self.vector_cost(source, x0, y0, c, pricing, lambda_sad);
                    if v < best.1 {
                        best = (c, v);
                        improved = true;
                    }
                }
                if !improved {
                    break;
                }
            }
        }
        let ring = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];
        for step in [2, 1] {
            let centre = best.0;
            for (dx, dy) in ring {
                let c = [centre[0] + dx * step, centre[1] + dy * step];
                let v = self.vector_cost(source, x0, y0, c, pricing, lambda_sad);
                if v < best.1 {
                    best = (c, v);
                }
            }
        }
        let sad = best.1 - lambda_sad * pricing.bits(best.0);
        (best.0, sad.max(0.0) as u32, cheapest_listed)
    }
}

/// [넷?] 다음 칸 넷의 벡터 비트 추정. 목록에 없는 칸 벡터가 앞 칸과 같으면 예측이 맞아 차 0 둘(약 2비트)로 보고, 그 밖은 MB 단위로 센다.
fn four_vector_bits(pricing: &InterMacroblockPricing, vectors: &[[i32; 2]; 4]) -> f32 {
    let mut bits = 0.0;
    for (quadrant, &v) in vectors.iter().enumerate() {
        let repeated = pricing.list.position(v).is_none() && vectors[..quadrant].contains(&v);
        bits += if repeated { pricing.from_list[0] + 2.0 } else { pricing.bits(v) };
    }
    bits
}

/// 8x8 칸(행 우선 2x2) 하나의 SAD.
fn quadrant_sum_of_absolute_differences(a: &MacroblockPlane, b: &MacroblockPlane, quadrant: usize) -> u32 {
    let (ox, oy) = ((quadrant & 1) * 8, (quadrant >> 1) * 8);
    let mut sum = 0u32;
    for y in oy..oy + 8 {
        for (x, z) in a[y * 16 + ox..y * 16 + ox + 8].iter().zip(&b[y * 16 + ox..y * 16 + ox + 8]) {
            sum += (*x as i32 - *z as i32).unsigned_abs();
        }
    }
    sum
}

fn squared_error(a: &MacroblockPixels, b: &MacroblockPixels) -> i64 {
    (0..3).map(|p| sum_of_squared_differences(&a.planes[p], &b.planes[p])).sum()
}

/// 블록 밝기 보상 a · p + b 를 최소제곱으로 맞춘다. 보상한 SAD + 그 비트가 보상 없는 SAD 보다 작을 때만 (a, b, 보상한 SAD).
fn weighted_prediction_fit(source: &MacroblockPlane, prediction: &MacroblockPlane, lambda_sad: f32, plain_sad: u32) -> Option<(i32, i32, u32)> {
    let (mut sx, mut sy, mut sxx, mut sxy) = (0i64, 0i64, 0i64, 0i64);
    for (&p, &s) in prediction.iter().zip(source) {
        let (x, y) = (p as i64, s as i64);
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
    }
    let denominator = 256 * sxx - sx * sx;
    let scale = if denominator > 256 * 256 * 16 { ((256 * sxy - sx * sy) * 64 + denominator / 2).div_euclid(denominator).clamp(0, 128) as i32 } else { 64 };
    // 오프셋은 싣는 단위의 배수로만 고른다(가까운 배수로 반올림)
    let unit = WEIGHT_OFFSET_UNIT as i64;
    let offset = ((sy * 64 - scale as i64 * sx) / (256 * 64)).clamp(-1020, 1020);
    let offset = ((offset + unit / 2).div_euclid(unit) * unit).clamp(-1020 / unit * unit, 1020 / unit * unit) as i32;
    if scale == 64 && offset == 0 {
        return None;
    }
    let mut weighted = *prediction;
    apply_weight_to_plane(&mut weighted, true, scale, offset);
    let weighted_sad = sum_of_absolute_differences(source, &weighted);
    if (weighted_sad as f32) + lambda_sad * weight_value_bits(scale, offset) < plain_sad as f32 {
        Some((scale, offset, weighted_sad))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 아닌 자리 비트로 줄인 결과(`reduce_quantized_block_by_mask`)와 양자화째 한 커널(`quantize_and_reduce_block`)이 지그재그 훑기
    /// (`reduce_quantized_block`, 스칼라 참조)와 모든 입력에서 같다 — 수준값과 재료 넷 모두. 그대로 · 고립 ±1 지우기 · 전부 0 세 갈래가 다
    /// 충분히 나왔는지도 센다(한 갈래만 시험하면 나머지가 틀려도 초록이다).
    #[test]
    fn reducing_by_the_nonzero_mask_equals_the_zigzag_scan() {
        let mut seed = 99u64;
        let mut next = move |range: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % range.max(1)
        };
        let mut outcomes = [0usize; 3];
        let rounds = if cfg!(debug_assertions) { 3000 } else { 30000 };
        for round in 0..rounds {
            let step = crate::transform_layer::TRANSFORM_STEP[round % 64];
            let intra = round % 2 == 1;
            let quantizer = DeadzoneQuantizer::new(step, intra);
            let lambda = [transform_lambda((round % 64) as u8), 0.0, transform_lambda((round % 64) as u8) * 40.0, 1e9][(round / 64) % 4];
            // 장마다 0 의 비율을 바꿔 성긴 블록(고립 ±1)과 빽빽한 블록을 다 낸다
            let zeros = next(16);
            let c: [i32; 256] = std::array::from_fn(|_| {
                let sign = if next(2) == 0 { -1 } else { 1 };
                match next(16) {
                    k if k < zeros => 0,
                    0..=9 => sign * next(step as u64 / 8 + 2) as i32,
                    10..=12 => sign * next(step as u64 / 2 + 2) as i32,
                    13..=14 => sign * next(5000) as i32,
                    _ => [i32::MIN, i32::MAX, 1 << 20, -(1 << 20), 32768, -32768, 32767, -32767][next(8) as usize],
                }
            });
            let c16: [i32; 16] = c[..16].try_into().expect("16");
            let c64: [i32; 64] = c[..64].try_into().expect("64");
            assert_reduce_by_mask_matches(&c16, &ZIGZAG_POSITION4, &ZIGZAG4, &quantizer, 0, intra, lambda, &mut outcomes);
            assert_reduce_by_mask_matches(&c64, &ZIGZAG_POSITION8, &ZIGZAG8, &quantizer, 0, intra, lambda, &mut outcomes);
            assert_reduce_by_mask_matches(&c, &ZIGZAG_POSITION16, &ZIGZAG16, &quantizer, 2, intra, lambda, &mut outcomes);
        }
        assert!(outcomes.iter().all(|&n| n > rounds / 20), "{outcomes:?}");
    }

    #[allow(clippy::too_many_arguments)]
    fn assert_reduce_by_mask_matches<const N: usize>(
        c: &[i32; N],
        position: &[u8; N],
        zigzag: &[usize],
        q: &DeadzoneQuantizer,
        kind: usize,
        intra: bool,
        lambda: f32,
        outcomes: &mut [usize; 3],
    ) {
        let mut levels = [0i32; N];
        let stats = quantize_block(c, &mut levels, position, q);
        let mask: NonzeroMask = std::array::from_fn(|w| (0..64).filter(|&j| levels.get(w * 64 + j).is_some_and(|&v| v != 0)).fold(0, |m, j| m | 1 << j));
        let (mut a, mut b, mut f) = (levels, levels, [0i32; N]);
        let x = reduce_quantized_block(c, &mut a, stats, zigzag, q.step, kind, intra, lambda);
        let y = reduce_quantized_block_by_mask(c, &mut b, stats, &mask, position, zigzag, q, q.step, kind, intra, lambda);
        let z = quantize_and_reduce_block(c, &mut f, position, zigzag, q, q.step, kind, intra, lambda);
        let wanted = (a, x.distortion, x.nonzero, x.length_sum, x.end);
        assert_eq!(wanted, (b, y.distortion, y.nonzero, y.length_sum, y.end));
        assert_eq!(wanted, (f, z.distortion, z.nonzero, z.length_sum, z.end));
        if stats.nonzero > 0 {
            outcomes[if x.nonzero == stats.nonzero { 0 } else if x.nonzero == 0 { 2 } else { 1 }] += 1;
        }
    }

    /// 변환 탐색을 `transform_ceiling` 에서 끊어도 결정이 같으려면, J 가 상한 이상인 변환은 어떤 비트 · 왜곡 조합이든 묶음에 져야 한다.
    #[test]
    fn a_transform_at_or_above_the_ceiling_never_beats_the_bundle() {
        let mut seed = 7u64;
        let mut next = |range: f64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64 * range
        };
        for q in [8u8, 24, 32, 40, 48, 56] {
            let lambda = transform_lambda(q);
            for _ in 0..20000 {
                let quote = BundleQuote {
                    cost: next(4.0e5),
                    exact_bits: 0,
                    transform_syntax_cost: next(50.0),
                    transform_bit_cost: lambda as f64 / 16.0 * (0.3 + next(2.0)),
                };
                let ceiling = quote.transform_ceiling(lambda);
                let bits = next(3000.0) as u32;
                let bits_estimate = bits as f32 + next(1.0) as f32 - 0.5;
                let distortion = next(4.0e6) as i64;
                if distortion as f32 + lambda * bits_estimate >= ceiling {
                    assert!(quote.transform_cost(bits, distortion) >= quote.cost, "q{q} bits {bits} distortion {distortion}");
                }
            }
        }
    }
}
