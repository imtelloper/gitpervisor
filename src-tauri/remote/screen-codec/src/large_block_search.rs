//! 큰 블록 변환층의 부호기: 매크로블록마다 방식을 고르고(파면으로 나란히), 고른 것을 한 줄로 싣는다.
//!
//! 매크로블록 하나의 일은 한 번에 끝난다. 8비트 예측으로 모든 자르기 · 방식을 재어 어림값이 싼 차례로 세우고, 앞의 몇 개만 정확한 예측 · 변환 · 양자화로
//! 제곱 오차 + λ · 비트를 셈해 고른다(Sullivan · Wiegand 1998 의 라그랑주 고르기). 벡터의 어림 비트는 고정 표이고,
//! 마지막 비트는 장이 시작할 때의 확률 위에서 문법 함수를 그대로 돌려 센다 — 스레드 수와 상관없이 같은 바이트가 나온다.
//!
//! 벡터 후보는 (0, 0) · 이 자리의 거친 탐색(16×16 칸과 그것을 담은 구역) · 앞 장의 벡터뿐이다. 이번 장 이웃 블록의 벡터는 후보로 넣지 않는다 —
//! 이웃 벡터의 중앙값은 비트를 세는 기준이고, 그대로 쓰는 것은 따로 재는 [건너뜀] 하나다.

use crate::binary_range_coder::{BinaryCoder, CostCounter, RangeEncoder};
use crate::encoder_threads::EncoderThreads;
use crate::large_block_coefficients::{rank_table, BlockLevels, Corrupt, WrittenLevels};
use crate::large_block_filter::{code_strengths, threshold, STRENGTH_MAX};
use crate::large_block_kernels::*;
use crate::large_block_layer::{block_cells, cells_inside, code_reference_count, drop_outside, quantizers, touched_blocks, LargeBlockLayer, ReadBlock, Screen};
use crate::large_block_motion::{rough_bits, search_coarse, CoarseField, CoarseSearch, SearchPlanes, SourceLuma};
use crate::large_block_predict::{mark, predict_inter, predict_intra, predict_motion, vector_in_range, Picture, MARGIN};
use crate::large_block_syntax::*;
use std::sync::{Mutex, MutexGuard};

/// 1비트의 값 λ = 이것 · 간격²(제곱 오차는 ×4 화소). 뒤 장들이 기대는 첫 장은 조금 더 곱게 고른다. 개발용 장면에서 크기 · 화질로 맞춘 값이다.
const LAMBDA: f32 = 0.118;
const FIRST_FRAME_LAMBDA: f32 = 0.76;
/// 어림에서 1비트의 값 = 이것 · √λ / 4(8비트 화소의 절대값 합).
const ROUGH_PRICE: f32 = 1.2;
/// 어림값이 싼 차례로 이만큼의 방식만 정확히 셈한다.
const PLANS_MEASURED: usize = 3;
/// 조각마다 재 보는 변환 크기의 수(조각만 한 것부터 아래로).
const TRANSFORM_SIZES: usize = 3;
/// 1/4 화소까지 다듬는 참조의 수: 매크로블록 전체 · 16×16 조각.
const REFINED_REFERENCES: [usize; 2] = [2, 1];
/// 둘째 벡터를 찾아보는 가까운 참조의 수.
const SECOND_REFERENCES: usize = 2;
/// 두 예측이 뒤에 오는 조각들의 예측값을 어지럽히는 몫(비트).
const PAIR_BURDEN: f32 = 4.0;
/// 움직이는 자리의 화면내가 이웃의 기준값을 0 으로 만드는 몫(비트).
const INTRA_BURDEN: f32 = 8.0;
/// 점수의 합이 이보다 작은 변환 블록은 통째로 비운다(`isolated_score`).
const ISOLATED_SCORE_LEAST: u32 = 8;
/// 거르기 세기를 재는 매크로블록은 이쯤이다(장에 고르게 흩어 고른다).
const FILTER_SAMPLES: usize = 64;

const AREA: usize = BLOCK * BLOCK;

/// 한 평면의 변환 블록들(문법 차례): 블록마다 0 아닌 수준값의 수와 그 값들.
#[derive(Clone, Default)]
struct PlaneLevels {
    counts: Vec<u16>,
    levels: Vec<(u16, i16)>,
}

impl PlaneLevels {
    fn clear(&mut self) {
        self.counts.clear();
        self.levels.clear();
    }
}

/// 정한 매크로블록의 싣는 것.
#[derive(Clone, Default)]
struct Coded {
    /// 비었으면 이 층이 그리지 않는 매크로블록이다
    leaves: Vec<Leaf>,
    planes: [PlaneLevels; 3],
    /// 새로 부호화한 8×8 의 비트(줄 · 4 + 칸)
    fresh: u16,
}

/// 매크로블록 하나의 결정과 그 복원.
#[derive(Clone)]
struct Attempt {
    coded: Coded,
    pixels: [Vec<i16>; 3],
    /// 이웃 매크로블록이 볼 문맥
    after: Surroundings,
    /// 제곱 오차 + λ · 비트
    cost: f32,
}

impl Attempt {
    fn new() -> Attempt {
        Attempt { coded: Coded::default(), pixels: std::array::from_fn(|_| vec![0; AREA]), after: Surroundings::default(), cost: f32::MAX }
    }

    fn clear(&mut self) {
        self.coded.leaves.clear();
        self.coded.planes.iter_mut().for_each(PlaneLevels::clear);
        self.coded.fresh = 0;
    }
}

/// 정해 둔 것을 문법에 차례로 내준다.
struct Written<'a> {
    /// 아직 싣지 않은 매크로블록들
    blocks: std::slice::Iter<'a, Record>,
    leaves: &'a [Leaf],
    planes: [&'a PlaneLevels; 3],
    /// 평면마다 다음 변환 블록과 다음 수준값
    next: [(usize, usize); 3],
    levels: WrittenLevels<'a>,
}

impl<'a> Written<'a> {
    fn new(blocks: &'a [Record], planes: [&'a PlaneLevels; 3]) -> Written<'a> {
        Written { blocks: blocks.iter(), leaves: &[], planes, next: [(0, 0); 3], levels: WrittenLevels(&[]) }
    }
}

impl<'a> BlockContent for Written<'a> {
    type Levels = WrittenLevels<'a>;
    fn begin_block(&mut self, _: usize, _: usize) {
        if let Some(Record { coded, .. }) = self.blocks.next() {
            (self.leaves, self.planes, self.next) = (&coded.leaves, coded.planes.each_ref(), [(0, 0); 3]);
        }
    }
    #[inline(always)]
    fn upcoming(&self) -> Leaf {
        self.leaves[0]
    }
    #[inline(always)]
    fn begin_intra(&mut self, _: &Leaf, _: u8, _: [bool; 2]) {}
    #[inline(always)]
    fn begin_leaf(&mut self, _: &Leaf) -> Result<(), Corrupt> {
        self.leaves = &self.leaves[1..];
        Ok(())
    }
    #[inline(always)]
    fn next_is_filled(&mut self, plane: usize) -> bool {
        let (from, (block, level)) = (self.planes[plane], &mut self.next[plane]);
        let count = from.counts[*block] as usize;
        *block += 1;
        if count > 0 {
            self.levels = WrittenLevels(&from.levels[*level..*level + count]);
            *level += count;
        }
        count > 0
    }
    #[inline(always)]
    fn levels(&mut self, _: usize, _: usize) -> &mut WrittenLevels<'a> {
        &mut self.levels
    }
    #[inline(always)]
    fn finish_block(&mut self, _: usize, _: usize, _: usize, _: usize) {}
}

/// 끝난 매크로블록: 싣는 것과, 이웃 매크로블록이 보는 것. 복원 화소는 그림에 바로 적는다.
struct Record {
    coded: Coded,
    /// 오른쪽 변과 아래 변의 문맥
    right: Edge,
    bottom: Edge,
    /// 복원의 맨 아랫줄
    last_row: [[i16; BLOCK]; 3],
}

impl Record {
    /// 이 층이 그리지 않는 매크로블록.
    fn left_out(around: &mut Surroundings) -> Record {
        around.leave_out(0, 0, BLOCK);
        Record { coded: Coded::default(), right: around.left, bottom: around.above, last_row: [[0; BLOCK]; 3] }
    }
}

/// 매크로블록(번호 · 장 안의 칸들)을 `비트로 친 비용` 에 그릴 값이 있는가. 아니면 다른 층이 그린다.
type KeepBlock<'a> = &'a (dyn Fn(usize, u8, f64) -> bool + Sync);

/// 매크로블록 바로 위 한 줄과 바로 왼쪽 한 줄의 복원.
struct Outer {
    above: [[i16; BLOCK]; 3],
    left: [[i16; BLOCK]; 3],
}

