//! 큰 블록 변환층의 매크로블록 문법. 부호기와 복호기가 같은 함수를 돈다.
//!
//! 모든 매크로블록은 32×32 이고 장을 왼쪽 위부터 줄 차례로 덮는다. 매크로블록마다
//!   [건너뜀?] 이면 이웃 벡터의 중앙값(없는 이웃은 0)으로 바로 앞 장을 옮겨 오고 끝난다(잔차 없음). 아니면
//!   [화면내?] · (화면내면 방식 번호) · 조각 번호(0 = 하나, 1 = 가로세로 둘씩 넷, 2 = 넷씩 열여섯) · (화면간이면 [예측이 둘인가?] · [밝기 보상?])
//! 이 온 뒤 조각들이 줄 차례로 온다. 조각은 화면간이면 예측 하나, 화면내면 변환 크기를 고르는 단위일 뿐이다 — 화면내 예측은 매크로블록 통째로 한 번 한다.
//!   조각 머리: (화면간이면 벡터마다 참조 번호 · 이웃 중앙값에서의 차 — 가로를 끝까지 실은 다음 세로, 저마다 [0 인가?] · 부호 · 크기) · 밝기 변환 번호 · 색 변환 번호
//! 조각 머리 다음에 변환 블록 · 평면마다 [0 아닌 계수?] 와 계수(`large_block_coefficients`)가 온다. 변환 블록은 조각을 넘지 않는다.
//! 이 층이 매크로블록의 16×16 칸 가운데 일부만 그리면 그 칸의 조각만 온다(건너뜀 · 조각 하나는 쓸 수 없다). 비트의 자리는 앞 장이 있나 · 일부만
//! 그리나에 따라 달라지지 않는다 — 쓸 수 없는 값이 오면 망가진 흐름이다.
//!
//! 근거: 안 실은 매크로블록(H.263 의 COD, 1996 · JVT-C027, 2002), 32×32 매크로블록과 그 안의 벡터 하나 · 넷(H.263 부속 F · Q, 1998), 매크로블록 안을 같은 크기로 나눈
//! 조각 1 · 4 · 16(H.264 2003 · 2005 의 매크로블록 종류), 조각마다 고르는 DCT 크기(Chen 1989 · Vaisey · Gersho 1992 · H.264 2005),
//! 이웃 셋의 성분마다 중앙값에서의 벡터 차(H.263, 1996), 앞 장 여럿(H.263 부속 U, 2000), 두 예측의 평균(MPEG-1, 1993 · Flierl · Girod 2003),
//! 블록 밝기 보상(Kamikura 1998). 번호는 모두 깊이가 고정된 이진 나무이고, 문맥은 이웃의 값 묶음 그대로다(VCEG-L13, 2001 · 건너뜀은 JBIG 의 판, 1993 — 개수 · 합으로 뭉치지 않는다).

use crate::binary_range_coder::{AdaptiveBit, BinaryCoder};
use crate::initial_probability_table::load_initial_probabilities;
use crate::large_block_coefficients::{code_coefficient_block, code_nonzero_category, BlockLevels, CoefficientModel, Corrupt, Grades};

/// 초기화 장의 확률 — 개발용 장면들에서 센 빈도로 만든 고정 표다(꼴은 `initial_probability_table`, 차례는 `LargeBlockModel::tables_mut`).
static INITIAL_PROBABILITIES: &[u8] = include_bytes!("large_block_initial_probabilities.bin");
/// 시작값을 몇 번 본 것으로 치나(개발용 장면에서 4 · 6 · 9 · 14 를 견줘 고른 값).
const INITIAL_OBSERVATIONS: u16 = 9;

/// 매크로블록 한 변. 어느 장이든 같다 — 크기를 흐름에 싣지 않는다.
pub(crate) const BLOCK: usize = 1 << BLOCK_LOG2;
pub(crate) const BLOCK_LOG2: usize = 5;
/// 이 층이 그리나 마나를 정하는 칸 한 변.
pub(crate) const CELL: usize = 16;
/// 매크로블록의 네 칸(비트 = 줄 · 2 + 칸)을 다 그린다.
pub(crate) const ALL_CELLS: u8 = 0b1111;

