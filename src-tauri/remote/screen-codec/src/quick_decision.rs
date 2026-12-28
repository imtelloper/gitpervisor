//! 큰 블록 변환층(stc3)이 그릴 칸 고르기 — 16×16 칸마다 묶음(그대로 · 채우기 · 복사 · 무손실)의 비용과 변환의 싼 어림을 견준다.
//! 변환은 다섯 어림(직전 화면 그대로 · 움직임 · 움직임 + 잔차 · 화면내 밝기에 직전 화면의 색 · 화면내)을 늘 다 재어 가장 싼 하나를 쓴다. 비트 · 왜곡은 8×8 변환 ·
//! 양자화의 재료로 어림한다. 묶음의 비용은 새 화소 수로 센 하한을 먼저 보고, 하한으로 가려지지 않은 칸만 무손실 견적을 끝까지 센다.
//! 움직임은 부호기의 거친 탐색이 그 칸에서 찾은 벡터 하나다 — 장 전체의 움직임을 모아 보지 않는다.
//! 여기서 고른 벡터 · 수준값은 비트열에 쓰지 않는다: 변환으로 정한 칸은 부호기가 처음부터 다시 고른다. 그래서 어림이 틀려도 크기 · 화질만 달라진다.

use crate::encoder_threads::EncoderThreads;
use crate::large_block_predict::{predict_motion, Picture, NEUTRAL};
use crate::large_block_syntax::CELL;
use crate::structure_layer::run_busy_pieces;
use crate::transform_coefficients::ZIGZAG_POSITION8;
use crate::transform_kernels::*;
use crate::transform_layer::{transform_step, MacroblockPixels, EMPTY_MACROBLOCK};
use crate::transform_search::{estimated_block_bits, BundleQuote};

/// 변환 칸이 이만큼까지면 변환층을 부를 값이 있는지 다시 센다.
const FEW: usize = 32;
/// 변환층을 부르는 값(비트로 친 것 — 머리 비트보다 시간이 크다). 0 이면 타자 장 열에 아홉에서 몇 비트를 벌려고 부른다.
const CALL_BITS: f64 = 1000.0;
/// 어림한 왜곡(밝기, 색)에 곱하는 값 — 큰 변환 · 1/4 화소 · 거르기는 이 어림보다 덜 잃는다. 앞은 움직이거나 변하는 칸(곧 다시
/// 그려진다), 뒤는 새로 나타난 칸(한 번 흐리게 보내면 오래 남는다).
const MOVING_WEIGHT: [f32; 2] = [0.4, 0.65];
const FRESH_WEIGHT: [f32; 2] = [0.55, 0.9];
/// 방식 · 벡터의 고정 비트: 잔차 없는 화면간 · 화면간 · 화면내
const MODE_BITS: [f32; 3] = [4.0, 4.0, 10.0];

/// 한 장의 결정이 읽는 것(장 안에서 바뀌지 않는다).
pub(crate) struct QuickInputs<'a> {
    pub(crate) source: &'a Picture,
    /// 직전 화면과, 칸마다 거기서 찾은 벡터(1/4 화소). 초기화 장이면 없음 — 화면내만 견준다
    pub(crate) before: Option<(&'a Picture, &'a (dyn Fn(usize, usize) -> [i16; 2] + Sync))>,
    pub(crate) candidates: &'a [bool],
    pub(crate) quality: u8,
    /// 비트 하나의 비용
    pub(crate) bit_cost: f64,
    /// 새 화소 하나가 무손실에서 쓰는 비트의 하한(비용)
    pub(crate) fresh_cost: f64,
    /// 무손실로 남을 블록의 새 화소 수(`fresh_pixels`)
    pub(crate) fresh: &'a (dyn Fn(usize, usize) -> u32 + Sync),
    pub(crate) bundle_quote: &'a (dyn Fn(usize, usize, f64) -> BundleQuote + Sync),
}

#[derive(Clone, Copy, Default)]
struct Choice {
    transform: bool,
    /// 변환의 가장 싼 비용(변환으로 정한 칸만 뜻이 있다)
    cost: f64,
    /// 묶음으로 정했을 때의 무손실 비트 어림
    exact_bits: u32,
}