/// 한 매크로블록의 조각들(많아야 열여섯).
#[derive(Clone, Copy)]
struct Pieces {
    count: usize,
    leaves: [Leaf; 16],
}

impl Pieces {
    /// 이 층이 그리는 칸들을 `number` 번으로 자른 것. 일부만 그리는 매크로블록은 통째로 하나일 수 없다(빈 것).
    fn cut(cells: u8, number: usize) -> Pieces {
        let mut pieces = Pieces { count: 0, leaves: [Leaf::at(0, 0, BLOCK_LOG2); 16] };
        if number > 0 || cells == ALL_CELLS {
            let size = BLOCK >> number;
            for k in 0..1 << (2 * number) {
                let (x, y) = (k % (1 << number) * size, (k >> number) * size);
                if is_drawn(cells, x, y) {
                    pieces.leaves[pieces.count] = Leaf::at(x, y, BLOCK_LOG2 - number);
                    pieces.count += 1;
                }
            }
        }
        pieces
    }
    fn all(&self) -> &[Leaf] {
        &self.leaves[..self.count]
    }
    /// 매크로블록의 값(모든 조각에 같다)을 고친다.
    fn with(mut self, change: impl Fn(&mut Leaf)) -> Pieces {
        self.leaves[..self.count].iter_mut().for_each(change);
        self
    }
}

/// 어림으로 잰 매크로블록 방식 하나.
#[derive(Clone, Copy)]
struct Plan {
    estimate: f32,
    pieces: Pieces,
}

/// 벡터 후보 하나와 그 어긋남: 매크로블록 전체, 네 등분, 열여섯 등분의 차례.
struct Candidate {
    motion: Motion,
    /// 이 후보를 쓸 수 있는 16×16 칸들. 칸에서 찾은 벡터는 그 칸과, 그 칸을 담은 매크로블록 전체만 쓴다
    cells: u8,
    sums: [u32; 21],
}

/// 다듬으며 잰 벡터 하나: 잰 정사각형 안 8×8 마다의 아다마르 차 합(줄 차례).
struct Measured {
    motion: Motion,
    /// 다듬기를 시작한 후보를 쓸 수 있는 칸들(`Candidate::cells`) — 다른 칸의 조각은 이 벡터를 보지 않는다
    cells: u8,
    sums: [u32; 16],
}

/// 벡터 하나의 어림 비트.
#[inline(always)]
fn vector_bits(motion: Motion, from: [i16; 2]) -> f32 {
    rough_bits(motion.vector, from) + motion.reference as f32
}

/// 벡터를 한 번 다듬는다: 가로 줄 · 세로 줄에서 `offsets`(1/4 화소)의 자리를 모두 재고, 나은 가로와 나은 세로를 합친 자리 하나를 더 잰다
/// (Lee 외 2000 의 다섯 자리). 반화소에서 하나를 고른 다음 그 둘레의 1/4 을 보는 두 단계로 나누지 않는다.
#[inline(always)]
fn refine_along_axes(start: (f32, [i16; 2]), offsets: &[i16], mut measure: impl FnMut([i16; 2]) -> f32) -> (f32, [i16; 2]) {
    let mut best = start;
    let mut consider = |dx: i16, dy: i16| {
        let vector = [start.1[0] + dx, start.1[1] + dy];
        let cost = measure(vector);
        if cost < best.0 {
            best = (cost, vector);
        }
        cost
    };
    let mut nearest = [(f32::MAX, 0); 2];
    for &offset in offsets {
        for (axis, nearest) in nearest.iter_mut().enumerate() {
            let cost = if axis == 0 { consider(offset, 0) } else { consider(0, offset) };
            if cost < nearest.0 {
                *nearest = (cost, offset);
            }
        }
    }
    consider(nearest[0].1, nearest[1].1);
    best
}

/// 조각의 어긋남이 `Candidate::sums` 의 어디에 있나.
fn sum_of(leaf: &Leaf) -> usize {
    let number = leaf.number();
    [0, 1, 5][number] + ((leaf.y as usize >> leaf.size_log2) << number) + (leaf.x as usize >> leaf.size_log2)
}

/// 쓰기 전에 늘 채우는 버퍼들(매번 0 으로 만들지 않는다).
struct Buffers {
    /// 8비트 어림 예측
    bytes: [[u8; AREA]; 3],
    prediction: [i16; AREA],
    residual: [i16; AREA],
    /// 변환 크기 둘(지금 재는 것 · 지금까지 가장 나은 것)의 되돌린 잔차. 변환 블록 차례로 이어 붙인다
    restored: [[i16; AREA]; 2],
    levels: [PlaneLevels; 2],
}

/// 스레드 하나의 작업 공간.
struct Scratch {
    model: LargeBlockModel,
    best: Attempt,
    attempt: Attempt,
    block: ReadBlock,
    plans: Vec<Plan>,
    candidates: Vec<Candidate>,
    /// 다듬으며 잰 것: 매크로블록 전체, 16×16 칸마다
    measured: [Vec<Measured>; 5],
    buffers: Box<Buffers>,
}

impl Scratch {
    fn new(model: &LargeBlockModel, quantizer: Quantizer) -> Scratch {
        let buffers = Buffers { bytes: [[0; AREA]; 3], prediction: [0; AREA], residual: [0; AREA], restored: [[0; AREA]; 2], levels: Default::default() };
        Scratch { model: model.clone(), best: Attempt::new(), attempt: Attempt::new(), block: ReadBlock::new(quantizer), plans: Vec::new(), candidates: Vec::new(), measured: Default::default(), buffers: Box::new(buffers) }
    }
}

/// 매크로블록 하나의 자리와 이웃.
struct Place<'a> {
    x: usize,
    y: usize,
    cells: u8,
    /// `cells` 가운데 장 안에 있는 칸들 — 어긋남은 여기서만 센다
    seen: u8,
    around: &'a Surroundings,
    outer: &'a Outer,
    may_skip: bool,
}

/// 장 하나의 결정에 쓰는 것.
struct Frame<'a> {
    width: usize,
    height: usize,
    source: &'a Picture,
    luma: &'a SourceLuma,
    references: Vec<&'a Picture>,
    search: &'a [SearchPlanes],
    /// 참조마다의 거친 벡터
    fields: &'a [CoarseField],
    quantizers: [Quantizer; 2],
    /// 1비트의 값: 제곱 오차(×4 화소)로, 절대값 합(8비트)으로
    lambda: f32,
    price: f32,
    /// 색의 제곱 오차(전 해상도) 하나의 값
    chroma_weight: f32,
}

/// ±1 하나의 점수를 앞에 이어진 0 의 수로만 정한다. 점수의 합이 문턱보다 작은 블록은 통째로 비운다(JVT-O079, 2005 의 생각 — 점수는 우리 것이다).
fn isolated_score(zeros: usize) -> u32 {
    match zeros {
        0..=1 => 5,
        2..=3 => 4,
        4..=7 => 3,
        8..=15 => 2,
        _ => 1,
    }
}

/// 보이지 않는 칸의 8×8 어긋남을 지운다(`sums` 는 32×32 의 줄 차례).
#[inline(always)]
fn drop_unseen(sums: &mut [u32; 16], seen: u8) {
    if seen != ALL_CELLS {
        sums.iter_mut().enumerate().filter(|(k, _)| seen >> (k / 8 * 2 + k % 4 / 2) & 1 == 0).for_each(|(_, sum)| *sum = 0);
    }
}

impl Place<'_> {
    /// 조각이 든 칸이 보이면 모두, 아니면 없음. 통째로 하나면 보이는 칸들.
    fn seen_in(&self, leaf: &Leaf) -> u8 {
        match leaf.number() {
            0 => self.seen,
            _ if self.seen >> (leaf.y as usize / CELL * 2 + leaf.x as usize / CELL) & 1 == 1 => ALL_CELLS,
            _ => 0,
        }
    }
}