pub(crate) const REFERENCES_MAX: usize = 4;
/// 벡터 성분의 크기 상한(1/4 화소) — 문법이 받는 값의 한계다. 그림 안을 가리키는지는 예측할 때 따로 본다.
pub(crate) const VECTOR_COMPONENT_MAX: i32 = (1 << 14) - 1;
/// 밝기 보상의 |배율 − 64| 와 |더하기| 의 상한.
pub(crate) const WEIGHT_SCALE_REACH: i32 = 32;
pub(crate) const WEIGHT_ADD_REACH: i32 = 127;

/// 앞 장 하나를 가리키는 벡터(1/4 화소).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Motion {
    pub(crate) vector: [i16; 2],
    pub(crate) reference: u8,
}

/// 밝기 보상: 값 = 화소 · (64 + `scale`) / 64 + `add` 밝기 단계.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Weight {
    pub(crate) scale: i8,
    pub(crate) add: i8,
}

/// 매크로블록의 조각 하나(예측 하나). 자리는 매크로블록 안 화소다.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Leaf {
    pub(crate) x: u8,
    pub(crate) y: u8,
    /// 화면내 방식: 0 = 평평, 1 = 가로, 2 = 세로, 3 = 최소제곱 평면
    pub(crate) direction: u8,
    pub(crate) motions: [Motion; 2],
    /// 여기부터는 매크로블록의 값이다: 조각 한 변의 로그(5 · 4 · 3)
    pub(crate) size_log2: u8,
    pub(crate) skipped: bool,
    pub(crate) intra: bool,
    /// 예측의 수(1 · 2)
    pub(crate) predictions: u8,
    pub(crate) weight: Option<Weight>,
    /// 밝기 변환 한 변의 로그(2 ..= 조각 한 변의 로그)
    pub(crate) transform_log2: u8,
    /// 색 잔차(반 해상도) 변환 한 변의 로그(2 ..= 조각 한 변의 로그 − 1)
    pub(crate) chroma_log2: u8,
}

impl Leaf {
    pub(crate) const fn at(x: usize, y: usize, size_log2: usize) -> Leaf {
        Leaf {
            x: x as u8,
            y: y as u8,
            direction: 0,
            motions: [Motion { vector: [0; 2], reference: 0 }; 2],
            size_log2: size_log2 as u8,
            skipped: false,
            intra: false,
            predictions: 1,
            weight: None,
            transform_log2: size_log2 as u8,
            chroma_log2: size_log2 as u8 - 1,
        }
    }

    pub(crate) const SKIPPED: Leaf = Leaf { skipped: true, ..Leaf::at(0, 0, BLOCK_LOG2) };

    #[inline(always)]
    pub(crate) const fn size(&self) -> usize {
        1 << self.size_log2
    }

    /// 조각 번호: 0 = 하나, 1 = 넷, 2 = 열여섯.
    #[inline(always)]
    pub(crate) const fn number(&self) -> usize {
        BLOCK_LOG2 - self.size_log2 as usize
    }
}

/// 이웃이 다음 조각의 문맥 · 예측에 남기는 것(8×8 마다). 번호의 자취(`*_path`)는 "나무 맨 위의 1 + 번호"이고 0 = 그 번호가 없었다.
#[derive(Clone, Copy, Default)]
struct Beside {
    /// 첫 · 둘째 벡터(하나뿐이면 둘 다 그것, 없으면 0)
    vectors: [[i16; 2]; 2],
    size_path: u8,
    skipped: bool,
    intra: bool,
    two: bool,
    weighted: bool,
    reference_path: u8,
    transform_path: u8,
    direction_path: u8,
}

/// 매크로블록 한 변을 따라 놓인 이웃들.
#[derive(Clone, Copy, Default)]
pub(crate) struct Edge {
    beside: [Beside; BLOCK / 8],
    /// 변환 블록의 등급: 밝기 4 화소마다, 색 8 화소(반 해상도 4 화소)마다
    luma: [Grades; BLOCK / 4],
    chroma: [[Grades; BLOCK / 8]; 2],
}

/// 매크로블록 하나를 부호화할 때의 이웃. 조각을 하나 마칠 때마다 덮어쓰므로, 끝나면 `left` 는 오른쪽 변, `above` 는 아래 변이다.
#[derive(Clone, Copy, Default)]
pub(crate) struct Surroundings {
    pub(crate) left: Edge,
    pub(crate) above: Edge,
    /// 오른쪽 위 매크로블록의 첫 칸
    above_right: Beside,
    /// 방금 지난 조각의 위 칸 가운데 맨 오른쪽 것 — 다음 조각의 왼쪽 위다
    corner: Beside,
    /// 장의 맨 윗줄 매크로블록인가
    at_top: bool,
}