/// `transform` 을 채우고 묶음으로 정한 칸의 무손실 비트 어림 합을 돌려준다.
pub(crate) fn decide_transform_cells(inputs: &QuickInputs<'_>, threads: &EncoderThreads, transform: &mut [bool]) -> u64 {
    let across = inputs.source.width / CELL;
    let mut choices = vec![Choice::default(); transform.len()];
    let step = transform_step(inputs.quality as i32);
    let quantizers = [false, true].map(|intra| DeadzoneQuantizer::new(step, intra));
    run_busy_pieces(choices.chunks_mut(across), |cy| inputs.candidates[cy * across..][..across].contains(&true), &|jobs, work| threads.run(jobs, work), &|cy, row| {
        for (cx, choice) in row.iter_mut().enumerate().filter(|(cx, _)| inputs.candidates[cy * across + cx]) {
            *choice = choose(inputs, &quantizers, cx, cy);
        }
    });
    // 변환 칸이 몇 개뿐인 장은 그 이득이 변환층을 한 번 부르는 값에 못 미치면 통째로 묶음이다
    let few: Vec<usize> = (0..choices.len()).filter(|&cell| choices[cell].transform).take(FEW + 1).collect();
    if !few.is_empty() && few.len() <= FEW {
        let quotes: Vec<BundleQuote> = few.iter().map(|&cell| (inputs.bundle_quote)(cell % across, cell / across, f64::INFINITY)).collect();
        let gain: f64 = few.iter().zip(&quotes).map(|(&cell, quote)| quote.cost - choices[cell].cost).sum();
        if gain < CALL_BITS * inputs.bit_cost {
            for (&cell, quote) in few.iter().zip(&quotes) {
                (choices[cell].transform, choices[cell].exact_bits) = (false, quote.exact_bits);
            }
        }
    }
    transform.iter_mut().zip(&choices).for_each(|(transform, choice)| *transform = choice.transform);
    choices.iter().map(|choice| choice.exact_bits as u64).sum()
}

/// 변환의 다섯 어림을 다 재어 가장 싼 것 하나를 묶음과 견준다.
fn choose(inputs: &QuickInputs<'_>, [inter, intra]: &[DeadzoneQuantizer; 2], cx: usize, cy: usize) -> Choice {
    let quote = (inputs.bundle_quote)(cx, cy, -1.0);
    let mut cost = f64::INFINITY;
    let mut try_one = |bits: f32, distortion: [i64; 2], weight: [f32; 2]| {
        let distortion = distortion[0] as f32 * weight[0] + distortion[1] as f32 * weight[1];
        cost = cost.min(quote.transform_cost(bits.round() as u32, distortion as i64));
    };
    let source = pixels(inputs.source, cx, cy, [0, 0]);
    // 화면내의 예측은 평균 — 이웃이 대신할 몫 — 하나로 친다
    let (intra_bits, intra_luma) = coded_luma(&source, None, intra);
    if let Some((before, vector_at)) = inputs.before {
        let still = squared_errors(&source, &pixels(before, cx, cy, [0, 0]));
        try_one(MODE_BITS[0], still, MOVING_WEIGHT);
        // 색이 그대로면 색은 싣지 않는다
        try_one(intra_bits + MODE_BITS[2], [intra_luma, still[1]], MOVING_WEIGHT);
        let moved = pixels(before, cx, cy, vector_at(cx, cy));
        try_one(MODE_BITS[0], squared_errors(&source, &moved), MOVING_WEIGHT);
        let (luma, color) = (coded_luma(&source, Some(&moved), inter), coded_color(&source, &moved, inter, false));
        try_one(luma.0 + color.0 + MODE_BITS[1], [luma.1, color.1], MOVING_WEIGHT);
    }
    let mut flat = EMPTY_MACROBLOCK;
    for (plane, from) in flat.planes.iter_mut().zip(&source.planes).skip(1) {
        *plane = [((from.iter().map(|&v| v as i32).sum::<i32>() + 128) >> 8) as i16; 256];
    }
    let color = coded_color(&source, &flat, intra, true);
    try_one(intra_bits + color.0 + MODE_BITS[2], [intra_luma, color.1], FRESH_WEIGHT);
    // 새 화소 수로 센 하한보다도 싸면 무손실 견적은 세지 않는다
    if cost < quote.cost + (inputs.fresh)(cx, cy) as f64 * inputs.fresh_cost {
        return Choice { transform: true, cost, exact_bits: 0 };
    }
    let quote = (inputs.bundle_quote)(cx, cy, f64::INFINITY);
    let transform = cost < quote.cost;
    Choice { transform, cost, exact_bits: if transform { 0 } else { quote.exact_bits } }
}