impl Frame<'_> {
    /// 장 밖의 화소는 버려질 것이다: 그 잔차를 0 으로 두고 남은 제곱 합을 돌려준다. 물체 가장자리에 걸친 매크로블록의 움직임 잔차를
    /// 0 으로 채우는 것(MPEG-4 Visual, 1999)과 같다.
    fn clear_outside(&self, x: usize, y: usize, size: usize, residual: &mut [i16]) -> u32 {
        let (right, bottom) = (self.width.saturating_sub(x).min(size), self.height.saturating_sub(y).min(size));
        let mut energy = 0;
        for (row, line) in residual.chunks_exact_mut(size).take(size).enumerate() {
            let (inside, outside) = line.split_at_mut(if row < bottom { right } else { 0 });
            outside.fill(0);
            energy += inside.iter().map(|&v| (v as i32 * v as i32) as u32).sum::<u32>();
        }
        energy
    }

    /// 이 층이 그리는 칸들의 제곱 오차.
    fn error(&self, place: &Place, plane: usize, pixels: &[i16]) -> f32 {
        let source = &self.source.planes[plane][self.source.at(place.x, place.y)..];
        if place.seen == ALL_CELLS {
            return squared_error(source, self.source.stride, pixels, BLOCK, BLOCK, BLOCK) as f32;
        }
        let one = |k: usize| {
            let (x, y) = (k % 2 * CELL, k / 2 * CELL);
            squared_error(&source[y * self.source.stride + x..], self.source.stride, &pixels[y * BLOCK + x..], BLOCK, CELL, CELL) as f32
        };
        (0..4).filter(|k| place.seen >> k & 1 == 1).map(one).sum()
    }

    /// 변환 블록 하나를 양자화해 적는다. 비지 않았으면 되돌린 잔차를 `restored` 에 남긴다.
    #[inline(always)]
    fn transform(&self, residual: &[i16], stride: usize, size_log2: usize, magnitude_bits: u32, plane: usize, intra: bool, block: &mut ReadBlock, to: &mut PlaneLevels, restored: &mut [i16]) -> bool {
        let ReadBlock { forward, by_rank, .. } = block;
        forward_transform(residual, stride, size_log2, magnitude_bits, forward);
        let quantizer = &self.quantizers[(plane > 0) as usize];
        let mut filled = [0u64; 16];
        let count = quantize(forward, 1 << size_log2, quantizer, quantizer.rounding[intra as usize], rank_table(size_log2), by_rank, &mut filled);
        let first = to.levels.len();
        if count > 0 {
            for (word, &bits) in filled[..(1usize << (2 * size_log2)).div_ceil(64)].iter().enumerate() {
                let mut bits = bits;
                while bits != 0 {
                    let rank = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    to.levels.push((rank as u16, by_rank[rank].clamp(-16383, 16383)));
                }
            }
            let (mut score, mut from) = (0, 0);
            for &(rank, level) in &to.levels[first..] {
                score += if level.abs() > 1 { 100 } else { isolated_score(rank as usize - from) };
                from = rank as usize + 1;
            }
            if score < ISOLATED_SCORE_LEAST {
                to.levels.truncate(first);
            }
        }
        let count = to.levels.len() - first;
        to.counts.push(count as u16);
        if count == 0 {
            return false;
        }
        block.begin(size_log2, *quantizer);
        for &(rank, level) in &to.levels[first..] {
            block.store(rank as usize, level as i32);
        }
        block.residual(restored);
        true
    }

    // ------------------------------------------------------------ 어림

    /// 매크로블록의 어긋남을 전체 · 네 등분 · 열여섯 등분의 합으로. 그리지 않는 칸과 장 밖의 칸은 0 이다.
    fn distances(&self, place: &Place, prediction: &[u8], stride: usize) -> [u32; 21] {
        let mut eighths = [0; 16];
        block_distances(self.luma.from(place.x, place.y), self.luma.stride, prediction, stride, &mut eighths);
        let mut out = [0; 21];
        for (k, sum) in eighths.into_iter().enumerate() {
            let cell = k / 8 * 2 + k % 4 / 2;
            if place.seen >> cell & 1 == 1 {
                out[0] += sum;
                out[1 + cell] += sum;
                out[5 + k] = sum;
            }
        }
        out
    }

    /// 매크로블록의 8×8 아다마르 차 합. 그리지 않는 칸과 장 밖의 칸은 빼고 센다.
    fn hadamard(&self, place: &Place, prediction: &[u8; AREA]) -> f32 {
        let mut eighths = [0; 16];
        square_hadamards(self.luma.from(place.x, place.y), self.luma.stride, prediction, BLOCK, BLOCK, &mut eighths);
        eighths.into_iter().enumerate().filter(|(k, _)| place.seen >> (k / 8 * 2 + k % 4 / 2) & 1 == 1).map(|(_, sum)| sum).sum::<u32>() as f32
    }

    /// 참조마다의 벡터 후보와 그 어긋남.
    fn gather_candidates(&self, place: &Place, candidates: &mut Vec<Candidate>, probe: &mut [u8; AREA]) {
        candidates.clear();
        let (cx, cy) = (place.x / CELL, place.y / CELL);
        for (reference, field) in self.fields.iter().enumerate() {
            let mut consider = |vector: [i16; 2], cells: u8| {
                if vector_in_range(self.width, self.height, place.x, place.y, BLOCK, vector) {
                    let (at, stride) = self.search[reference].block(place.x, place.y, vector, BLOCK, probe, BLOCK);
                    candidates.push(Candidate { motion: Motion { vector, reference: reference as u8 }, cells, sums: self.distances(place, at, stride) });
                }
            };
            let regions = field.regions_at(place.x, place.y);
            if reference > 0 {
                // 먼 참조는 32×32 마다 벡터 하나다
                [Some(regions[0]), field.cell(cx, cy)].into_iter().flatten().for_each(|vector| consider(vector, ALL_CELLS));
                continue;
            }
            [[0; 2], regions[0], regions[1]].into_iter().for_each(|vector| consider(vector, ALL_CELLS));
            for k in (0..4).filter(|k| place.seen >> k & 1 == 1) {
                field.cell(cx + k % 2, cy + k / 2).into_iter().for_each(|vector| consider(vector, 1 << k));
            }
        }
    }

    /// `size` 정사각형(매크로블록이나 16×16 칸)에서 참조마다 가장 나은 후보를 골라 앞의 `finalists` 개를 1/4 화소까지 다듬는다. 잰 것은 모두 `measured` 에 남는다 —
    /// 그 안의 더 작은 조각들도 이 값으로 고른다. `seen` = 어긋남을 셀 칸들(16×16 칸이면 모두 아니면 없음).
    #[allow(clippy::too_many_arguments)]
    fn refine_square(&self, x: usize, y: usize, size: usize, cells: u8, seen: u8, at: usize, from: [i16; 2], finalists: usize, candidates: &[Candidate], measured: &mut Vec<Measured>, probe: &mut [u8; AREA]) {
        measured.clear();
        let mut nearest = [(f32::MAX, Motion::default(), ALL_CELLS); REFERENCES_MAX];
        for candidate in candidates.iter().filter(|candidate| candidate.cells & cells != 0) {
            let motion = candidate.motion;
            let cost = candidate.sums[at] as f32 + self.price * vector_bits(motion, from);
            let slot = &mut nearest[motion.reference as usize];
            if cost < slot.0 {
                *slot = (cost, motion, candidate.cells);
            }
        }
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
        let source = self.luma.from(x, y);
        for (_, start, cells) in &nearest[..self.references.len().min(finalists)] {
            let mut measure = |vector: [i16; 2]| -> f32 {
                let motion = Motion { vector, ..*start };
                let (at, stride) = self.search[start.reference as usize].block(x, y, vector, size, probe, BLOCK);
                let mut sums = [0; 16];
                square_hadamards(source, self.luma.stride, at, stride, size, &mut sums);
                drop_unseen(&mut sums, seen);
                measured.push(Measured { motion, cells: *cells, sums });
                sums.iter().sum::<u32>() as f32 + self.price * vector_bits(motion, from)
            };
            let first = (measure(start.vector), start.vector);
            refine_along_axes(first, &[-1, 1, -2, 2], |vector| if vector_in_range(self.width, self.height, x, y, size, vector) { measure(vector) } else { f32::MAX });
        }
    }

    /// 화면간 조각 하나의 벡터: 매크로블록 · 제 칸에서 잰 것 가운데 가장 나은 것과 그 어림값, 그리고 다른 참조에서 가장 나은 것.
    fn pick_motion(&self, leaf: &Leaf, from: [i16; 2], whole: &[Measured], own: &[Measured]) -> (f32, [Motion; 2]) {
        let mut nearest = [(f32::MAX, Motion::default()); REFERENCES_MAX];
        let mut consider = |sum: u32, motion: Motion| {
            let slot = &mut nearest[motion.reference as usize];
            // 비트를 더하기 전에 이미 진 것은 비트를 세지 않는다
            if (sum as f32) < slot.0 {
                let cost = sum as f32 + self.price * vector_bits(motion, from);
                if cost < slot.0 {
                    *slot = (cost, motion);
                }
            }
        };
        let (bx, by) = (leaf.x as usize / 8, leaf.y as usize / 8);
        let whole = whole.iter().filter(|m| leaf.number() == 0 || m.cells >> (by / 2 * 2 + bx / 2) & 1 == 1);
        match leaf.number() {
            0 => whole.for_each(|m| consider(m.sums.iter().sum(), m.motion)),
            1 => {
                let at = by * 4 + bx;
                whole.for_each(|m| consider(m.sums[at] + m.sums[at + 1] + m.sums[at + 4] + m.sums[at + 5], m.motion));
                own.iter().for_each(|m| consider(m.sums[..4].iter().sum(), m.motion));
            }
            _ => {
                whole.for_each(|m| consider(m.sums[by * 4 + bx], m.motion));
                own.iter().for_each(|m| consider(m.sums[by % 2 * 2 + bx % 2], m.motion));
            }
        }
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
        (nearest[0].0, [nearest[0].1, if nearest[1].0 < f32::MAX { nearest[1].1 } else { nearest[0].1 }])
    }

    /// 두 예측의 평균: 첫 벡터를 두고 둘째를 평균의 어긋남으로 고르고 다듬는다. 둘째의 비트까지 넣은 어림값을 돌려준다.
    fn refine_second(&self, place: &Place, leaf: &mut Leaf, from: [i16; 2], candidates: &[Candidate], [kept, mean, probe]: [&mut [u8; AREA]; 3]) -> f32 {
        let (x, y, size, at) = (place.x + leaf.x as usize, place.y + leaf.y as usize, leaf.size(), sum_of(leaf));
        let cells = if leaf.number() == 0 { ALL_CELLS } else { 1 << (leaf.y as usize / CELL * 2 + leaf.x as usize / CELL) };
        let (source, fixed, seen) = (self.luma.from(x, y), leaf.motions[0], place.seen_in(leaf));
        self.search[fixed.reference as usize].copy_block(x, y, fixed.vector, size, kept, BLOCK);
        let mut measure = |motion: Motion| -> f32 {
            if !vector_in_range(self.width, self.height, x, y, size, motion.vector) {
                return f32::MAX;
            }
            let (at, stride) = self.search[motion.reference as usize].block(x, y, motion.vector, size, probe, BLOCK);
            mean_of_two(kept, BLOCK, at, stride, size, mean, BLOCK);
            let mut sums = [0; 16];
            square_hadamards(source, self.luma.stride, mean, BLOCK, size, &mut sums);
            drop_unseen(&mut sums, seen);
            sums.iter().sum::<u32>() as f32 + self.price * vector_bits(motion, from)
        };
        let mut best = (measure(leaf.motions[1]), leaf.motions[1]);
        for reference in 0..self.references.len().min(SECOND_REFERENCES) as u8 {
            // 첫째와 같은 참조도 본다
            let near = candidates.iter().filter(|c| c.motion.reference == reference && c.cells & cells != 0 && c.motion != fixed).min_by_key(|c| c.sums[at]);
            if let Some(candidate) = near {
                let cost = measure(candidate.motion);
                if cost < best.0 {
                    best = (cost, candidate.motion);
                }
            }
        }
        leaf.motions[1] = best.1;
        best.0
    }

    /// 모든 방식을 어림값과 함께 `plans` 에 싼 차례로 남긴다.
    fn plan(&self, place: &Place, scratch: &mut Scratch) {
        let Scratch { plans, candidates, measured: [whole, own @ ..], buffers, .. } = scratch;
        let [first, second, probe] = &mut buffers.bytes;
        plans.clear();
        let (price, references) = (self.price, self.references.len());
        let cuts: [Pieces; 3] = std::array::from_fn(|number| Pieces::cut(place.cells, number));
        if references > 0 {
            self.gather_candidates(place, candidates, probe);

            for (number, cut) in cuts.iter().enumerate().filter(|(_, cut)| cut.count > 0) {
                let head = price * (1.0 + 2.0 * number as f32);
                let reference_bits = if references > 1 { price } else { 0.0 };
                let (mut one, mut from, mut estimate, mut around) = (*cut, [[0; 2]; 16], head, *place.around);
                whole.truncate(if place.cells == ALL_CELLS { whole.len() } else { 0 });
                for (leaf, from) in one.leaves[..cut.count].iter_mut().zip(&mut from) {
                    *from = around.predicted_vector(leaf, 0);
                    let (x, y, cell) = (place.x + leaf.x as usize, place.y + leaf.y as usize, leaf.y as usize / CELL * 2 + leaf.x as usize / CELL);
                    match number {
                        0 => self.refine_square(x, y, BLOCK, ALL_CELLS, place.seen, 0, *from, REFINED_REFERENCES[0], candidates, whole, probe),
                        1 => self.refine_square(x, y, CELL, 1 << cell, place.seen_in(leaf), 1 + cell, *from, REFINED_REFERENCES[1], candidates, &mut own[cell], probe),
                        _ => {}
                    }
                    let (cost, motions) = self.pick_motion(leaf, *from, whole, &own[cell]);
                    leaf.motions = motions;
                    estimate += cost + reference_bits;
                    around.suppose(leaf, motions[0].vector);
                }

                plans.push(Plan { estimate, pieces: one.with(|leaf| leaf.motions[1] = Motion::default()) });
                // 두 예측은 통째로 그리는 조각 하나에서만, 밝기 보상은 가장 크게 자른 것(통째로 그리면 하나, 일부만 그리면 넷)에서만 잰다
                if references > 1 && number == 0 {
                    let (mut two, mut estimate) = (one, head + price);
                    for (leaf, from) in two.leaves[..cut.count].iter_mut().zip(&from) {
                        leaf.predictions = 2;
                        let first_bits = price * vector_bits(leaf.motions[0], *from);
                        estimate += self.refine_second(place, leaf, *from, candidates, [first, second, probe]) + first_bits + 2.0 * reference_bits;
                    }
                    plans.push(Plan { estimate, pieces: two });
                }

                if number == usize::from(place.cells != ALL_CELLS) {
                    // 화면이 통째로 어두워지거나 밝아지는 장에서는 벡터 탐색이 엉뚱한 자리를 고른다 — 제자리로도 맞춰 본다
                    for pieces in [one, one.with(|leaf| leaf.motions[0] = Motion::default())] {
                        let mut bits = 9.0;
                        for (leaf, from) in pieces.all().iter().zip(&from) {
                            let (x, y, motion) = (leaf.x as usize, leaf.y as usize, leaf.motions[0]);
                            self.search[motion.reference as usize].copy_block(place.x + x, place.y + y, motion.vector, leaf.size(), &mut first[y * BLOCK + x..], BLOCK);
                            bits += vector_bits(motion, *from);
                        }
                        if let Some(weight) = self.fit_weight(place, first) {
                            scale_bytes(first, 64 + weight.scale as i16, weight.add as i16 * 64 + 32, second);
                            let estimate = self.hadamard(place, second) + head + price * bits + reference_bits * cut.count as f32;
                            plans.push(Plan { estimate, pieces: pieces.with(|leaf| (leaf.weight, leaf.motions[1]) = (Some(weight), Motion::default())) });
                        }
                    }
                }

            }
        }
        // 이웃 화소는 원본으로 친다
        let (source, stride) = (&self.luma.bytes, self.luma.stride);
        let mut best = (f32::MAX, 0u8);
        for direction in 0..4 {
            rough_intra(direction, source, (place.y + MARGIN) * stride + place.x + MARGIN, stride, self.neighbours_drawn(place), probe);
            let cost = self.hadamard(place, probe);
            if cost < best.0 {
                best = (cost, direction);
            }
        }
        // 앞 장이 있으면 화면내 조각 열여섯은 재지 않는다
        for (number, cut) in cuts.iter().enumerate().filter(|&(number, cut)| cut.count > 0 && (references == 0 || number < 2)) {
            let estimate = best.0 + price * (if references == 0 { 3.0 } else { 7.0 } + 2.0 * number as f32);
            plans.push(Plan { estimate, pieces: cut.with(|leaf| (leaf.intra, leaf.direction) = (true, best.1)) });
        }
        plans.sort_by(|a, b| a.estimate.total_cmp(&b.estimate));
    }

    /// 예측을 원본에 맞추는 밝기 배율 · 더하기(최소제곱). 하나도 안 바뀌면 `None`.
    fn fit_weight(&self, place: &Place, prediction: &[u8; AREA]) -> Option<Weight> {
        let source = self.luma.from(place.x, place.y);
        let (mut n, mut p, mut s, mut pp, mut ps) = (0i64, 0i64, 0i64, 0i64, 0i64);
        for k in (0..4).filter(|k| place.seen >> k & 1 == 1) {
            let (x, y) = (k % 2 * CELL, k / 2 * CELL);
            let sums = brightness_sums(&prediction[y * BLOCK + x..], BLOCK, &source[y * self.luma.stride + x..], self.luma.stride);
            (n, p, s, pp, ps) = (n + (CELL * CELL) as i64, p + sums[0] as i64, s + sums[1] as i64, pp + sums[2] as i64, ps + sums[3] as i64);
        }
        let (variance, covariance) = (n * pp - p * p, n * ps - p * s);
        let scale = if variance > n * n { ((64 * covariance + variance / 2).div_euclid(variance)).clamp(64 - WEIGHT_SCALE_REACH as i64, 64 + WEIGHT_SCALE_REACH as i64) } else { 64 };
        let add = ((64 * s - scale * p + 32 * n).div_euclid(64 * n)).clamp(-WEIGHT_ADD_REACH as i64, WEIGHT_ADD_REACH as i64);
        (scale != 64 || add != 0).then_some(Weight { scale: (scale - 64) as i8, add: add as i8 })
    }

    // ------------------------------------------------------------ 정확한 셈

    /// 매크로블록의 바로 위 · 왼쪽 한 줄이 이 층이 이번 장에 그린 화소인가.
    fn neighbours_drawn(&self, place: &Place) -> [bool; 2] {
        place.around.are_drawn(&Leaf::at(0, 0, BLOCK_LOG2))
    }

    /// 화면내 매크로블록의 예측을 복원 화소 위에 바로 그린다.
    fn draw_intra(&self, place: &Place, direction: u8, plane: usize, pixels: &mut [i16]) {
        let [has_above, has_left] = self.neighbours_drawn(place);
        predict_intra(direction, has_above.then_some(&place.outer.above[plane][..]), has_left.then_some(&place.outer.left[plane][..]), BLOCK_LOG2, pixels, BLOCK);
    }

    fn draw_inter(&self, place: &Place, leaf: &Leaf, plane: usize, block: &mut [i16; AREA], pixels: &mut [i16]) {
        let (x, y, size) = (leaf.x as usize, leaf.y as usize, leaf.size());
        if leaf.predictions == 1 && leaf.weight.is_none() {
            let motion = leaf.motions[0];
            predict_motion(self.references[motion.reference as usize], plane, place.x + x, place.y + y, size, motion.vector, &mut pixels[y * BLOCK + x..], BLOCK);
            return;
        }
        predict_inter(&self.references, leaf, place.x + x, place.y + y, plane, block);
        block.chunks_exact(size).take(size).enumerate().for_each(|(row, line)| pixels[(y + row) * BLOCK + x..][..size].copy_from_slice(line));
    }

    /// 방식 하나를 밝기로 정확히 셈해 `best` 와 견준다. 조각마다 차례로 변환 크기(화면간은 잔차 없음도)를 화소의 제곱 오차 + λ · 비트로 고른다.
    fn try_plan(&self, place: &Place, pieces: &Pieces, scratch: &mut Scratch) {
        let intra = pieces.leaves[0].intra;
        let references = self.references.len() as u8;
        let source = &self.source.planes[0][self.source.at(place.x, place.y)..];
        let Scratch { model, attempt, best, block, buffers, .. } = &mut *scratch;
        let Buffers { prediction, residual, restored, levels, .. } = &mut **buffers;
        attempt.clear();
        let mut around = *place.around;
        let mut head = CostCounter::default();
        let done = model.leaf.code_block(&mut head, references, &mut around, place.cells, &mut pieces.leaves[0].clone());
        debug_assert!(done.is_ok());
        // 뒤에 오는 조각들의 기준값을 어지럽히는 몫을 비트로 친다
        let burden = match &pieces.leaves[0] {
            leaf if leaf.intra => if place.around.predicted_vector(&Leaf::SKIPPED, 0) == [0; 2] { 0.0 } else { INTRA_BURDEN },
            leaf => if leaf.predictions == 2 { PAIR_BURDEN } else { 0.0 },
        };
        attempt.cost = self.lambda * (head.0 as f32 / 256.0 + burden);
        let (size, size_log2) = (pieces.leaves[0].size(), pieces.leaves[0].size_log2 as usize);
        // 재 보는 변환 크기: 조각만 한 것부터 아래로 정해진 수만큼
        let smallest = 2.max((size_log2 + 1).saturating_sub(TRANSFORM_SIZES));
        let nothing = PlaneLevels::default();
        if intra {
            self.draw_intra(place, pieces.leaves[0].direction, 0, &mut attempt.pixels[0]);
        }
        let mut next = pieces.all().iter();
        for k in 0..1 << (2 * (BLOCK_LOG2 - size_log2)) {
            let (x, y) = (k * size % BLOCK, k * size / BLOCK * size);
            if !is_drawn(place.cells, x, y) {
                around.leave_out(x, y, size);
                continue;
            }
            let Some(leaf) = next.next() else { return };
            let at = y * BLOCK + x;
            if !intra {
                self.draw_inter(place, leaf, 0, prediction, &mut attempt.pixels[0]);
            }
            let (mut energy, bits) = subtract(&source[y * self.source.stride + x..], self.source.stride, &attempt.pixels[0][at..], BLOCK, size, residual, size);
            if place.seen != place.cells {
                energy = self.clear_outside(place.x + x, place.y + y, size, residual);
            }
            // (값, 조각, 이웃이 볼 문맥, 새로 부호화한 8×8). 되돌린 잔차와 수준값은 `restored[kept]` · `levels[kept]`
            let mut picked = (f32::MAX, *leaf, around, 0u16);
            let mut kept = 0;
            // 화면간은 잔차 없음부터 재고, 그다음에 변환 크기를 큰 것부터 잰다
            for transform_log2 in (!intra).then_some(None).into_iter().chain((smallest..=size_log2).rev().map(Some)) {
                let to = 1 - kept;
                let (levels, restored) = (&mut levels[to], &mut restored[to]);
                levels.clear();
                let mut tried = Leaf { transform_log2: transform_log2.unwrap_or(size_log2) as u8, ..*leaf };
                let n = 1usize << tried.transform_log2;
                let (mut error, mut fresh) = (0, 0u16);
                if transform_log2.is_none() {
                    levels.counts.push(0);
                    error = energy;
                } else {
                    for (slot, back) in restored[..size * size].chunks_exact_mut(n * n).enumerate() {
                        let (tx, ty) = (slot * n % size, slot * n / size * n);
                        let from = &residual[ty * size + tx..];
                        if self.transform(from, size, tried.transform_log2 as usize, bits, 0, intra, block, levels, back) {
                            fresh |= touched_blocks(x + tx, y + ty, n);
                        } else {
                            back.fill(0);
                        }
                        error += if n == 4 { small_error(from, size, back) } else { squared_error(from, size, back, n, n, n) };
                    }
                }
                let mut counter = CostCounter::default();
                let mut after = around;
                let mut content = Written::new(&[], [levels, &nothing, &nothing]);
                let done = model.leaf.code_leaf(&mut counter, references, &mut after, &mut tried).and_then(|_| code_plane(&mut counter, &mut model.coefficients, &mut after, &tried, 0, &mut content));
                debug_assert!(done.is_ok());
                let cost = error as f32 + self.lambda * counter.0 as f32 / 256.0;
                let empty = transform_log2.is_some() && levels.levels.is_empty();
                if cost < picked.0 {
                    picked = (cost, tried, after, fresh);
                    kept = to;
                }
                // 큰 변환의 계수가 모두 0 이면 더 작은 변환은 재지 않는다
                if empty && !intra {
                    break;
                }
            }
            let (cost, leaf, after, fresh) = picked;
            attempt.cost += cost;
            if attempt.cost >= best.cost {
                return;
            }
            around = after;
            attempt.coded.fresh |= fresh | if intra { touched_blocks(x, y, size) } else { 0 };
            attempt.coded.leaves.push(leaf);
            let (levels, n) = (&levels[kept], 1usize << leaf.transform_log2);
            attempt.coded.planes[0].counts.extend(&levels.counts);
            attempt.coded.planes[0].levels.extend(&levels.levels);
            for (slot, _) in levels.counts.iter().enumerate().filter(|(_, &count)| count > 0) {
                let (tx, ty) = (slot * n % size, slot * n / size * n);
                add_residual(&restored[kept][slot * n * n..], n, &mut attempt.pixels[0][at + ty * BLOCK + tx..], BLOCK);
            }
        }
        attempt.after = around;
        std::mem::swap(attempt, best);
    }

    /// 고른 방식에 색을 채우고 색의 값을 더한다.
    fn add_chroma(&self, place: &Place, scratch: &mut Scratch) {
        let Scratch { model, best: Attempt { coded: Coded { leaves, planes, fresh }, pixels, after, cost }, block, buffers, .. } = &mut *scratch;
        let Buffers { prediction, residual, restored: [halved, restored], .. } = &mut **buffers;
        let (intra, size, size_log2) = (leaves[0].intra, leaves[0].size(), leaves[0].size_log2 as usize);
        let mut counter = CostCounter::default();
        let mut around = *place.around;
        for plane in 1..3 {
            planes[plane].clear();
            if intra {
                self.draw_intra(place, leaves[0].direction, plane, &mut pixels[plane]);
            }
        }
        let mut next = leaves.iter();
        for k in 0..1 << (2 * (BLOCK_LOG2 - size_log2)) {
            let (x, y) = (k * size % BLOCK, k * size / BLOCK * size);
            if !is_drawn(place.cells, x, y) {
                around.leave_out(x, y, size);
                continue;
            }
            let Some(leaf) = next.next() else { return };
            for plane in 1..3 {
                let source = &self.source.planes[plane][self.source.at(place.x + x, place.y + y)..];
                if !intra {
                    self.draw_inter(place, leaf, plane, prediction, &mut pixels[plane]);
                }
                let pixels = &mut pixels[plane][y * BLOCK + x..];
                subtract(source, self.source.stride, pixels, BLOCK, size, residual, size);
                if place.seen != place.cells {
                    self.clear_outside(place.x + x, place.y + y, size, residual);
                }
                let (_, bits) = halve_residual(residual, size, size, halved);
                if self.transform(halved, size / 2, leaf.chroma_log2 as usize, bits, plane, intra, block, &mut planes[plane], restored) {
                    add_doubled_residual(restored, size / 2, pixels, BLOCK);
                    *fresh |= touched_blocks(x, y, size);
                }
            }
        }
        // 비트는 두 평면을 조각마다 번갈아 싣는 차례로 센다
        let mut around = *place.around;
        let mut content = Written::new(&[], planes.each_ref());
        let mut next = leaves.iter();
        for k in 0..1 << (2 * (BLOCK_LOG2 - size_log2)) {
            let (x, y) = (k * size % BLOCK, k * size / BLOCK * size);
            if !is_drawn(place.cells, x, y) {
                around.leave_out(x, y, size);
                continue;
            }
            let Some(leaf) = next.next() else { return };
            for plane in 1..3 {
                let done = code_plane(&mut counter, &mut model.coefficients, &mut around, leaf, plane, &mut content);
                debug_assert!(done.is_ok());
            }
        }
        *cost += self.lambda * counter.0 as f32 / 256.0 + self.chroma_weight * (1..3).map(|plane| self.error(place, plane, &pixels[plane])).sum::<f32>();
        after.take_chroma(&around);
    }

    /// [건너뜀]을 제 값(화소의 제곱 오차 + λ · 표시 비트)으로 셈해 `best` 와 견준다.
    fn try_skip(&self, place: &Place, scratch: &mut Scratch) {
        let Scratch { model, attempt, best, buffers, .. } = &mut *scratch;
        attempt.clear();
        let mut counter = CostCounter::default();
        let mut leaf = Leaf::SKIPPED;
        attempt.after = *place.around;
        let done = model.leaf.code_block(&mut counter, self.references.len() as u8, &mut attempt.after, place.cells, &mut leaf);
        debug_assert!(done.is_ok());
        if !vector_in_range(self.width, self.height, place.x, place.y, BLOCK, leaf.motions[0].vector) {
            return;
        }
        attempt.after.clear_grades(0, 0, BLOCK);
        attempt.cost = self.lambda * counter.0 as f32 / 256.0;
        for plane in 0..3 {
            self.draw_inter(place, &leaf, plane, &mut buffers.prediction, &mut attempt.pixels[plane]);
            attempt.cost += if plane == 0 { 1.0 } else { self.chroma_weight } * self.error(place, plane, &attempt.pixels[plane]);
        }
        if attempt.cost < best.cost {
            attempt.coded.leaves.push(leaf);
            std::mem::swap(attempt, best);
        }
    }

    /// 매크로블록 하나를 정해 `scratch.best` 에 남긴다.
    fn decide(&self, place: &Place, scratch: &mut Scratch) {
        scratch.best.cost = f32::MAX;
        self.plan(place, scratch);
        let plans = std::mem::take(&mut scratch.plans);
        for plan in plans.iter().take(PLANS_MEASURED) {
            self.try_plan(place, &plan.pieces, scratch);
        }
        scratch.plans = plans;
        self.add_chroma(place, scratch);
        if place.may_skip {
            self.try_skip(place, scratch);
        }
    }

    /// 한 장의 매크로블록을 파면으로 정한다. 복원은 `drawn` 에 남는다. `forced` 번째 매크로블록은 건너뛰지 못한다.
    /// `is_kept` 가 거절한 매크로블록은 처음부터 그리지 않는 것이 되어 `cells` 에서 빠진다.
    fn decide_all(&self, model: &LargeBlockModel, scratch: &Mutex<Vec<Scratch>>, threads: &EncoderThreads, cells: &mut [u8], forced: Option<usize>, is_kept: KeepBlock<'_>, drawn: &mut Picture) -> Vec<Record> {
        let across = self.width.div_ceil(BLOCK);
        let wanted = &*cells;
        lock(scratch).clear();
        let records: Vec<Mutex<Option<Record>>> = wanted.iter().map(|_| Mutex::new(None)).collect();
        // 매크로블록 줄마다 복원 그림의 그 줄들(그림 아래로 모자라는 줄은 여백이 받는다)
        let stride = drawn.stride;
        let mut strips: Vec<Mutex<Vec<&mut [i16]>>> = (0..wanted.len() / across).map(|_| Mutex::new(Vec::new())).collect();
        for plane in &mut drawn.planes {
            plane[MARGIN * stride..].chunks_mut(BLOCK * stride).zip(&mut strips).for_each(|(strip, to)| to.get_mut().unwrap_or_else(|e| e.into_inner()).push(strip));
        }
        let decide_at = |bx: usize, by: usize, worker: &mut Scratch| {
            let k = by * across + bx;
            let (mut left_edge, mut above_edge, mut corner) = (Edge::default(), Edge::default(), None);
            let mut outer = Outer { above: [[0; BLOCK]; 3], left: [[0; BLOCK]; 3] };
            let mut strip = lock(&strips[by]);
            if bx > 0 {
                left_edge = lock(&records[k - 1]).as_ref().map_or(left_edge, |record| record.right);
                for (plane, rows) in strip.iter().enumerate() {
                    (0..BLOCK).for_each(|y| outer.left[plane][y] = rows[y * stride + MARGIN + bx * BLOCK - 1]);
                }
            }
            if by > 0 {
                if let Some(record) = lock(&records[k - across]).as_ref() {
                    (above_edge, outer.above) = (record.bottom, record.last_row);
                }
                if bx + 1 < across {
                    corner = lock(&records[k + 1 - across]).as_ref().map(|record| record.bottom);
                }
            }
            let mut around = Surroundings::new(left_edge, above_edge, corner.as_ref(), by == 0);
            let cells = wanted[k];
            if cells == 0 {
                *lock(&records[k]) = Some(Record::left_out(&mut around));
                return;
            }
            let may_skip = cells == ALL_CELLS && !self.references.is_empty() && forced != Some(k);
            let seen = cells & cells_inside(k, self.width, self.height);
            self.decide(&Place { x: bx * BLOCK, y: by * BLOCK, cells, seen, around: &around, outer: &outer, may_skip }, worker);
            let Attempt { coded, pixels, after, cost } = &worker.best;
            if !is_kept(k, seen, (cost / self.lambda) as f64) {
                *lock(&records[k]) = Some(Record::left_out(&mut around));
                return;
            }
            let mut last_row = [[0; BLOCK]; 3];
            for (plane, rows) in strip.iter_mut().enumerate() {
                for cell in (0..4).filter(|cell| cells >> cell & 1 == 1) {
                    let (x, y) = (cell % 2 * CELL, cell / 2 * CELL);
                    for row in y..y + CELL {
                        rows[row * stride + MARGIN + bx * BLOCK + x..][..CELL].copy_from_slice(&pixels[plane][row * BLOCK + x..][..CELL]);
                    }
                }
                last_row[plane].copy_from_slice(&pixels[plane][(BLOCK - 1) * BLOCK..][..BLOCK]);
            }
            *lock(&records[k]) = Some(Record { coded: coded.clone(), right: after.left, bottom: after.above, last_row });
        };
        // 작업 버퍼 하나를 줄 끝까지 쥔다 — 매크로블록마다 돌려놓으면 버퍼가 코어 사이를 옮겨 다닌다
        let held: Vec<Mutex<Option<Scratch>>> = strips.iter().map(|_| Mutex::new(None)).collect();
        threads.run_wavefront(across, strips.len(), 1, &|bx, by| {
            let mut held = lock(&held[by]);
            decide_at(bx, by, held.get_or_insert_with(|| lock(scratch).pop().unwrap_or_else(|| Scratch::new(model, self.quantizers[0]))));
            if bx + 1 == across {
                lock(scratch).extend(held.take());
            }
        });
        let records: Vec<Record> = records.into_iter().filter_map(|record| record.into_inner().unwrap_or_else(|e| e.into_inner())).collect();
        cells.iter_mut().zip(&records).filter(|(_, record)| record.coded.leaves.is_empty()).for_each(|(cells, _)| *cells = 0);
        records
    }
}