impl Surroundings {
    /// `above_right` = 오른쪽 위 매크로블록의 아래 변(장 밖이면 `None`), `at_top` = 장의 맨 윗줄인가.
    pub(crate) fn new(left: Edge, above: Edge, above_right: Option<&Edge>, at_top: bool) -> Surroundings {
        Surroundings { left, above, above_right: above_right.map_or(Beside::default(), |edge| edge.beside[0]), corner: Beside::default(), at_top }
    }

    /// 이 층이 그리지 않는 자리를 지나간다.
    pub(crate) fn leave_out(&mut self, x: usize, y: usize, size: usize) {
        self.pass(x / 8, y / 8, size / 8, Beside::default());
        self.clear_grades(x, y, size);
    }

    /// 부호기: 색 변환 블록의 등급만 `from` 의 것으로 바꾼다.
    pub(crate) fn take_chroma(&mut self, from: &Surroundings) {
        (self.left.chroma, self.above.chroma) = (from.left.chroma, from.above.chroma);
    }

    pub(crate) fn clear_grades(&mut self, x: usize, y: usize, size: usize) {
        self.left.luma[y / 4..(y + size) / 4].fill(Grades::default());
        self.above.luma[x / 4..(x + size) / 4].fill(Grades::default());
        for plane in 0..2 {
            self.left.chroma[plane][y / 8..(y + size) / 8].fill(Grades::default());
            self.above.chroma[plane][x / 8..(x + size) / 8].fill(Grades::default());
        }
    }

    #[inline(always)]
    fn put(&mut self, leaf: &Leaf, beside: Beside) {
        self.pass(leaf.x as usize / 8, leaf.y as usize / 8, leaf.size() / 8, beside);
    }

    #[inline(always)]
    fn pass(&mut self, x: usize, y: usize, cells: usize, beside: Beside) {
        self.corner = self.above.beside[x + cells - 1];
        self.left.beside[y..y + cells].fill(beside);
        self.above.beside[x..x + cells].fill(beside);
    }

    /// 부호기의 어림: 조각이 이 벡터로 정해졌다고 치고 다음 조각의 예측값을 본다.
    #[inline(always)]
    pub(crate) fn suppose(&mut self, leaf: &Leaf, vector: [i16; 2]) {
        self.put(leaf, Beside { vectors: [vector; 2], size_path: path_of(2, leaf.number() as u32), ..Beside::default() });
    }

    /// `which` 번째 벡터 차의 기준값: 왼쪽 · 위 · 오른쪽 위 이웃의 벡터 그대로의 성분마다 중앙값. 벡터가 없는 이웃(장 밖 · 이 층이 그리지 않는 자리 · 화면내)은 0 이고,
    /// 위의 둘이 장 밖인 맨 윗줄에서는 그 둘을 왼쪽의 값으로 둔 뒤 중앙값을 셈한다(H.263, 1996 의 6.1.1 그대로다). 매크로블록 안 아랫줄의 오른쪽 끝 조각은 오른쪽 위가
    /// 아직 없어 왼쪽 위를 본다(같은 표준의 부속 F). 이웃이 어느 앞 장을 가리키는지는 보지 않는다.
    #[inline(always)]
    pub(crate) fn predicted_vector(&self, leaf: &Leaf, which: usize) -> [i16; 2] {
        self.median_vector(leaf, which, self.at_top && leaf.y == 0)
    }

    #[inline(always)]
    fn median_vector(&self, leaf: &Leaf, which: usize, above_is_left: bool) -> [i16; 2] {
        let (x, y, cells) = (leaf.x as usize / 8, leaf.y as usize / 8, leaf.size() / 8);
        let left = self.left.beside[y].vectors[which];
        let [above, right] = if above_is_left {
            [left; 2]
        } else {
            [&self.above.beside[x], self.above.beside.get(x + cells).unwrap_or(if y == 0 { &self.above_right } else { &self.corner })].map(|beside| beside.vectors[which])
        };
        std::array::from_fn(|c| left[c].max(above[c]).min(left[c].min(above[c]).max(right[c])))
    }

