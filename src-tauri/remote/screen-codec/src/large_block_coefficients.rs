//! 큰 블록 변환층의 계수 문법(4×4 ~ 32×32). 부호기와 복호기가 같은 함수를 돈다.
//!
//! 자리 문법은 stc1 의 변환층과 같다(`transform_coefficients`): JPEG(ITU-T T.81, 1992) 산술 부호화 모드의 AC 문법을 지그재그 순서로 돌고,
//! 0 이 `POSITION_FLAGS_MAX` 자리 이어지면 남은 0 개수를 등급(단항) + 가수로 싣는다. 크기도 같은 표준의 등급(단항) + 가수다.
//! 문맥의 재료는 셋이다: 변환 크기 · 성분, 자리(8×8 의 같은 주파수), 왼쪽 · 위 변환 블록이 같은 주파수 칸에서 가진 가장 큰 크기의 등급 둘(값 쌍 → 문맥 표).
//! 같은 블록에서 이미 푼 계수의 크기 · 개수는 보지 않고, 이웃의 크기를 더하지 않는다.

use crate::binary_range_coder::{AdaptiveBit, BinaryCoder};

/// 수준값 크기의 상한.
pub(crate) const LEVEL_MAX: i32 = (1 << 14) - 1;
/// 0 이 이어질 때 자리마다 [0 이 아닌가?] 를 쓰는 자리 수.
const POSITION_FLAGS_MAX: usize = 8;

/// 변환 블록의 종류: 밝기 4 · 8 · 16 · 32, 색 4 · 8 · 16 · 32.
pub(crate) const BLOCK_KINDS: usize = 8;
#[inline(always)]
pub(crate) const fn block_kind(plane: usize, size_log2: usize) -> usize {
    if plane == 0 {
        size_log2 - 2
    } else {
        size_log2 + 2
    }
}

/// 자리 문맥 칸: 4×4 는 제 자리 16, 나머지는 8×8 의 같은 주파수 자리 64.
const POSITION_CELL_START: [usize; BLOCK_KINDS] = [0, 16, 80, 144, 208, 224, 288, 352];
const POSITION_CELLS: usize = 416;
/// 자리의 거친 띠(크기 · 0 줄 문맥): 8×8 지그재그 순번으로 0(DC) · 1~2 · 3~5 · 6~9 · 10~20 · 21~.
const BANDS: usize = 6;
const fn band_of(rank8: usize) -> u8 {
    match rank8 {
        0 => 0,
        1..=2 => 1,
        3..=5 => 2,
        6..=9 => 3,
        10..=20 => 4,
        _ => 5,
    }
}