/// 4×4 의 제곱 오차.
fn small_error(a: &[i16], stride: usize, b: &[i16]) -> u32 {
    (0..4).map(|y| (0..4).map(|x| (a[y * stride + x] as i32 - b[4 * y + x] as i32).pow(2) as u32).sum::<u32>()).sum()
}

/// 매크로블록의 화면내 예측을 8비트로 어림한다(이웃은 원본의 화소다). `large_block_predict::predict_intra` 와 같은 네 방식.
fn rough_intra(direction: u8, source: &[u8], at: usize, stride: usize, [has_above, has_left]: [bool; 2], out: &mut [u8; AREA]) {
    const N: i32 = BLOCK as i32;
    let above: &[u8] = if has_above { &source[at - stride..at - stride + BLOCK] } else { &[128; BLOCK] };
    let left: [u8; BLOCK] = std::array::from_fn(|k| if has_left { source[at + k * stride - 1] } else { 128 });
    let rows = out.chunks_exact_mut(BLOCK);
    let sum: i32 = above.iter().chain(&left).map(|&v| v as i32).sum();
    match direction {
        0 => {
            let mean = ((sum + N) >> (BLOCK_LOG2 + 1)) as u8;
            rows.for_each(|row| row.fill(mean));
        }
        1 => rows.zip(left).for_each(|(row, v)| row.fill(v)),
        2 => rows.for_each(|row| row.copy_from_slice(above)),
        _ => {
            // 1/2^8 단위
            let slope = |line: &[u8]| line.iter().enumerate().map(|(i, &v)| (2 * i as i32 + 1 - N) * v as i32).sum::<i32>() * (3 * 512) / (N * (N * N - 1));
            let (across, down) = (slope(above), slope(&left));
            let mean = (sum << 8) >> (BLOCK_LOG2 + 1);
            for (y, row) in rows.enumerate() {
                let first = mean + (down * (2 * y as i32 + 1 - N) - across * (N - 1)) / 2 + 128;
                for (x, v) in row.iter_mut().enumerate() {
                    *v = ((first + across * x as i32) >> 8).clamp(0, 255) as u8;
                }
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 장마다 `sync`(초기화 장은 빼고) → `look` → `search_nearest` → `decide` → `encode` 의 차례로 부른다. 이 층이 쉬는 장에는 `skip_look` 만 부른다.
pub(crate) struct LargeBlockEncoder {
    pub(crate) layer: LargeBlockLayer,
    /// 부호화 목표와 그 8비트 밝기
    pub(crate) source: Picture,
    luma: SourceLuma,
    /// 목표가 바뀌었는데 `source` 에 아직 읽지 않은 칸들
    unread: Vec<bool>,
    /// 앞 장들의 탐색용 사본, 가까운 것부터
    search: Vec<SearchPlanes>,
    /// 이번 장에 찾은 참조마다의 거친 벡터(`search_nearest` 가 첫째를 넣는다)와, 지난 장의 것
    fields: Vec<CoarseField>,
    previous: Vec<CoarseField>,
    scratch: Mutex<Vec<Scratch>>,
    /// `decide` 가 정하고 `encode` 가 싣는 것: 매크로블록마다의 칸들과 기록
    decided: (Vec<u8>, Vec<Record>),
}

#[cfg(test)]
impl LargeBlockEncoder {
    /// 이어 쓰는 상태를 확인한다: 탐색용 사본 · 원본이 새로 만든 것과 같다. `target` = 장이 끝난 뒤의 목표(= 복원 화면).
    pub(crate) fn audit(&self, target: &[u32], width: usize, what: &str) {
        self.layer.audit(what);
        assert_eq!(self.search.len(), self.layer.references.len(), "{what}");
        let (all, run_jobs) = (vec![true; self.unread.len()], |jobs: usize, work: &(dyn Fn(usize) + Sync)| (0..jobs).for_each(work));
        for (number, (kept, reference)) in self.search.iter().zip(&self.layer.references).enumerate() {
            let mut fresh = SearchPlanes::new(self.layer.width, self.layer.height);
            fresh.update(&reference.picture, &all, &run_jobs);
            assert!(fresh == *kept, "{what}: the search planes of reference {number}");
        }
        if self.unread.iter().all(|&unread| unread) {
            return;
        }
        // 아직 읽지 않은 칸은 지금 목표로 바꿔 놓고 견준다
        let mut fresh = Picture::new(self.layer.width, self.layer.height).unwrap();
        fresh.planes.clone_from(&self.source.planes);
        let read: Vec<bool> = self.unread.iter().map(|&unread| !unread).collect();
        fresh.load(target, width, &read, &run_jobs);
        fresh.extend(&all, MARGIN, &run_jobs);
        assert!(fresh.planes == self.source.planes, "{what}: the source picture");
        let mut luma = SourceLuma::default();
        luma.update(&self.source, &all, &run_jobs);
        assert!(luma == self.luma, "{what}: the source luma");
    }
}

impl LargeBlockEncoder {
    /// `width` · `height` 는 16 의 배수로 채운 크기다.
    pub(crate) fn new(width: usize, height: usize) -> Result<LargeBlockEncoder, String> {
        Ok(LargeBlockEncoder {
            layer: LargeBlockLayer::new(width, height)?,
            source: Picture::new(width, height)?,
            luma: SourceLuma::default(),
            unread: vec![true; width / CELL * (height / CELL)],
            search: Vec::new(),
            fields: Vec::new(),
            previous: Vec::new(),
            scratch: Mutex::new(Vec::new()),
            decided: Default::default(),
        })
    }

    /// 앞 장을 직전 장 끝의 화면에 맞춘다(`LargeBlockLayer::sync`).
    pub(crate) fn sync(&mut self, screen: &[u32], width: usize, threads: &EncoderThreads) {
        let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| threads.run(jobs, work);
        if let Some(changed) = self.layer.sync(screen, width, &run_jobs).expect("the encoder reference fits in memory") {
            if self.search.is_empty() {
                self.search.push(SearchPlanes::new(self.layer.width, self.layer.height));
            }
            self.search[0].update(&self.layer.references[0].picture, &changed, &run_jobs);
        }
    }

    /// 부호화 목표를 읽는다. `changed` = 목표가 이번 장에 바뀐 칸들. 이번 장의 바뀐 칸은 장이 끝나면 복원 화면으로 되돌아가므로 다음에 다시 읽는다.
    pub(crate) fn look(&mut self, target: &[u32], width: usize, changed: &[bool], threads: &EncoderThreads) {
        self.skip_look(changed);
        let cells = std::mem::replace(&mut self.unread, changed.to_vec());
        self.source.load(target, width, &cells, &|jobs, work| threads.run(jobs, work));
        self.look_at_source(&cells, threads);
    }

    /// `source` 의 `changed` 칸들을 부르는 쪽이 갈아 끼웠다.
    pub(crate) fn look_at_source(&mut self, changed: &[bool], threads: &EncoderThreads) {
        let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| threads.run(jobs, work);
        self.source.extend(changed, MARGIN, &run_jobs);
        self.luma.update(&self.source, changed, &run_jobs);
    }

    /// 목표가 바뀌었지만 이번 장에는 읽을 일이 없다.
    pub(crate) fn skip_look(&mut self, changed: &[bool]) {
        mark(&mut self.unread, changed);
    }

    /// 1비트의 값: 제곱 오차(×4 화소)로, 절대값 합(8비트)으로.
    fn bit_prices(&self, step: u8) -> [f32; 2] {
        let spacing = quantizers(step)[0].step as f32 / 16.0;
        let lambda = LAMBDA * spacing * spacing * if self.layer.references.is_empty() { FIRST_FRAME_LAMBDA } else { 1.0 };
        [lambda, ROUGH_PRICE * lambda.sqrt() / 4.0]
    }

    /// `cells` 의 거친 벡터를 직전 화면에서 찾는다. 이 층이 그리게 될 칸은 모두 `cells` 안에 있어야 한다.
    pub(crate) fn search_nearest(&mut self, cells: &[bool], step: u8, threads: &EncoderThreads) {
        self.previous = std::mem::take(&mut self.fields);
        self.search_references(0..self.search.len().min(1), cells, step, threads);
    }

    /// 목표 · 직전 화면 · 거기서 찾은 벡터(앞 장이 없으면 비었다).
    pub(crate) fn nearest(&self) -> (&Picture, Option<(&Picture, &CoarseField)>) {
        (&self.source, self.layer.references.first().map(|reference| &reference.picture).zip(self.fields.first()))
    }

    fn search_references(&mut self, numbers: std::ops::Range<usize>, cells: &[bool], step: u8, threads: &EncoderThreads) {
        let (nothing, [_, price]) = (CoarseField::default(), self.bit_prices(step));
        let one = |number: usize| CoarseSearch { source: &self.luma, reference: &self.search[number], sparse: number > 0, previous: self.previous.get(number).unwrap_or(&nothing), mask: cells, price };
        let found = search_coarse(&numbers.map(one).collect::<Vec<_>>(), threads);
        self.fields.extend(found);
    }

    /// `mask` 의 16×16 칸들을 어떻게 그릴지 매크로블록마다 정한다. `is_kept` 가 거절한 매크로블록의 칸은 `mask` 에서 지운다.
    pub(crate) fn decide(&mut self, step: u8, mask: &mut [bool], is_kept: KeepBlock<'_>, threads: &EncoderThreads) {
        self.search_references(1..self.search.len(), mask, step, threads);
        let [lambda, price] = self.bit_prices(step);
        let LargeBlockEncoder { layer, source, luma, search, fields, scratch, .. } = self;
        let (width, height, quantizers) = (layer.width, layer.height, quantizers(step));
        let ratio = quantizers[0].step as f32 / quantizers[1].step as f32;
        let references = layer.references.iter().map(|reference| &reference.picture).collect();
        let frame = Frame { width, height, source, luma, references, search, fields, quantizers, lambda, price, chroma_weight: ratio * ratio / 4.0 };
        let mut cells = block_cells(mask, width, height);
        let mut records = frame.decide_all(&layer.model, scratch, threads, &mut cells, None, is_kept, &mut layer.drawn);
        let is_left_out = |record: &Record| record.coded.leaves.is_empty();
        if records.iter().all(|record| is_left_out(record) || record.coded.leaves[0].skipped) {
            // 모두 건너뛴 장은 형식에 없다: 하나는 싣는다
            if let Some(first) = records.iter().position(|record| !is_left_out(record)) {
                records = frame.decide_all(&layer.model, scratch, threads, &mut cells, Some(first), &|_, _, _| true, &mut layer.drawn);
            }
        }
        let (across, blocks) = (width / CELL, width.div_ceil(BLOCK));
        mask.iter_mut().enumerate().for_each(|(k, drawn)| *drawn &= cells[k / across / 2 * blocks + k % across / 2] != 0);
        self.decided = (cells, records);
    }

    /// `decide` 가 정한 장을 부호화해 `screen` 에 그린다. `mask` 는 `decide` 가 남긴 16×16 칸들이다(적어도 하나). 화면이 없으면(시험 도구) 모든 칸이어야 한다.
    /// `beside` 는 `threads` 와 같은 풀의 다른 레인이다(`EncoderThreads::lane_beside`).
    pub(crate) fn encode(&mut self, step: u8, mask: &[bool], screen: Option<Screen<'_>>, threads: &EncoderThreads, beside: &EncoderThreads) -> Vec<u8> {
        let mut coder = RangeEncoder::new(Vec::new());
        self.encode_into(&mut coder, step, mask, screen, threads, beside);
        coder.finish()
    }

    /// 싣는 곳을 부르는 쪽이 준다(시작 확률을 배우는 도구는 세는 부호기를 넣는다).
    pub(crate) fn encode_into<C: BinaryCoder + Send>(&mut self, coder: &mut C, step: u8, mask: &[bool], screen: Option<Screen<'_>>, threads: &EncoderThreads, beside: &EncoderThreads) {
        let (cells, records) = std::mem::take(&mut self.decided);
        let LargeBlockEncoder { layer, source, search, .. } = self;
        let (width, height, quantizers) = (layer.width, layer.height, quantizers(step));
        let across = width.div_ceil(BLOCK);
        let mut fresh: Vec<u16> = records.iter().map(|record| record.coded.fresh).collect();
        drop_outside(&mut fresh, width, height);
        // 싣기는 한 줄로 돈다 — 거르기 · 새 참조 만들기와 겹친다. 둘은 서로의 결과를 보지 않는다(세기는 맨 뒤에 싣는다)
        let (available, used, mut strengths) = (layer.references.len(), layer.references.len() as u8, [0; 3]);
        let mut model = std::mem::replace(&mut layer.model, Box::new(LargeBlockModel::untrained()));
        {
            let writing = Mutex::new((&mut *coder, &mut *model));
            let drawing = Mutex::new((&mut *layer, search, screen, &mut strengths));
            threads.run(2, &|job| {
                if job == 0 {
                    let (coder, model) = &mut *lock(&writing);
                    let done = code_reference_count(*coder, used, available);
                    debug_assert!(done.is_ok());
                    code_records(*coder, model, used, across, &cells, &records);
                    return;
                }
                let run_jobs = |jobs: usize, work: &(dyn Fn(usize) + Sync)| beside.run(jobs, work);
                let (layer, search, screen, strengths) = &mut *lock(&drawing);
                layer.surround_drawn(mask, screen.as_ref(), &run_jobs);
                **strengths = pick_strengths(&layer.drawn, source, &fresh, &quantizers, across, beside);
                let changed = layer.finish(**strengths, &fresh, &quantizers, mask, screen.take(), &run_jobs).expect("the encoder reference fits in memory");
                let oldest = if search.len() == REFERENCES_MAX { search.pop() } else { None };
                let mut planes = oldest.unwrap_or_else(|| SearchPlanes::new(width, height));
                planes.update(&layer.references[0].picture, &changed, &run_jobs);
                search.insert(0, planes);
            });
        }
        layer.model = model;
        code_strengths(coder, &mut strengths);
    }
}

fn code_records<C: BinaryCoder>(coder: &mut C, model: &mut LargeBlockModel, references: u8, across: usize, cells: &[u8], records: &[Record]) {
    let nothing = PlaneLevels::default();
    let done = code_frame_blocks(coder, model, references, across, cells, &mut Written::new(records, [&nothing; 3]));
    // 고르는 자리마다 문법의 범위를 지키므로 실패는 부호기의 결함이다 — 그래도 났다면 뷰어가 그 장을 거절하고 초기화를 청한다
    debug_assert!(done.is_ok(), "the encoder chose something outside the syntax");
}

/// 평면마다의 거르기 세기: 장에 고르게 흩어진 칸들을 세기 일곱으로 모두 걸러 보고 제곱 오차가 가장 작은 것을 고른다.
fn pick_strengths(drawn: &Picture, source: &Picture, fresh: &[u16], quantizers: &[Quantizer; 2], across: usize, threads: &EncoderThreads) -> [u8; 3] {
    let coded: Vec<(usize, u16)> = fresh.iter().copied().enumerate().filter(|(_, blocks)| *blocks != 0).collect();
    let samples: Vec<(usize, u16)> = coded.iter().copied().step_by(coded.len().div_ceil(FILTER_SAMPLES).max(1)).collect();
    // 평면 · 세기마다의 제곱 오차
    let sums = Mutex::new([[0u64; STRENGTH_MAX as usize]; 3]);
    threads.run(samples.len(), &|k| {
        let (cell, blocks) = samples[k];
        let (x, y) = (cell % across * FILTER_CELL, cell / across * FILTER_CELL);
        let mut filtered = [[0i16; FILTER_CELL * FILTER_CELL]; STRENGTH_MAX as usize];
        for plane in 0..3 {
            let limits = std::array::from_fn(|k| threshold(k as u8 + 1, quantizers[(plane > 0) as usize].step));
            filter_cell_strengths(plane > 0, &drawn.planes[plane], drawn.at(x, y), drawn.stride, &limits, blocks, &mut filtered);
            let errors = filtered.each_ref().map(|filtered| {
                let one = |k: usize| {
                    let (bx, by) = (k % 4 * 8, k / 4 * 8);
                    squared_error(&source.planes[plane][source.at(x + bx, y + by)..], source.stride, &filtered[by * FILTER_CELL + bx..], FILTER_CELL, 8, 8) as u64
                };
                (0..16).filter(|k| blocks >> k & 1 == 1).map(one).sum::<u64>()
            });
            lock(&sums)[plane].iter_mut().zip(errors).for_each(|(sum, error)| *sum += error);
        }
    });
    sums.into_inner().unwrap_or_else(|e| e.into_inner()).map(|errors| {
        // 둘씩 견줘 올라간다
        let mut round: Vec<(u64, u8)> = errors.into_iter().zip(1..).collect();
        while round.len() > 1 {
            round = round.chunks(2).map(|pair| if pair.len() == 2 && pair[1].0 < pair[0].0 { pair[1] } else { pair[0] }).collect();
        }
        round[0].1
    }).each_ref().map(|v| *v)
}