    /// 조각의 바로 위 한 줄 · 바로 왼쪽 한 줄이 모두 이 층이 이번 장에 그린 화소인가.
    #[inline(always)]
    pub(crate) fn are_drawn(&self, leaf: &Leaf) -> [bool; 2] {
        let (x, y, cells) = (leaf.x as usize / 8, leaf.y as usize / 8, leaf.size() / 8);
        [self.above.beside[x..x + cells].iter().all(|b| b.size_path > 0), self.left.beside[y..y + cells].iter().all(|b| b.size_path > 0)]
    }

    #[inline(always)]
    fn grades(&mut self, plane: usize) -> (&mut [Grades], &mut [Grades]) {
        if plane == 0 {
            (&mut self.left.luma, &mut self.above.luma)
        } else {
            (&mut self.left.chroma[plane - 1], &mut self.above.chroma[plane - 1])
        }
    }
}

/// 왼쪽 · 위의 (예, 아니오) 쌍.
const PAIR: usize = 4;
#[inline(always)]
fn pair(left: bool, above: bool) -> usize {
    left as usize + 2 * above as usize
}

/// 번호 나무 마디 하나의 문맥: 왼쪽 · 위의 번호마다 (이 마디를 지나지 않았다 · 0 쪽으로 갔다 · 1 쪽으로 갔다).
const PATHS: usize = 9;

/// 깊이가 고정된 이진 나무의 번호 하나.
#[inline(always)]
fn code_number<C: BinaryCoder>(coder: &mut C, nodes: &mut [[AdaptiveBit; PATHS]], depth: u32, number: u32, left_path: u8, above_path: u8) -> u32 {
    let mut node = 1u32;
    for level in (0..depth).rev() {
        let turn = |path: u8| if path as u32 >> (level + 1) == node { 1 + (path >> level & 1) as usize } else { 0 };
        let context = turn(left_path) * 3 + turn(above_path);
        node = node << 1 | coder.code_adaptive(&mut nodes[node as usize - 1][context], number >> level & 1 == 1) as u32;
    }
    node - (1 << depth)
}

#[inline(always)]
fn path_of(depth: u32, number: u32) -> u8 {
    (1 << depth | number) as u8
}

const SIGNED_CATEGORIES: usize = 16;

/// 0 을 가운데로 하는 정수가 0 이 아닐 때의 확률: 부호, 크기의 등급과 그 아래 첫 비트.
#[derive(Clone)]
struct SignedModel {
    sign: [AdaptiveBit; 1],
    category: [AdaptiveBit; SIGNED_CATEGORIES],
    mantissa: [AdaptiveBit; SIGNED_CATEGORIES + 1],
}

impl SignedModel {
    const UNTRAINED: SignedModel = SignedModel {
        sign: [AdaptiveBit::EVEN; 1],
        category: [AdaptiveBit::EVEN; SIGNED_CATEGORIES],
        mantissa: [AdaptiveBit::EVEN; SIGNED_CATEGORIES + 1],
    };

    /// `zero` = [0 인가?] 의 확률.
    #[inline]
    fn code<C: BinaryCoder>(&mut self, coder: &mut C, zero: &mut AdaptiveBit, value: i32, reach: i32) -> Result<i32, Corrupt> {
        if coder.code_adaptive(zero, value == 0) {
            return Ok(0);
        }
        let negative = coder.code_adaptive(&mut self.sign[0], value < 0);
        // 0 까지 한 벌인 지수 골롬 0차: 크기 + 1 의 등급은 여기서 늘 1 이상이다 — [0 인가?] 가 단항의 첫 비트다
        let most = 31 - (reach as u32 + 1).leading_zeros();
        let magnitude = code_nonzero_category(coder, &mut self.category, &mut self.mantissa, value.unsigned_abs() + 1, most) as i32 - 1;
        if magnitude > reach {
            return Err(Corrupt("a coded number is out of range"));
        }
        Ok(if negative { -magnitude } else { magnitude })
    }

    fn tables_mut(&mut self) -> [&mut [AdaptiveBit]; 3] {
        [&mut self.sign, &mut self.category, &mut self.mantissa]
    }
}