/// n×n 지그재그 순번 → 행 우선 자리(JPEG 1992 의 지그재그).
const fn zigzag<const N: usize>(n: usize) -> [u16; N] {
    let mut order = [0u16; N];
    let (mut x, mut y, mut k) = (0usize, 0usize, 0);
    while k < N {
        order[k] = (y * n + x) as u16;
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

const ZIGZAG4: [u16; 16] = zigzag::<16>(4);
const ZIGZAG8: [u16; 64] = zigzag::<64>(8);
const ZIGZAG16: [u16; 256] = zigzag::<256>(16);
const ZIGZAG32: [u16; 1024] = zigzag::<1024>(32);

const RANK8_OF_PLACE: [u8; 64] = {
    let mut rank = [0u8; 64];
    let mut k = 0;
    while k < 64 {
        rank[ZIGZAG8[k] as usize] = k as u8;
        k += 1;
    }
    rank
};

/// 순번 하나의 문맥 재료.
#[derive(Clone, Copy)]
pub(crate) struct Rank {
    /// 자리 문맥 칸(종류의 시작부터)
    cell: u8,
    band: u8,
    /// 정규화 주파수 4×4 칸(이웃 등급 지도의 자리)
    grid: u8,
}

const fn ranks<const N: usize>(n: usize, order: &[u16; N]) -> [Rank; N] {
    let mut table = [Rank { cell: 0, band: 0, grid: 0 }; N];
    let mut k = 0;
    while k < N {
        let (x, y) = (order[k] as usize % n, order[k] as usize / n);
        // n 점 기저 u 의 주파수 = 8점 기저 u · 8 / n
        let rank8 = RANK8_OF_PLACE[(y * 8 / n) * 8 + x * 8 / n];
        table[k] = Rank { cell: if n == 4 { k as u8 } else { rank8 }, band: band_of(rank8 as usize), grid: ((y * 4 / n) * 4 + x * 4 / n) as u8 };
        k += 1;
    }
    table
}

static RANKS4: [Rank; 16] = ranks(4, &ZIGZAG4);
static RANKS8: [Rank; 64] = ranks(8, &ZIGZAG8);
static RANKS16: [Rank; 256] = ranks(16, &ZIGZAG16);
static RANKS32: [Rank; 1024] = ranks(32, &ZIGZAG32);

/// 순번 → 뒤집힌 자리(줄 = 가로 주파수, 칸 = 세로 주파수). 변환 커널이 계수를 그렇게 든다.
const fn places<const N: usize>(n: usize, order: &[u16; N]) -> [u16; N] {
    let mut table = [0u16; N];
    let mut k = 0;
    while k < N {
        table[k] = (order[k] as usize % n * n + order[k] as usize / n) as u16;
        k += 1;
    }
    table
}
const fn inverted<const N: usize>(table: &[u16; N]) -> [u16; N] {
    let mut inverse = [0u16; N];
    let mut k = 0;
    while k < N {
        inverse[table[k] as usize] = k as u16;
        k += 1;
    }
    inverse
}
static PLACES4: [u16; 16] = places(4, &ZIGZAG4);
static PLACES8: [u16; 64] = places(8, &ZIGZAG8);
static PLACES16: [u16; 256] = places(16, &ZIGZAG16);
static PLACES32: [u16; 1024] = places(32, &ZIGZAG32);
static RANK_AT4: [u16; 16] = inverted(&PLACES4);
static RANK_AT8: [u16; 64] = inverted(&PLACES8);
static RANK_AT16: [u16; 256] = inverted(&PLACES16);
static RANK_AT32: [u16; 1024] = inverted(&PLACES32);

/// 지그재그 순번 → 뒤집힌 자리.
#[inline(always)]
pub(crate) fn places_of(size_log2: usize) -> &'static [u16] {
    match size_log2 {
        2 => &PLACES4,
        3 => &PLACES8,
        4 => &PLACES16,
        _ => &PLACES32,
    }
}

/// 뒤집힌 자리 → 지그재그 순번.
#[inline(always)]
pub(crate) fn rank_table(size_log2: usize) -> &'static [u16] {
    match size_log2 {
        2 => &RANK_AT4,
        3 => &RANK_AT8,
        4 => &RANK_AT16,
        _ => &RANK_AT32,
    }
}

#[inline(always)]
fn ranks_of(size_log2: usize) -> &'static [Rank] {
    match size_log2 {
        2 => &RANKS4,
        3 => &RANKS8,
        4 => &RANKS16,
        _ => &RANKS32,
    }
}

/// 변환 블록 하나가 이웃에게 남기는 등급 지도: 정규화 주파수 4×4 칸마다 가장 큰 크기의 등급(0 · 1 · 2 · 3 이상) 2비트.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Grades(pub(crate) u32);

impl Grades {
    #[inline(always)]
    fn raise(&mut self, grid: u8, magnitude: u32) {
        let (shift, grade) = (2 * grid as u32, magnitude.min(3));
        if grade > (self.0 >> shift) & 3 {
            self.0 = self.0 & !(3 << shift) | grade << shift;
        }
    }

    /// 블록 전체의 등급: 0 = 비었다, 1 = ±1 뿐, 2 = 더 큰 계수가 있다.
    #[inline(always)]
    pub(crate) fn whole(self) -> usize {
        (self.0 != 0) as usize + (self.0 & 0xAAAA_AAAA != 0) as usize
    }
}

/// (왼쪽 등급, 위 등급) → 문맥 넷.
const PAIR_CONTEXTS: usize = 4;
static PAIR_CONTEXT: [u8; 16] = [
    0, 1, 2, 3, //
    1, 2, 2, 3, //
    2, 2, 3, 3, //
    3, 3, 3, 3,
];

const RUN_CATEGORIES: usize = 9;
/// 크기 3 이상은 크기 − 2 를 등급 + 가수로 싣는다. 크기의 상한이 드는 가장 큰 등급.
const LARGE_CATEGORIES: usize = 13;