/// 칸에서 `vector`(1/4 화소)만큼 옮긴 자리의 화소. 색은 0 을 가운데로 옮긴다 — 아래 어림 함수들이 그 범위로 자른다.
fn pixels(from: &Picture, cx: usize, cy: usize, vector: [i16; 2]) -> MacroblockPixels {
    let mut out = EMPTY_MACROBLOCK;
    out.planes.iter_mut().enumerate().for_each(|(plane, out)| predict_motion(from, plane, cx * CELL, cy * CELL, CELL, vector, out, CELL));
    out.planes[1..].iter_mut().flatten().for_each(|value| *value -= NEUTRAL);
    out
}

/// 밝기 · 색의 제곱 오차(×4 화소).
fn squared_errors(a: &MacroblockPixels, b: &MacroblockPixels) -> [i64; 2] {
    let [luma, cb, cr] = std::array::from_fn(|p| sum_of_squared_differences(&a.planes[p], &b.planes[p]));
    [luma, cb + cr]
}

/// 예측에서 남은 밝기 오차를 8×8 넷으로 바꿔 양자화했을 때의 (비트, 왜곡 — ×4 화소 SSE). 예측이 없으면(화면내) DC 는 이웃이 대신한다고 보고 뺀다.
fn coded_luma(source: &MacroblockPixels, prediction: Option<&MacroblockPixels>, quantizer: &DeadzoneQuantizer) -> (f32, i64) {
    (0..4).fold((0.0, 0), |sum, k| {
        let mut block = forward_dct8_of_residual(&source.planes[0], prediction.map(|p| &p.planes[0]), k % 2 * 8, k / 2 * 8);
        if prediction.is_none() {
            block[0] = 0;
        }
        let stats = quantize_block_with_nonzero_mask(&block, &mut [0; 64], &ZIGZAG_POSITION8, quantizer, &mut [0; 4]).0;
        (sum.0 + estimated_block_bits(0, prediction.is_none(), &stats), sum.1 + stats.distortion)
    })
}

/// 색 둘의 오차를 반 해상도 8×8 하나씩으로 보냈을 때의 (비트, 전 해상도 왜곡).
fn coded_color(source: &MacroblockPixels, prediction: &MacroblockPixels, quantizer: &DeadzoneQuantizer, intra: bool) -> (f32, i64) {
    (1..3).fold((0.0, 0), |sum, p| {
        let (mut block, mut levels) = (forward_dct8_of_downsampled_chroma_residual(&source.planes[p], &prediction.planes[p]), [0; 64]);
        if intra {
            block[0] = 0;
        }
        let stats = quantize_block_with_nonzero_mask(&block, &mut levels, &ZIGZAG_POSITION8, quantizer, &mut [0; 4]).0;
        (sum.0 + estimated_block_bits(0, intra, &stats), sum.1 + half_resolution_chroma_distortion(&levels, quantizer.step, &prediction.planes[p], &source.planes[p]))
    })
}