/// 매크로블록 · 조각 머리의 적응 상태.
#[derive(Clone)]
pub(crate) struct LeafModel {
    /// 앞 장이 있나 × 일부만 그리나
    skipped: [[AdaptiveBit; PAIR]; 4],
    intra: [[AdaptiveBit; PAIR]; 4],
    /// (앞 장이 있나 × 일부만 그리나) × 마디
    size: [[AdaptiveBit; PATHS]; 4 * 3],
    /// 조각 크기
    two: [[AdaptiveBit; PAIR]; 3],
    weighted: [[AdaptiveBit; PAIR]; 1],
    /// 밝기 보상의 배율 · 더하기가 [0 인가?]
    unweighted: [AdaptiveBit; 2],
    /// (화면내 × 조각 크기) × 마디
    transform: [[AdaptiveBit; PATHS]; 6 * 3],
    /// 조각 크기 × 마디. 이웃은 보지 않는다
    chroma_transform: [[AdaptiveBit; PATHS]; 3 * 3],
    /// 첫 · 둘째 벡터 × 마디
    reference: [[AdaptiveBit; PATHS]; 2 * 3],
    /// 벡터 차의 [0 인가?]: (첫 · 둘째 벡터 × 성분) × 조각 번호
    still: [[AdaptiveBit; PAIR]; 4 * 3],
    direction: [[AdaptiveBit; PATHS]; 3],
    /// (첫 · 둘째 벡터) × 성분
    difference: [SignedModel; 4],
    scale: SignedModel,
    add: SignedModel,
}

impl LeafModel {
    pub(crate) fn untrained() -> LeafModel {
        let even = AdaptiveBit::EVEN;
        LeafModel {
            skipped: [[even; PAIR]; 4],
            intra: [[even; PAIR]; 4],
            size: [[even; PATHS]; 4 * 3],
            two: [[even; PAIR]; 3],
            weighted: [[even; PAIR]; 1],
            unweighted: [even; 2],
            transform: [[even; PATHS]; 6 * 3],
            chroma_transform: [[even; PATHS]; 3 * 3],
            reference: [[even; PATHS]; 2 * 3],
            still: [[even; PAIR]; 4 * 3],
            direction: [[even; PATHS]; 3],
            difference: [SignedModel::UNTRAINED; 4],
            scale: SignedModel::UNTRAINED,
            add: SignedModel::UNTRAINED,
        }
    }

    /// 적응 비트 표 전부, 초기 표의 차례로.
    pub(crate) fn tables_mut(&mut self) -> Vec<&mut [AdaptiveBit]> {
        let mut tables = vec![
            self.skipped.as_flattened_mut(),
            self.intra.as_flattened_mut(),
            self.size.as_flattened_mut(),
            self.two.as_flattened_mut(),
            self.weighted.as_flattened_mut(),
            &mut self.unweighted,
            self.transform.as_flattened_mut(),
            self.chroma_transform.as_flattened_mut(),
            self.reference.as_flattened_mut(),
            self.direction.as_flattened_mut(),
            self.still.as_flattened_mut(),
        ];
        for signed in self.difference.iter_mut().chain([&mut self.scale, &mut self.add]) {
            tables.extend(signed.tables_mut());
        }
        tables
    }