/// 계수 문법의 적응 상태.
#[derive(Clone)]
pub(crate) struct CoefficientModel {
    /// [0 아닌 계수?] — (종류, V 는 따로) × 화면내 × 왼쪽 · 위 블록의 등급. 다른 성분의 값 · 조각의 크기는 보지 않는다
    filled: [[AdaptiveBit; 9]; (BLOCK_KINDS + 4) * 2],
    /// 자리 칸 × 이웃 문맥
    end: [[AdaptiveBit; PAIR_CONTEXTS]; POSITION_CELLS],
    nonzero: [[AdaptiveBit; PAIR_CONTEXTS]; POSITION_CELLS],
    /// 자리 플래그 뒤에 남은 0 개수
    run_is_zero: [[AdaptiveBit; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
    run_category: [[AdaptiveBit; RUN_CATEGORIES]; BLOCK_KINDS],
    run_mantissa: [[AdaptiveBit; RUN_CATEGORIES + 1]; BLOCK_KINDS],
    /// |수준값| > 1 · > 2 — (종류, 띠) × 이웃 문맥
    above_one: [[AdaptiveBit; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
    above_two: [[AdaptiveBit; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
    /// 크기 3 이상 — (밝기 · 색) × 띠
    large_category: [[AdaptiveBit; LARGE_CATEGORIES]; 2 * BANDS],
    large_mantissa: [[AdaptiveBit; LARGE_CATEGORIES + 1]; 2 * BANDS],
}

impl CoefficientModel {
    pub(crate) fn untrained() -> CoefficientModel {
        let even = AdaptiveBit::EVEN;
        CoefficientModel {
            filled: [[even; 9]; (BLOCK_KINDS + 4) * 2],
            end: [[even; PAIR_CONTEXTS]; POSITION_CELLS],
            nonzero: [[even; PAIR_CONTEXTS]; POSITION_CELLS],
            run_is_zero: [[even; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
            run_category: [[even; RUN_CATEGORIES]; BLOCK_KINDS],
            run_mantissa: [[even; RUN_CATEGORIES + 1]; BLOCK_KINDS],
            above_one: [[even; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
            above_two: [[even; PAIR_CONTEXTS]; BLOCK_KINDS * BANDS],
            large_category: [[even; LARGE_CATEGORIES]; 2 * BANDS],
            large_mantissa: [[even; LARGE_CATEGORIES + 1]; 2 * BANDS],
        }
    }

    /// 적응 비트 표 전부, 초기 표의 차례로.
    pub(crate) fn tables_mut(&mut self) -> [&mut [AdaptiveBit]; 10] {
        [
            self.filled.as_flattened_mut(),
            self.end.as_flattened_mut(),
            self.nonzero.as_flattened_mut(),
            self.run_is_zero.as_flattened_mut(),
            self.run_category.as_flattened_mut(),
            self.run_mantissa.as_flattened_mut(),
            self.above_one.as_flattened_mut(),
            self.above_two.as_flattened_mut(),
            self.large_category.as_flattened_mut(),
            self.large_mantissa.as_flattened_mut(),
        ]
    }

    #[inline(always)]
    pub(crate) fn filled(&mut self, plane: usize, size_log2: usize, intra: bool, left: Grades, above: Grades) -> &mut AdaptiveBit {
        let kind = block_kind(plane, size_log2) + if plane == 2 { 4 } else { 0 };
        &mut self.filled[kind * 2 + intra as usize][left.whole() * 3 + above.whole()]
    }
}

/// 블록 하나의 수준값을 주고받는 곳 — 순번은 지그재그다. 부호기는 0 아닌 값을 차례로 내고, 복호기는 읽은 값을 받는다.
pub(crate) trait BlockLevels {
    /// 부호기: 순번 `from` 부터 다음 0 아닌 값까지의 0 의 수. 남은 값이 없으면 `None`. 복호기에서는 뜻이 없다.
    fn zeros_from(&self, from: usize) -> Option<usize>;
    /// 부호기: 다음 0 아닌 값을 꺼낸다.
    fn take(&mut self) -> i32;
    /// 복호기: 읽은 값을 받는다.
    fn store(&mut self, rank: usize, level: i32);
}

/// 부호기의 블록: 0 아닌 (순번, 수준값)을 순번 차례로.
pub(crate) struct WrittenLevels<'a>(pub(crate) &'a [(u16, i16)]);

impl BlockLevels for WrittenLevels<'_> {
    #[inline(always)]
    fn zeros_from(&self, from: usize) -> Option<usize> {
        self.0.first().map(|&(rank, _)| rank as usize - from)
    }

    #[inline(always)]
    fn take(&mut self) -> i32 {
        let level = self.0.first().map_or(0, |&(_, level)| level as i32);
        self.0 = self.0.get(1..).unwrap_or(&[]);
        level
    }

    #[inline(always)]
    fn store(&mut self, _: usize, _: i32) {}
}

/// 양의 정수 v(≥ 1): 등급 c = ⌊log2 v⌋ 를 단항으로, 등급 아래 비트는 맨 위 하나만 문맥으로, 나머지는 반반.
#[inline]
pub(crate) fn code_category<C: BinaryCoder>(coder: &mut C, category: &mut [AdaptiveBit], mantissa: &mut [AdaptiveBit], v: u32, max_category: u32) -> u32 {
    let wanted = 31 - v.max(1).leading_zeros();
    debug_assert!(!C::ENCODES || wanted <= max_category);
    let mut c = 0;
    while c < max_category && coder.code_adaptive(&mut category[c as usize], c < wanted) {
        c += 1;
    }
    let mut value = 1u32;
    for i in (0..c).rev() {
        let bit = (v >> i) & 1 == 1;
        let coded = if i + 1 == c { coder.code_adaptive(&mut mantissa[c as usize], bit) } else { coder.code_even(bit) };
        value = value << 1 | coded as u32;
    }
    value
}

/// `code_category` 에서 v ≥ 2 임을 아는 것: 등급 단항의 첫 비트가 없다.
#[inline]
pub(crate) fn code_nonzero_category<C: BinaryCoder>(coder: &mut C, category: &mut [AdaptiveBit], mantissa: &mut [AdaptiveBit], v: u32, max_category: u32) -> u32 {
    let wanted = 31 - v.max(2).leading_zeros();
    debug_assert!(!C::ENCODES || wanted <= max_category);
    let mut c = 1;
    while c < max_category && coder.code_adaptive(&mut category[c as usize], c < wanted) {
        c += 1;
    }
    let mut value = 1u32;
    for i in (0..c).rev() {
        let bit = (v >> i) & 1 == 1;
        let coded = if i + 1 == c { coder.code_adaptive(&mut mantissa[c as usize], bit) } else { coder.code_even(bit) };
        value = value << 1 | coded as u32;
    }
    value
}

/// 0 아닌 계수 하나의 크기와 부호. 부호는 반반이다.
#[inline(always)]
fn code_level<C: BinaryCoder>(coder: &mut C, one: &mut AdaptiveBit, two: &mut AdaptiveBit, large: (&mut [AdaptiveBit], &mut [AdaptiveBit]), level: i32) -> Result<i32, Corrupt> {
    let magnitude = level.unsigned_abs();
    let mut coded = 1;
    if coder.code_adaptive(one, magnitude > 1) {
        coded = 2;
        if coder.code_adaptive(two, magnitude > 2) {
            coded = 2 + code_category(coder, large.0, large.1, magnitude.saturating_sub(2), LARGE_CATEGORIES as u32) as i32;
            if coded > LEVEL_MAX {
                return Err(Corrupt("a level is out of range"));
            }
        }
    }
    Ok(if coder.code_even(level < 0) { -coded } else { coded })
}

/// 비지 않은 변환 블록 하나. 왼쪽 · 위 블록의 등급 지도로 문맥을 고르고 제 등급 지도를 돌려준다.
/// `Err` = 0 줄이 블록을 넘었거나 수준값이 너무 크다(복호기: 망가진 흐름).
pub(crate) fn code_coefficient_block<C: BinaryCoder>(
    coder: &mut C,
    model: &mut CoefficientModel,
    plane: usize,
    size_log2: usize,
    left: Grades,
    above: Grades,
    block: &mut impl BlockLevels,
) -> Result<Grades, Corrupt> {
    let (kind, ranks) = (block_kind(plane, size_log2), ranks_of(size_log2));
    let count = ranks.len();
    let cells = POSITION_CELL_START[kind];
    let neighbours: [u8; 16] = std::array::from_fn(|g| PAIR_CONTEXT[((left.0 >> (2 * g) & 3) | (above.0 >> (2 * g) & 3) << 2) as usize]);
    let mut grades = Grades::default();
    let mut k = 0;
    loop {
        // 여기 오면 자리 k 뒤에 0 아닌 계수가 적어도 하나 있다
        let mut flags = 0;
        while k + 1 < count && flags < POSITION_FLAGS_MAX {
            let rank = ranks[k];
            let context = neighbours[rank.grid as usize] as usize;
            if coder.code_adaptive(&mut model.nonzero[cells + rank.cell as usize][context], C::ENCODES && block.zeros_from(k) == Some(0)) {
                break;
            }
            (k, flags) = (k + 1, flags + 1);
        }
        if flags == POSITION_FLAGS_MAX && k + 1 < count {
            let rank = ranks[k];
            let run = if C::ENCODES { block.zeros_from(k).unwrap_or(0) as u32 } else { 0 };
            let zero = &mut model.run_is_zero[kind * BANDS + rank.band as usize][neighbours[rank.grid as usize] as usize];
            if !coder.code_adaptive(zero, run == 0) {
                let most = (count - 1 - k) as u32;
                let run = code_category(coder, &mut model.run_category[kind], &mut model.run_mantissa[kind], run, 31 - most.leading_zeros());
                if run > most {
                    return Err(Corrupt("a zero run passes the end of its block"));
                }
                k += run as usize;
            }
        }
        let rank = ranks[k];
        let context = neighbours[rank.grid as usize] as usize;
        let (row, large) = (kind * BANDS + rank.band as usize, (plane > 0) as usize * BANDS + rank.band as usize);
        let level = code_level(
            coder,
            &mut model.above_one[row][context],
            &mut model.above_two[row][context],
            (&mut model.large_category[large], &mut model.large_mantissa[large]),
            if C::ENCODES { block.take() } else { 0 },
        )?;
        block.store(k, level);
        grades.raise(rank.grid, level.unsigned_abs());
        k += 1;
        if k == count {
            return Ok(grades);
        }
        let rank = ranks[k];
        let context = neighbours[rank.grid as usize] as usize;
        if coder.code_adaptive(&mut model.end[cells + rank.cell as usize][context], C::ENCODES && block.zeros_from(k).is_none()) {
            return Ok(grades);
        }
    }
}

/// 망가진 흐름. 무엇이 틀렸는지 적는다(오류 문자열은 크레이트 밖에서 영어로 보인다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Corrupt(pub(crate) &'static str);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary_range_coder::{RangeDecoder, RangeEncoder};

    struct ReadLevels(Vec<i16>);

    impl BlockLevels for ReadLevels {
        fn zeros_from(&self, _: usize) -> Option<usize> {
            unreachable!("the decoder never asks")
        }
        fn take(&mut self) -> i32 {
            unreachable!("the decoder never asks")
        }
        fn store(&mut self, rank: usize, level: i32) {
            self.0[rank] = level as i16;
        }
    }

    /// 크기 · 성긴 정도 · 이웃 등급을 섞은 블록들이 그대로 돌아오고, 뒤에 남는 바이트가 없다.
    #[test]
    fn coefficient_blocks_of_every_size_round_trip() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move |n: u32| {
            (seed ^= seed << 13, seed ^= seed >> 17, seed ^= seed << 5);
            seed % n
        };
        let mut blocks = Vec::new();
        for i in 0..6000 {
            let plane = i % 3;
            let size_log2 = 2 + next(4) as usize;
            let count = 1usize << (2 * size_log2);
            let (sparse, reach, large) = (1 + next(40), 1 + next(count as u32) as usize, [2, 4, 40, 16384][next(4) as usize]);
            let mut levels = vec![0i16; count];
            for level in &mut levels[..reach] {
                if next(sparse) == 0 {
                    let magnitude = next(large) as i32;
                    *level = if next(2) == 0 { magnitude } else { -magnitude } as i16;
                }
            }
            if levels.iter().all(|&l| l == 0) {
                levels[reach - 1] = 1;
            }
            blocks.push((plane, size_log2, Grades(next(u32::MAX)), Grades(if next(3) == 0 { 0 } else { next(u32::MAX) }), levels));
        }
        let mut model = CoefficientModel::untrained();
        let mut encoder = RangeEncoder::new(Vec::new());
        let written: Vec<Grades> = blocks
            .iter()
            .map(|(plane, size_log2, left, above, levels)| {
                let list: Vec<(u16, i16)> = levels.iter().enumerate().filter(|(_, &l)| l != 0).map(|(k, &l)| (k as u16, l)).collect();
                code_coefficient_block(&mut encoder, &mut model, *plane, *size_log2, *left, *above, &mut WrittenLevels(&list)).unwrap()
            })
            .collect();
        let bytes = encoder.finish();
        let mut model = CoefficientModel::untrained();
        let mut decoder = RangeDecoder::new(&bytes);
        for (i, ((plane, size_log2, left, above, levels), grades)) in blocks.iter().zip(&written).enumerate() {
            let mut read = ReadLevels(vec![0; levels.len()]);
            let got = code_coefficient_block(&mut decoder, &mut model, *plane, *size_log2, *left, *above, &mut read).unwrap();
            assert!(read.0 == *levels && got == *grades, "block {i}: plane {plane} size {size_log2}");
        }
        assert!(decoder.has_no_trailing_bytes());
    }
}