/// 고른 8×8 들(`blocks` — 칸 안 자리)에서 왼쪽 · 위 · 직전 화면의 같은 자리 어느 것과도 다른 화소 수. 무손실층은 이런 화소 하나에 여러 비트를 쓴다.
pub(crate) fn fresh_pixels(picture: &[u32], previous: &[u32], width: usize, cx: usize, cy: usize, blocks: [bool; 4]) -> u32 {
    let mut count = 0;
    for (k, _) in blocks.iter().enumerate().filter(|(_, &b)| b) {
        let (x, y) = (cx * CELL + k % 2 * 8, cy * CELL + k / 2 * 8);
        for at in (y..y + 8).map(|y| y * width + x) {
            let eight = |from: &[u32], at: usize| -> [u32; 8] { from[at..at + 8].try_into().expect("8 pixels") };
            // 그림 가장자리에서는 없는 이웃 대신 있는 이웃을 본다
            let (now, old) = (eight(picture, at), eight(previous, at));
            let above = if at >= width { eight(picture, at - width) } else { old };
            let left = if x > 0 { eight(picture, at - 1) } else { above };
            count += (0..8).map(|i| (now[i] != old[i] && now[i] != above[i] && now[i] != left[i]) as u32).sum::<u32>();
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 왼쪽은 (5, 3) 만큼 움직인 사진, 오른쪽 흰 바탕에는 새 획 몇 화소. 사진은 변환으로, 획은 묶음으로 가고 스레드 수와 상관없이 같아야 한다.
    #[test]
    fn a_moved_photo_goes_to_the_transform_and_new_strokes_stay_in_the_bundle() {
        const W: usize = 256;
        const H: usize = 128;
        let photo = |x: usize, y: usize| {
            let noise = ((x * 73 + y * 151) * (x + 3 * y + 7) >> 4) % 23;
            let v = |k: usize| (60 + (x * k + y * 2) / 5 % 120 + noise) as u32;
            v(1) << 16 | v(2) << 8 | v(3)
        };
        let draw = |dx: usize, dy: usize, strokes: bool| -> Vec<u32> {
            (0..W * H).map(|at| (at % W, at / W)).map(|(x, y)| if x < W / 2 { photo(x + dx, y + dy) } else if strokes && x == 200 && (68..76).contains(&y) { 0 } else { 0xffffff }).collect()
        };
        let (before, picture) = (draw(8, 8, false), draw(13, 11, true));
        let planes = |screen: &[u32]| {
            let (mut out, all) = (Picture::new(W, H).unwrap(), vec![true; W / CELL * H / CELL]);
            let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| (0..jobs).for_each(work);
            out.load(screen, W, &all, &run_jobs);
            out.extend(&all, crate::large_block_predict::MARGIN, &run_jobs);
            out
        };
        // 사진의 오른쪽 · 아래 끝 칸은 직전 화면에 없던 곳이라 뺀다
        let moved: Vec<bool> = (0..W / CELL * H / CELL).map(|cell| cell % (W / CELL) < W / 32 - 1 && cell / (W / CELL) < H / CELL - 1).collect();
        let candidates: Vec<bool> = moved.iter().enumerate().map(|(cell, &moved)| moved || cell == 4 * W / CELL + 200 / CELL).collect();
        let vectors: Vec<[i16; 2]> = moved.iter().map(|&moved| if moved { [20, 12] } else { [0, 0] }).collect();
        let fresh = |cx: usize, cy: usize| fresh_pixels(&picture, &before, W, cx, cy, [true; 4]);
        const BIT: f64 = 0.125;
        let bundle_quote = |cx: usize, cy: usize, limit: f64| {
            let exact_bits = if limit < 0.0 { 0 } else { 8 * fresh(cx, cy) };
            BundleQuote { cost: BIT * exact_bits as f64, exact_bits, transform_syntax_cost: BIT, transform_bit_cost: BIT * 0.45 }
        };
        let (source, before) = (planes(&picture), planes(&before));
        let inputs = QuickInputs { source: &source, before: Some((&before, &|cx, cy| vectors[cy * W / CELL + cx])), candidates: &candidates, quality: 8, bit_cost: BIT, fresh_cost: BIT * 3.0, fresh: &fresh, bundle_quote: &bundle_quote };
        for threads in [1, 3] {
            let mut transform = vec![false; candidates.len()];
            let exact_bits = decide_transform_cells(&inputs, &EncoderThreads::new(threads), &mut transform);
            assert_eq!(transform, moved);
            assert_eq!(exact_bits, 8); // 세로 획은 맨 위 화소만 새것이다
        }
    }
}