    /// 매크로블록의 머리. 부호기는 첫 조각에 채워진 값을 싣고, 복호기는 그 값을 채운다. `references` = 쓸 수 있는 앞 장의 수, `whole` = 네 칸을 다 그린다.
    #[inline(always)]
    pub(crate) fn code_block<C: BinaryCoder>(&mut self, coder: &mut C, references: u8, around: &mut Surroundings, cells: u8, leaf: &mut Leaf) -> Result<(), Corrupt> {
        let (left, above, whole) = (around.left.beside[0], around.above.beside[0], cells == ALL_CELLS);
        // 두 비트는 어느 매크로블록에나 있다 — 앞 장이 없거나 일부만 그려도 빼지 않는다. 있을 수 없는 값은 망가진 흐름이다
        let (has_past, row) = (references > 0, (references > 0) as usize * 2 + !whole as usize);
        leaf.skipped = coder.code_adaptive(&mut self.skipped[row][pair(left.skipped, above.skipped)], leaf.skipped);
        if leaf.skipped {
            if !has_past || !whole {
                return Err(Corrupt("a block that cannot be skipped is skipped"));
            }
            *leaf = Leaf::SKIPPED;
            // 건너뛴 매크로블록에서는 벡터가 없는 이웃이 맨 윗줄에서도 0 이다(H.26L 의 건너뜀, 2002)
            leaf.motions[0].vector = around.median_vector(leaf, 0, false);
            let now = Beside { vectors: [leaf.motions[0].vector; 2], skipped: true, size_path: path_of(2, 0), reference_path: path_of(2, 0), transform_path: path_of(2, 3), ..Beside::default() };
            around.put(leaf, now);
            return Ok(());
        }
        leaf.intra = coder.code_adaptive(&mut self.intra[row][pair(left.intra, above.intra)], leaf.intra);
        if leaf.intra {
            leaf.direction = code_number(coder, &mut self.direction, 2, leaf.direction as u32, left.direction_path, above.direction_path) as u8;
        } else if !has_past {
            return Err(Corrupt("a block moves without an earlier frame"));
        }
        let number = code_number(coder, &mut self.size[3 * row..3 * row + 3], 2, leaf.number() as u32, left.size_path, above.size_path);
        if number > 2 || number == 0 && !whole {
            return Err(Corrupt("a block cannot be cut that way"));
        }
        leaf.size_log2 = (BLOCK_LOG2 as u32 - number) as u8;
        if !leaf.intra {
            leaf.predictions = coder.code_adaptive(&mut self.two[number as usize][pair(left.two, above.two)], leaf.predictions == 2) as u8 + 1;
            let weighted = coder.code_adaptive(&mut self.weighted[0][pair(left.weighted, above.weighted)], leaf.weight.is_some());
            leaf.weight = if weighted {
                let weight = leaf.weight.unwrap_or_default();
                let [scale_is_zero, add_is_zero] = &mut self.unweighted;
                let scale = self.scale.code(coder, scale_is_zero, weight.scale as i32, WEIGHT_SCALE_REACH)? as i8;
                let add = self.add.code(coder, add_is_zero, weight.add as i32, WEIGHT_ADD_REACH)? as i8;
                Some(Weight { scale, add })
            } else {
                None
            };
        }
        Ok(())
    }

    /// 조각의 변환 번호 둘: 밝기, 반 해상도 색 잔차(한 변 = 4 << 번호).
    #[inline(always)]
    fn code_transform<C: BinaryCoder>(&mut self, coder: &mut C, left: &Beside, above: &Beside, leaf: &mut Leaf) -> Result<(), Corrupt> {
        let row = (leaf.intra as usize * 3 + leaf.number()) * 3;
        leaf.transform_log2 = code_number(coder, &mut self.transform[row..row + 3], 2, leaf.transform_log2 as u32 - 2, left.transform_path, above.transform_path) as u8 + 2;
        let row = leaf.number() * 3;
        leaf.chroma_log2 = code_number(coder, &mut self.chroma_transform[row..row + 3], 2, leaf.chroma_log2 as u32 - 2, 0, 0) as u8 + 2;
        if leaf.transform_log2 > leaf.size_log2 || leaf.chroma_log2 >= leaf.size_log2 {
            return Err(Corrupt("a transform is larger than its prediction"));
        }
        Ok(())
    }

    /// 조각의 머리(건너뛰지 않은 매크로블록). 매크로블록의 값은 이미 들어 있다.
    #[inline(always)]
    pub(crate) fn code_leaf<C: BinaryCoder>(&mut self, coder: &mut C, references: u8, around: &mut Surroundings, leaf: &mut Leaf) -> Result<(), Corrupt> {
        let (left, above) = (around.left.beside[leaf.y as usize / 8], around.above.beside[leaf.x as usize / 8]);
        let mut now = Beside {
            size_path: path_of(2, leaf.number() as u32),
            intra: leaf.intra,
            two: leaf.predictions == 2,
            weighted: leaf.weight.is_some(),
            ..Beside::default()
        };
        if leaf.intra {
            now.direction_path = path_of(2, leaf.direction as u32);
            self.code_transform(coder, &left, &above, leaf)?;
            now.transform_path = path_of(2, leaf.transform_log2 as u32 - 2);
            around.put(leaf, now);
            return Ok(());
        }
        let number = leaf.number();
        for k in 0..leaf.predictions as usize {
            let place = *leaf;
            let motion = &mut leaf.motions[k];
            if references > 1 {
                motion.reference = code_number(coder, &mut self.reference[k * 3..k * 3 + 3], 2, motion.reference as u32, left.reference_path, above.reference_path) as u8;
                if motion.reference >= references {
                    return Err(Corrupt("a reference number is out of range"));
                }
            } else {
                motion.reference = 0;
            }
            let from = around.predicted_vector(&place, k);
            for c in 0..2 {
                let wanted = motion.vector[c] as i32 - from[c] as i32;
                let still = &mut self.still[3 * (2 * k + c) + number][pair(left.skipped, above.skipped)];
                let value = from[c] as i32 + self.difference[2 * k + c].code(coder, still, wanted, 2 * VECTOR_COMPONENT_MAX)?;
                if value.abs() > VECTOR_COMPONENT_MAX {
                    return Err(Corrupt("a vector is out of range"));
                }
                motion.vector[c] = value as i16;
            }
            if k == 0 {
                (now.vectors, now.reference_path) = ([motion.vector; 2], path_of(2, motion.reference as u32));
            } else {
                now.vectors[1] = motion.vector;
            }
        }
        self.code_transform(coder, &left, &above, leaf)?;
        now.transform_path = path_of(2, leaf.transform_log2 as u32 - 2);
        around.put(leaf, now);
        Ok(())
    }
}

/// 변환층의 적응 상태 전부.
#[derive(Clone)]
pub(crate) struct LargeBlockModel {
    pub(crate) leaf: LeafModel,
    pub(crate) coefficients: CoefficientModel,
}

impl LargeBlockModel {
    pub(crate) fn untrained() -> LargeBlockModel {
        LargeBlockModel { leaf: LeafModel::untrained(), coefficients: CoefficientModel::untrained() }
    }

    pub(crate) fn tables_mut(&mut self) -> Vec<&mut [AdaptiveBit]> {
        let mut tables = self.leaf.tables_mut();
        tables.extend(self.coefficients.tables_mut());
        tables
    }

    /// 초기화 장의 확률.
    pub(crate) fn initial() -> LargeBlockModel {
        let mut model = LargeBlockModel::untrained();
        load_initial_probabilities(INITIAL_PROBABILITIES, INITIAL_OBSERVATIONS, &mut model.tables_mut());
        model
    }
}

/// 매크로블록의 내용을 주고받는 곳: 부호기는 정해 둔 조각과 수준값을 차례로 내고, 복호기는 읽은 것으로 그림을 만든다.
pub(crate) trait BlockContent {
    type Levels: BlockLevels;
    /// 다음 매크로블록으로 간다. (x, y) 는 장 안의 왼쪽 위 화소다.
    fn begin_block(&mut self, x: usize, y: usize);
    /// 부호기: 다음 조각(매크로블록의 값도 여기서 읽는다). 복호기에는 묻지 않는다.
    fn upcoming(&self) -> Leaf;
    /// 화면내 매크로블록의 머리를 다 실었거나 읽었다. 복호기는 여기서 매크로블록 전체를 한 번에 예측한다. `neighbours` = 바로 위 한 줄 · 바로 왼쪽 한 줄이 이 층의 화소인가.
    fn begin_intra(&mut self, block: &Leaf, cells: u8, neighbours: [bool; 2]);
    /// 머리를 다 실었거나 읽은 조각. 복호기는 여기서 화면간 조각을 예측한다.
    fn begin_leaf(&mut self, leaf: &Leaf) -> Result<(), Corrupt>;
    /// 부호기: 이 평면의 다음 변환 블록에 0 아닌 계수가 있나. 부를 때마다 다음 블록으로 간다.
    fn next_is_filled(&mut self, plane: usize) -> bool;
    fn levels(&mut self, plane: usize, size_log2: usize) -> &mut Self::Levels;
    /// 0 아닌 계수가 있는 변환 블록을 마쳤다. (x, y) 는 매크로블록 안 자리(그 평면의 화소 — 색은 반 해상도)다.
    fn finish_block(&mut self, plane: usize, x: usize, y: usize, size_log2: usize);
}

/// 매크로블록 안의 자리가 이 층이 그리는 칸인가.
#[inline(always)]
pub(crate) const fn is_drawn(cells: u8, x: usize, y: usize) -> bool {
    cells >> (y / CELL * 2 + x / CELL) & 1 == 1
}

/// 장의 매크로블록 전부를 줄 차례로. `cells` 는 매크로블록마다 이 층이 그리는 칸들이고 한 줄이 `across` 개다.
/// 모두 건너뛴 장은 만들지 않는다 — 읽다가 만나면 망가진 흐름이다.
pub(crate) fn code_frame_blocks<C: BinaryCoder, T: BlockContent>(coder: &mut C, model: &mut LargeBlockModel, references: u8, across: usize, cells: &[u8], content: &mut T) -> Result<(), Corrupt> {
    let mut bottoms = vec![Edge::default(); across];
    let mut changed = false;
    for (by, row) in cells.chunks_exact(across).enumerate() {
        let mut left = Edge::default();
        for (bx, &cells) in row.iter().enumerate() {
            content.begin_block(bx * BLOCK, by * BLOCK);
            let mut around = Surroundings::new(left, bottoms[bx], bottoms.get(bx + 1), by == 0);
            changed |= code_block(coder, model, references, &mut around, cells, content)?;
            (left, bottoms[bx]) = (around.left, around.above);
        }
    }
    changed.then_some(()).ok_or(Corrupt("the frame changes nothing"))
}

/// 매크로블록 하나. `cells` = 이 층이 그리는 16×16 칸들. 건너뛰지 않고 실었으면 `true` 다.
fn code_block<C: BinaryCoder, T: BlockContent>(
    coder: &mut C,
    model: &mut LargeBlockModel,
    references: u8,
    around: &mut Surroundings,
    cells: u8,
    content: &mut T,
) -> Result<bool, Corrupt> {
    if cells == 0 {
        around.leave_out(0, 0, BLOCK);
        return Ok(false);
    }
    let mut block = if C::ENCODES { content.upcoming() } else { Leaf::at(0, 0, BLOCK_LOG2) };
    model.leaf.code_block(coder, references, around, cells, &mut block)?;
    if block.skipped {
        around.clear_grades(0, 0, BLOCK);
        content.begin_leaf(&block)?;
        return Ok(false);
    }
    if block.intra {
        content.begin_intra(&block, cells, around.are_drawn(&Leaf::at(0, 0, BLOCK_LOG2)));
    }
    let size = block.size();
    for y in (0..BLOCK).step_by(size) {
        for x in (0..BLOCK).step_by(size) {
            if !is_drawn(cells, x, y) {
                around.leave_out(x, y, size);
                continue;
            }
            let mut leaf = if C::ENCODES { content.upcoming() } else { Leaf { x: x as u8, y: y as u8, ..block } };
            debug_assert!((leaf.x as usize, leaf.y as usize, leaf.size_log2) == (x, y, block.size_log2), "the encoder lists leaves in another order than the syntax");
            model.leaf.code_leaf(coder, references, around, &mut leaf)?;
            content.begin_leaf(&leaf)?;
            for plane in 0..3 {
                code_plane(coder, &mut model.coefficients, around, &leaf, plane, content)?;
            }
        }
    }
    Ok(true)
}

/// 조각 하나의 한 평면: 변환 블록마다 [0 아닌 계수?] 와 계수.
#[inline(always)]
pub(crate) fn code_plane<C: BinaryCoder, T: BlockContent>(coder: &mut C, model: &mut CoefficientModel, around: &mut Surroundings, leaf: &Leaf, plane: usize, content: &mut T) -> Result<(), Corrupt> {
    // 색 잔차는 반 해상도다
    let halved = (plane > 0) as usize;
    let transform = if plane == 0 { leaf.transform_log2 } else { leaf.chroma_log2 } as usize;
    let (first_x, first_y, span) = (leaf.x as usize >> halved, leaf.y as usize >> halved, leaf.size() >> halved);
    for y in (first_y..first_y + span).step_by(1 << transform) {
        for x in (first_x..first_x + span).step_by(1 << transform) {
            let units = (1usize << transform) / 4;
            let (left, above) = around.grades(plane);
            let (left, above) = (&mut left[y / 4..y / 4 + units], &mut above[x / 4..x / 4 + units]);
            let filled = model.filled(plane, transform, leaf.intra, left[0], above[0]);
            let grades = if coder.code_adaptive(filled, C::ENCODES && content.next_is_filled(plane)) {
                let grades = code_coefficient_block(coder, model, plane, transform, left[0], above[0], content.levels(plane, transform))?;
                content.finish_block(plane, x, y, transform);
                grades
            } else {
                Grades::default()
            };
            left.fill(grades);
            above.fill(grades);
        }
    }
    Ok(())
}
