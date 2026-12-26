//! 구조층 — 16x16 MB 마다 방식(묶음 · 변환)을 먼저 쓰고, 묶음 MB 는 8x8 블록마다 그대로 · 단색 채우기 · 복사(직전 화면 · 같은 화면의
//! 이미 그린 곳 · 타일 기억) · 무손실 화소를, 변환 MB 는 8x8 블록마다 "앞 장 그대로 둔다" 한 비트를 쓴다(나머지는 변환층이 그린다).
//! 이 파일은 비트열 문법 · 복원 · 복호기 · 문법의 비트 값 추정이다. 제안(탐색)은 `structure_search`, 방식 결정은 `difference` 가 한다.
//!
//! - 벡터는 LZMA 식 직전 벡터 넷(rep, MTF) 재사용 아니면 명시 오프셋이다. 이웃 블록 벡터를 물려받지 않는다.
//!   큰 블록 프로필은 목록 없이 바로 앞에 실은 벡터와 같은지만 묻고, 부호 있는 수는 크기를 실은 뒤 부호를 따로 싣는다(`plain_vectors`).
//! - 직전 화면 복사와 문맥 벡터는 앞선 장도 가리킨다(나이 0 = 직전 화면 ~ `HISTORY_AGES` - 1). 나이는 벡터마다 명시한다 — 장기 기억
//!   움직임 보상 예측(T. Wiegand · X. Zhang · B. Girod, "Long-term memory motion-compensated prediction", IEEE TCSVT 1999)과 같은 뜻이다.
//!   몇 장 걸러 같은 그림이 되돌아오는 곳(소수 화소씩 흐르는 차트는 세 장마다 정수 화소로 맞는다 · 깜빡임)이 직전 화면에는 없다.
//! - 같은 화면 복사는 래스터 순서로 이미 디코드된 블록만 가리킨다.
//! - 타일 기억은 고정 격자 64x64 타일 4,096칸. 칸 번호 = 넣은 횟수 % 칸 수(선입선출)이고 양쪽이 같은 순서로 넣는다.
//!   넣는 것은 그 타일이 바뀌기 **전** 모습(복원 화면)이다.

use std::sync::Mutex;

use crate::binary_range_coder::{bit_cost_in_256ths, AdaptiveBit, BinaryCoder, RangeDecoder};
use crate::ScreenCodecProfile;

pub(crate) const TILE_EDGE: usize = 64;
pub(crate) const TILE_PIXELS: usize = TILE_EDGE * TILE_EDGE;
/// 타일 기억 64MB — `gsc1` 에 못 박은 크기다(바꾸면 판 이름이 바뀐다).
pub(crate) const TILE_MEMORY_SLOTS: usize = (64 << 20) / (TILE_PIXELS * 4);
/// "통째로 그대로" 한 비트로 묶는 단위(블록 8x8 = 64화소). 타일과 같은 격자라 타일 넣기 문법이 이 비트를 문맥으로 쓴다.
pub(crate) const SUPERBLOCK_BLOCKS: usize = TILE_EDGE / 8;

/// 직전 화면과 그 앞 장들 — 복사 · 문맥 벡터가 가리킬 수 있는 장 수. 디코더 메모리가 장마다 4B/화소 는다.
pub(crate) const HISTORY_AGES: usize = 4;

/// src: 0 = `age` 장 앞의 화면(0 = 직전 화면, 블록 자리에서 dx, dy), 1 = 같은 화면(상대), 2 + s = 타일 기억 칸 s(타일 안 좌표 = 블록의 x % 64 + dx, y % 64 + dy).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct CopyVector {
    pub(crate) source: u32,
    /// src 0 일 때만 쓴다(다른 소스는 0)
    pub(crate) age: u32,
    pub(crate) dx: i32,
    pub(crate) dy: i32,
}

/// 무손실 화소층의 문맥 벡터: 그 MB 의 화소는 `age` 장 앞의 화면을 (x + dx, y + dy) 에서 읽는다.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct ContextVector {
    pub(crate) age: u32,
    pub(crate) dx: i32,
    pub(crate) dy: i32,
}

impl ContextVector {
    pub(crate) const STILL: ContextVector = ContextVector { age: 0, dx: 0, dy: 0 };
}

pub(crate) const SOURCE_PREVIOUS: u32 = 0;
pub(crate) const SOURCE_SAME_FRAME: u32 = 1;
pub(crate) const SOURCE_TILE_MEMORY: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BlockOp {
    Skip,
    Fill(u32),
    Copy(CopyVector),
    Code,
}

#[derive(Clone, Debug)]
pub(crate) struct StructureFrame {
    /// 타일마다 "바뀌기 전 모습을 타일 기억에 넣는다"
    pub(crate) push_tile: Vec<bool>,
    /// 8x8 블록마다. `Code` 는 묶음 MB 에서는 무손실 화소층, 변환 MB 에서는 변환층이 그리는 블록이다
    pub(crate) ops: Vec<BlockOp>,
    /// 16x16 MB 마다 "변환 MB" — 그 안의 블록은 `Skip`(앞 장 그대로) 아니면 `Code`(변환층이 그린다)뿐이다
    pub(crate) transform_macroblocks: Vec<bool>,
    /// 16x16 MB 마다 무손실 화소층의 문맥 벡터. 무손실 화소 블록이 있는 묶음 MB 만 쓰고, 나머지는 `STILL`
    pub(crate) context_vectors: Vec<ContextVector>,
}

#[derive(Clone, Copy)]
pub(crate) struct StructureGeometry {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) blocks_wide: usize,
    pub(crate) blocks_high: usize,
}

impl StructureGeometry {
    pub(crate) fn new(width: usize, height: usize) -> StructureGeometry {
        StructureGeometry { width, height, blocks_wide: width / 8, blocks_high: height / 8 }
    }
    pub(crate) fn tiles_wide(&self) -> usize {
        self.width.div_ceil(TILE_EDGE)
    }
    pub(crate) fn tiles_high(&self) -> usize {
        self.height.div_ceil(TILE_EDGE)
    }
    pub(crate) fn macroblocks_wide(&self) -> usize {
        self.blocks_wide.div_ceil(2)
    }
    pub(crate) fn macroblocks_high(&self) -> usize {
        self.blocks_high.div_ceil(2)
    }
    /// MB 안의 8x8 블록 번호(왼쪽 위 · 오른쪽 위 · 왼쪽 아래 · 오른쪽 아래 순, 그림 밖은 빠진다).
    pub(crate) fn macroblock_blocks(&self, mb: usize) -> impl Iterator<Item = usize> {
        let (blocks_wide, blocks_high) = (self.blocks_wide, self.blocks_high);
        let (mx, my) = (mb % self.macroblocks_wide(), mb / self.macroblocks_wide());
        (0..4).filter_map(move |i| {
            let (bx, by) = (mx * 2 + (i & 1), my * 2 + (i >> 1));
            (bx < blocks_wide && by < blocks_high).then_some(by * blocks_wide + bx)
        })
    }
    pub(crate) fn macroblock_of(&self, block: usize) -> usize {
        (block / self.blocks_wide / 2) * self.macroblocks_wide() + (block % self.blocks_wide) / 2
    }
    pub(crate) fn empty_frame(&self) -> Result<StructureFrame, String> {
        Ok(StructureFrame {
            push_tile: crate::try_filled_vec(self.tiles_wide() * self.tiles_high(), false, "structure tile flags")?,
            ops: crate::try_filled_vec(self.blocks_wide * self.blocks_high, BlockOp::Skip, "structure block commands")?,
            transform_macroblocks: crate::try_filled_vec(self.macroblocks_wide() * self.macroblocks_high(), false, "structure macroblock modes")?,
            context_vectors: crate::try_filled_vec(self.macroblocks_wide() * self.macroblocks_high(), ContextVector::STILL, "structure context vectors")?,
        })
    }

    /// 문맥 벡터 `v` 로 MB 의 화소(그림 안 몫)와 그 바로 윗줄(무손실 층이 런 문맥으로 읽는다)을 옮긴 곳이 직전 화면 안에 드는가.
    pub(crate) fn context_vector_fits(&self, mb: usize, v: ContextVector) -> bool {
        if (v.dx, v.dy) == (0, 0) {
            return true;
        }
        let (mx, my) = (mb % self.macroblocks_wide(), mb / self.macroblocks_wide());
        let (x0, y0) = (mx as i64 * 16, my as i64 * 16);
        let (x1, y1) = ((x0 + 16).min(self.width as i64), (y0 + 16).min(self.height as i64));
        let top = if y0 > 0 { y0 - 1 } else { y0 };
        let (dx, dy) = (v.dx as i64, v.dy as i64);
        x0 + dx >= 0 && x1 + dx <= self.width as i64 && top + dy >= 0 && y1 + dy <= self.height as i64
    }
}

/// 블록 종류 문맥 — 왼쪽 · 위 블록의 종류(가장자리 밖은 따로 하나). 변환 MB 의 블록은 무손실 화소(`Code`)와 같은 종류로 본다.
const BLOCK_CLASSES: usize = 5;
const BLOCK_CLASS_OUTSIDE: usize = 4;
pub(crate) const BLOCK_OP_CONTEXTS: usize = BLOCK_CLASSES * BLOCK_CLASSES;
/// MB 방식 문맥 — 왼쪽 · 위 MB 가 {모두 그대로인 묶음, 다른 묶음, 변환, 그림 밖 · 통째로 그대로인 64x64 묶음}.
const MACROBLOCK_CLASSES: usize = 4;
const MACROBLOCK_CLASS_UNCHANGED: usize = 0;
const MACROBLOCK_CLASS_BUNDLE: usize = 1;
const MACROBLOCK_CLASS_TRANSFORM: usize = 2;
const MACROBLOCK_CLASS_OUTSIDE: usize = 3;
const GAMMA_GROUPS: usize = 9;
const GAMMA_GROUP: usize = 64;
/// 큰 블록 프로필이 묶음마다 더 두는 나무의 칸: 길이가 `GAMMA_TREE_LENGTH_MOST` 이하인 수의 아래 비트는 앞 비트마다 확률이 따로다.
const GAMMA_TREE_LENGTH_MOST: u32 = 11;
const GAMMA_TREE: usize = 1 << GAMMA_TREE_LENGTH_MOST;
const GAMMA_PREFIX_LIMIT: u32 = 24;

/// 문법의 적응 상태. 장이 넘어가도 이어진다.
#[derive(Clone)]
pub(crate) struct StructureModel {
    superblock_skip: [AdaptiveBit; 4],
    macroblock_transform: [AdaptiveBit; MACROBLOCK_CLASSES * MACROBLOCK_CLASSES],
    /// MB 안 자리 넷 x 앞 블록을 남겼나
    keep_block: [AdaptiveBit; 8],
    skip: [AdaptiveBit; BLOCK_CLASSES * BLOCK_CLASSES],
    copy: [AdaptiveBit; BLOCK_CLASSES * BLOCK_CLASSES],
    fill: [AdaptiveBit; BLOCK_CLASSES * BLOCK_CLASSES],
    repeat_vector: [AdaptiveBit; 4],
    repeat_color: [AdaptiveBit; 4],
    color_bits: Vec<AdaptiveBit>,
    source_kind: [AdaptiveBit; 2],
    /// 나이(절단 단항): 복사 벡터 · 문맥 벡터 따로
    copy_age: [AdaptiveBit; HISTORY_AGES - 1],
    context_age: [AdaptiveBit; HISTORY_AGES - 1],
    /// 지수 골롬 묶음 아홉: 0 = 타일 칸 차이, 1 · 2 = 직전 화면 dx · dy, 3 · 4 = 같은 화면, 5 · 6 = 타일 기억, 7 · 8 = 문맥 벡터
    gamma: Vec<AdaptiveBit>,
    push_tile: AdaptiveBit,
    context_vector_moved: AdaptiveBit,
    repeat_context_vector: [AdaptiveBit; 4],
    recent_context_vectors: [ContextVector; 4],
    recent_context_vector_count: usize,
    pub(crate) recent_vectors: [CopyVector; 4],
    pub(crate) recent_vector_count: usize,
    recent_colors: [u32; 4],
    recent_color_count: usize,
    pub(crate) last_tile_slot: u32,
    pub(crate) tile_pushes: usize,
    /// 큰 블록 프로필: 벡터는 바로 앞에 실은 하나만 기억하고, 부호 있는 수는 크기와 부호를 따로 싣는다
    plain_vectors: bool,
}

impl StructureModel {
    pub(crate) fn new(profile: ScreenCodecProfile) -> StructureModel {
        StructureModel {
            plain_vectors: profile == ScreenCodecProfile::LargeBlock,
            superblock_skip: [AdaptiveBit::EVEN; 4],
            macroblock_transform: [AdaptiveBit::EVEN; MACROBLOCK_CLASSES * MACROBLOCK_CLASSES],
            keep_block: [AdaptiveBit::EVEN; 8],
            skip: [AdaptiveBit::EVEN; BLOCK_CLASSES * BLOCK_CLASSES],
            copy: [AdaptiveBit::EVEN; BLOCK_CLASSES * BLOCK_CLASSES],
            fill: [AdaptiveBit::EVEN; BLOCK_CLASSES * BLOCK_CLASSES],
            repeat_vector: [AdaptiveBit::EVEN; 4],
            repeat_color: [AdaptiveBit::EVEN; 4],
            color_bits: vec![AdaptiveBit::EVEN; 3 * 256],
            source_kind: [AdaptiveBit::EVEN; 2],
            copy_age: [AdaptiveBit::EVEN; HISTORY_AGES - 1],
            context_age: [AdaptiveBit::EVEN; HISTORY_AGES - 1],
            gamma: vec![AdaptiveBit::EVEN; GAMMA_GROUPS * if profile == ScreenCodecProfile::LargeBlock { GAMMA_GROUP + GAMMA_TREE } else { GAMMA_GROUP }],
            push_tile: AdaptiveBit::EVEN,
            context_vector_moved: AdaptiveBit::EVEN,
            repeat_context_vector: [AdaptiveBit::EVEN; 4],
            recent_context_vectors: [ContextVector::STILL; 4],
            recent_context_vector_count: 0,
            recent_vectors: [CopyVector::default(); 4],
            recent_vector_count: 0,
            recent_colors: [0; 4],
            recent_color_count: 0,
            last_tile_slot: 0,
            tile_pushes: 0,
        }
    }

    fn gamma_group_at(&self, group: usize) -> std::ops::Range<usize> {
        let kept = self.gamma.len() / GAMMA_GROUPS;
        group * kept..(group + 1) * kept
    }

    pub(crate) fn filled_tile_slots(&self) -> usize {
        self.tile_pushes.min(TILE_MEMORY_SLOTS)
    }

    /// 다시 쓸 수 있는 직전 벡터의 상한.
    pub(crate) fn recent_vectors_kept(&self) -> usize {
        if self.plain_vectors { 1 } else { self.recent_vectors.len() }
    }

    fn keep_vector(&mut self, v: CopyVector) {
        if self.plain_vectors {
            self.recent_vector_count = 0;
        }
        move_to_front(&mut self.recent_vectors, &mut self.recent_vector_count, v);
    }

    fn keep_context_vector(&mut self, v: ContextVector) {
        if self.plain_vectors {
            self.recent_context_vector_count = 0;
        }
        move_to_front(&mut self.recent_context_vectors, &mut self.recent_context_vector_count, v);
    }
}

/// 맨 앞으로 옮기기(move-to-front). 없던 값이면 맨 뒤를 밀어낸다.
pub(crate) fn move_to_front<T: Copy + PartialEq>(list: &mut [T; 4], count: &mut usize, value: T) {
    let at = list[..*count].iter().position(|&x| x == value).unwrap_or_else(|| {
        if *count < 4 {
            *count += 1;
        }
        *count - 1
    });
    for j in (1..=at).rev() {
        list[j] = list[j - 1];
    }
    list[0] = value;
}

#[inline(always)]
pub(crate) fn zigzag(d: i32) -> u32 {
    ((d << 1) ^ (d >> 31)) as u32
}

#[inline(always)]
fn unzigzag(z: u32) -> i32 {
    (z >> 1) as i32 ^ -((z & 1) as i32)
}

/// 지수 골롬에서 길이가 `length` 인 수의 아래 비트 `i` 를 싣는 문맥 칸. 나무가 있는 묶음은 지금까지 실은 앞 비트(`prefix`, 맨 앞 1 포함)마다 칸이 다르다 —
/// 자주 나오는 거리는 몇 비트면 된다(정수마다 앞서 푼 비트를 문맥으로 쓰는 것은 ITU-T T.88, 2000, 부속서 A).
#[inline(always)]
fn low_bit_slot(group_len: usize, length: u32, prefix: u32, i: u32) -> usize {
    if group_len > GAMMA_GROUP && length <= GAMMA_TREE_LENGTH_MOST { GAMMA_GROUP + (1 << (length - 1)) + prefix as usize } else { 32 + i as usize }
}

/// 부호기 쪽 실패(표현 못 하는 값)는 버그다. 복호기 쪽 실패는 손상된 입력이다.
struct StructureCoder<'a, C: BinaryCoder> {
    coder: &'a mut C,
    corrupt: bool,
}

impl<C: BinaryCoder> StructureCoder<'_, C> {
    #[inline(always)]
    fn bit(&mut self, model: &mut AdaptiveBit, bit: bool) -> bool {
        self.coder.code_adaptive(model, bit)
    }

    fn fail(&mut self) {
        assert!(!C::ENCODES, "structure encoder produced a value the syntax cannot carry");
        self.corrupt = true;
    }

    /// 지수 골롬(Elias γ, 1975): 길이를 단항(문맥 [1..24)), 길이 아래 비트를 `low_bit_slot` 의 문맥으로.
    fn gamma(&mut self, group: &mut [AdaptiveBit], v: u32) -> u32 {
        let length = 32 - v.wrapping_add(1).leading_zeros();
        let mut m = 1u32;
        loop {
            if m >= GAMMA_PREFIX_LIMIT {
                self.fail();
                return 0;
            }
            if self.bit(&mut group[m as usize], m == length) {
                break;
            }
            m += 1;
        }
        let mut x = 1u32;
        for i in (0..m - 1).rev() {
            let slot = low_bit_slot(group.len(), m, x, i);
            let bit = self.bit(&mut group[slot], (v.wrapping_add(1) >> i) & 1 == 1);
            x = x << 1 | bit as u32;
        }
        x - 1
    }

    /// 부호 있는 수: 크기와 부호를 한 수로 엮거나(`zigzag`), 크기를 실은 뒤 0 이 아니면 부호 한 비트(묶음의 0 번 칸)를 따로 싣는다.
    fn signed(&mut self, model: &mut StructureModel, group: usize, v: i32) -> i32 {
        let group = model.gamma_group_at(group);
        let models = &mut model.gamma[group];
        if !model.plain_vectors {
            return unzigzag(self.gamma(models, zigzag(v)));
        }
        // 묶음이 싣는 크기는 2^23 보다 작다
        let size = self.gamma(models, v.unsigned_abs()) as i32;
        if size != 0 && self.bit(&mut models[0], v < 0) { -size } else { size }
    }

    /// 나이: 절단 단항(0 이 가장 흔하다). 디코더가 읽는 값은 늘 `HISTORY_AGES` 보다 작다.
    fn age(&mut self, models: &mut [AdaptiveBit; HISTORY_AGES - 1], want: u32) -> u32 {
        let mut age = 0;
        while (age as usize) < HISTORY_AGES - 1 && self.bit(&mut models[age as usize], want > age) {
            age += 1;
        }
        age
    }

    fn vector(&mut self, model: &mut StructureModel, want: CopyVector) -> CopyVector {
        for i in 0..model.recent_vector_count {
            if self.bit(&mut model.repeat_vector[i], want == model.recent_vectors[i]) {
                let v = model.recent_vectors[i];
                model.keep_vector(v);
                return v;
            }
        }
        let source = if self.bit(&mut model.source_kind[0], want.source == SOURCE_PREVIOUS) {
            SOURCE_PREVIOUS
        } else if self.bit(&mut model.source_kind[1], want.source == SOURCE_SAME_FRAME) {
            SOURCE_SAME_FRAME
        } else {
            let delta = want.source.wrapping_sub(SOURCE_TILE_MEMORY) as i32 - model.last_tile_slot as i32;
            let slot = model.last_tile_slot as i64 + self.signed(model, 0, delta) as i64;
            if slot < 0 || slot as usize >= model.filled_tile_slots() {
                self.fail();
                return CopyVector::default();
            }
            model.last_tile_slot = slot as u32;
            SOURCE_TILE_MEMORY + slot as u32
        };
        let age = if source == SOURCE_PREVIOUS { self.age(&mut model.copy_age, want.age) } else { 0 };
        let group = match source {
            SOURCE_PREVIOUS => 1,
            SOURCE_SAME_FRAME => 3,
            _ => 5,
        };
        let dx = self.signed(model, group, want.dx);
        let dy = self.signed(model, group + 1, want.dy);
        let v = CopyVector { source, age, dx, dy };
        model.keep_vector(v);
        v
    }

    /// 문맥 벡터: `STILL` 인가, 아니면 직전 문맥 벡터 넷(MTF, `STILL` 은 넣지 않는다) 가운데 하나인가, 아니면 새 나이 · dx · dy.
    fn context_vector(&mut self, model: &mut StructureModel, want: ContextVector) -> ContextVector {
        if !self.bit(&mut model.context_vector_moved, want != ContextVector::STILL) {
            return ContextVector::STILL;
        }
        for i in 0..model.recent_context_vector_count {
            if self.bit(&mut model.repeat_context_vector[i], want == model.recent_context_vectors[i]) {
                let v = model.recent_context_vectors[i];
                model.keep_context_vector(v);
                return v;
            }
        }
        let age = self.age(&mut model.context_age, want.age);
        let dx = self.signed(model, 7, want.dx);
        let dy = self.signed(model, 8, want.dy);
        let v = ContextVector { age, dx, dy };
        if v != ContextVector::STILL {
            model.keep_context_vector(v);
        }
        v
    }

    fn color(&mut self, model: &mut StructureModel, want: u32) -> u32 {
        for i in 0..model.recent_color_count {
            if self.bit(&mut model.repeat_color[i], want == model.recent_colors[i]) {
                let v = model.recent_colors[i];
                move_to_front(&mut model.recent_colors, &mut model.recent_color_count, v);
                return v;
            }
        }
        let mut v = 0u32;
        for channel in 0..3 {
            let byte = want >> (8 * channel) & 255;
            let mut node = 1usize;
            for b in (0..8).rev() {
                let bit = self.bit(&mut model.color_bits[channel * 256 + node], byte >> b & 1 == 1);
                node = node * 2 + bit as usize;
            }
            v |= ((node - 256) as u32) << (8 * channel);
        }
        move_to_front(&mut model.recent_colors, &mut model.recent_color_count, v);
        v
    }
}

pub(crate) fn block_class(op: &BlockOp) -> usize {
    match op {
        BlockOp::Skip => 0,
        BlockOp::Fill(_) => 1,
        BlockOp::Copy(_) => 2,
        BlockOp::Code => 3,
    }
}

/// 블록 명령의 문맥 번호(왼쪽 · 위 블록 종류). `classes` 는 블록마다 `block_class`, 아직 안 정한 블록은 읽지 않는다.
pub(crate) fn block_op_context(classes: &[u8], blocks_wide: usize, k: usize) -> usize {
    let left = if k % blocks_wide > 0 { classes[k - 1] as usize } else { BLOCK_CLASS_OUTSIDE };
    let above = if k >= blocks_wide { classes[k - blocks_wide] as usize } else { BLOCK_CLASS_OUTSIDE };
    left * BLOCK_CLASSES + above
}

pub(crate) fn macroblock_mode_context(classes: &[u8], macroblocks_wide: usize, mb: usize) -> usize {
    let left = if mb % macroblocks_wide > 0 { classes[mb - 1] as usize } else { MACROBLOCK_CLASS_OUTSIDE };
    let above = if mb >= macroblocks_wide { classes[mb - macroblocks_wide] as usize } else { MACROBLOCK_CLASS_OUTSIDE };
    left * MACROBLOCK_CLASSES + above
}

/// 장 하나의 문법: [64x64 묶음마다 "통째로 그대로"] [타일마다 "타일 기억에 넣기"] [MB(래스터)마다: 방식 — 변환층이 있는 장만 —
/// 그리고 묶음이면 8x8 블록 명령 넷(그 가운데 무손실 화소가 있으면 이어서 문맥 벡터 하나), 변환이면 "앞 장 그대로 둔다" 비트 넷].
/// MB 안 블록은 왼쪽 위 · 오른쪽 위 · 왼쪽 아래 · 오른쪽 아래 순이다.
/// 부호기는 `frame` 을 읽어 쓰고, 복호기는 읽은 값으로 `frame` 을 채운다. 반환 = 복호기가 손상을 만났나.
pub(crate) fn code_structure_frame<C: BinaryCoder>(
    coder: &mut C,
    model: &mut StructureModel,
    geometry: &StructureGeometry,
    frame: &mut StructureFrame,
) -> bool {
    let mut syntax = StructureCoder { coder, corrupt: false };
    let (blocks_wide, blocks_high) = (geometry.blocks_wide, geometry.blocks_high);
    let (superblocks_wide, superblocks_high) = (blocks_wide.div_ceil(SUPERBLOCK_BLOCKS), blocks_high.div_ceil(SUPERBLOCK_BLOCKS));
    let mut superblock_skipped = vec![false; superblocks_wide * superblocks_high];
    for sy in 0..superblocks_high {
        for sx in 0..superblocks_wide {
            let all_skip = (sy * SUPERBLOCK_BLOCKS..((sy + 1) * SUPERBLOCK_BLOCKS).min(blocks_high)).all(|by| {
                (sx * SUPERBLOCK_BLOCKS..((sx + 1) * SUPERBLOCK_BLOCKS).min(blocks_wide)).all(|bx| frame.ops[by * blocks_wide + bx] == BlockOp::Skip)
            });
            let context = (sx > 0 && superblock_skipped[sy * superblocks_wide + sx - 1]) as usize
                + 2 * (sy > 0 && superblock_skipped[(sy - 1) * superblocks_wide + sx]) as usize;
            superblock_skipped[sy * superblocks_wide + sx] = syntax.bit(&mut model.superblock_skip[context], all_skip);
        }
    }
    // 타일과 묶음은 같은 64x64 격자다 — 통째로 그대로인 타일은 넣을 까닭이 없어 비트를 쓰지 않는다
    for (tile, &skipped) in superblock_skipped.iter().enumerate() {
        debug_assert!(!(C::ENCODES && skipped && frame.push_tile[tile]), "a tile push inside an unchanged superblock");
        frame.push_tile[tile] = !skipped && syntax.bit(&mut model.push_tile, frame.push_tile[tile]);
        if frame.push_tile[tile] {
            model.tile_pushes += 1;
        }
    }
    let macroblocks_wide = geometry.macroblocks_wide();
    let mut classes = vec![0u8; blocks_wide * blocks_high];
    let mut macroblock_classes = vec![0u8; frame.transform_macroblocks.len()];
    for mb in 0..frame.transform_macroblocks.len() {
        if syntax.corrupt {
            return true;
        }
        let (mx, my) = (mb % macroblocks_wide, mb / macroblocks_wide);
        if superblock_skipped[(my * 2 / SUPERBLOCK_BLOCKS) * superblocks_wide + mx * 2 / SUPERBLOCK_BLOCKS] {
            for k in geometry.macroblock_blocks(mb) {
                frame.ops[k] = BlockOp::Skip;
            }
            frame.transform_macroblocks[mb] = false;
            frame.context_vectors[mb] = ContextVector::STILL;
            macroblock_classes[mb] = MACROBLOCK_CLASS_OUTSIDE as u8;
            continue;
        }
        debug_assert!(!(C::ENCODES && frame.context_vectors[mb] != ContextVector::STILL && frame.transform_macroblocks[mb]), "a context vector on a transform macroblock");
        let context = macroblock_mode_context(&macroblock_classes, macroblocks_wide, mb);
        let transform = syntax.bit(&mut model.macroblock_transform[context], frame.transform_macroblocks[mb]);
        frame.transform_macroblocks[mb] = transform;
        frame.context_vectors[mb] = if transform { ContextVector::STILL } else { frame.context_vectors[mb] };
        if transform {
            code_keep_bits(&mut syntax, model, geometry, frame, mb);
            for k in geometry.macroblock_blocks(mb) {
                classes[k] = block_class(&BlockOp::Code) as u8;
            }
            macroblock_classes[mb] = MACROBLOCK_CLASS_TRANSFORM as u8;
            continue;
        }
        let mut unchanged = true;
        let mut has_exact_pixels = false;
        for k in geometry.macroblock_blocks(mb) {
            let context = block_op_context(&classes, blocks_wide, k);
            let decoded = code_block_op(&mut syntax, model, context, frame.ops[k]);
            unchanged &= decoded == BlockOp::Skip;
            has_exact_pixels |= decoded == BlockOp::Code;
            classes[k] = block_class(&decoded) as u8;
            frame.ops[k] = decoded;
        }
        if has_exact_pixels {
            let v = syntax.context_vector(model, frame.context_vectors[mb]);
            if !geometry.context_vector_fits(mb, v) {
                syntax.fail();
            }
            frame.context_vectors[mb] = v;
        } else {
            debug_assert!(!(C::ENCODES && frame.context_vectors[mb] != ContextVector::STILL), "a context vector on a macroblock without exact pixels");
            frame.context_vectors[mb] = ContextVector::STILL;
        }
        macroblock_classes[mb] = if unchanged { MACROBLOCK_CLASS_UNCHANGED } else { MACROBLOCK_CLASS_BUNDLE } as u8;
    }
    syntax.corrupt
}

fn code_block_op<C: BinaryCoder>(syntax: &mut StructureCoder<'_, C>, model: &mut StructureModel, context: usize, op: BlockOp) -> BlockOp {
    if syntax.bit(&mut model.skip[context], op == BlockOp::Skip) {
        BlockOp::Skip
    } else if syntax.bit(&mut model.copy[context], matches!(op, BlockOp::Copy(_))) {
        let want = if let BlockOp::Copy(v) = op { v } else { CopyVector::default() };
        BlockOp::Copy(syntax.vector(model, want))
    } else if syntax.bit(&mut model.fill[context], matches!(op, BlockOp::Fill(_))) {
        let want = if let BlockOp::Fill(color) = op { color } else { 0 };
        BlockOp::Fill(syntax.color(model, want))
    } else {
        BlockOp::Code
    }
}

/// 쓰지 않고 적응만 한다 — 부호기가 장 안의 결정을 쓰는 차례대로 따라가며 모델을 실제 부호기와 같게 옮긴다.
struct LearningOnlyCoder;

impl BinaryCoder for LearningOnlyCoder {
    const ENCODES: bool = true;

    fn code(&mut self, _probability_of_one: u32, bit: bool) -> bool {
        bit
    }

    fn code_bits(&mut self, value: u32, _count: u32) -> u32 {
        value
    }

    fn code_adaptive(&mut self, model: &mut AdaptiveBit, bit: bool) -> bool {
        model.learn(bit);
        bit
    }
}

/// 변환 MB 의 블록마다 "앞 장 그대로 둔다"(`Skip`) 아니면 변환층이 그린다(`Code`). 앞 블록이 모두 남았으면 마지막 블록은 그린다(쓰지 않는다) —
/// 하나도 그리지 않는 변환 MB 는 없다.
fn code_keep_bits<C: BinaryCoder>(syntax: &mut StructureCoder<'_, C>, model: &mut StructureModel, geometry: &StructureGeometry, frame: &mut StructureFrame, mb: usize) {
    let blocks: Vec<usize> = geometry.macroblock_blocks(mb).collect();
    debug_assert!(!(C::ENCODES && blocks.iter().all(|&k| frame.ops[k] == BlockOp::Skip)), "a transform macroblock that draws nothing");
    let mut kept_so_far = true;
    let mut previous_kept = false;
    for (i, &k) in blocks.iter().enumerate() {
        let keep = if i + 1 == blocks.len() && kept_so_far {
            false
        } else {
            syntax.bit(&mut model.keep_block[i * 2 + previous_kept as usize], frame.ops[k] == BlockOp::Skip)
        };
        kept_so_far &= keep;
        previous_kept = keep;
        frame.ops[k] = if keep { BlockOp::Skip } else { BlockOp::Code };
    }
}

/// 부호기 판단용: 문법의 비트 값(1/256 비트)을 지금 적응 확률로 센다. 장 안에서 배우는 것은 부른 쪽이 `learn_block_op` 로 따라간다.
impl StructureModel {
    /// 블록 명령 종류 플래그들: 그대로 아님 · 복사냐 · 채우기냐(`op` 의 값은 보지 않는다).
    pub(crate) fn op_flag_bits(&self, context: usize, op: &BlockOp) -> u32 {
        let skip = bit_cost_in_256ths(self.skip[context].probability_of_one(), *op == BlockOp::Skip);
        if *op == BlockOp::Skip {
            return skip;
        }
        let copy = bit_cost_in_256ths(self.copy[context].probability_of_one(), matches!(op, BlockOp::Copy(_)));
        if matches!(op, BlockOp::Copy(_)) {
            return skip + copy;
        }
        skip + copy + bit_cost_in_256ths(self.fill[context].probability_of_one(), matches!(op, BlockOp::Fill(_)))
    }

    /// 직전 벡터 목록의 `index` 번째로 복사할 때의 벡터 비트.
    pub(crate) fn repeat_vector_bits(&self, index: usize) -> u32 {
        (0..=index).map(|i| bit_cost_in_256ths(self.repeat_vector[i].probability_of_one(), i == index)).sum()
    }

    /// 직전 벡터 `recent_count` 개에 없는 새 벡터의 비트.
    pub(crate) fn new_vector_bits(&self, v: CopyVector, recent_count: usize) -> u32 {
        let mut bits: u32 = (0..recent_count).map(|i| bit_cost_in_256ths(self.repeat_vector[i].probability_of_one(), false)).sum();
        bits += bit_cost_in_256ths(self.source_kind[0].probability_of_one(), v.source == SOURCE_PREVIOUS);
        let group = if v.source == SOURCE_PREVIOUS {
            bits += Self::age_bits(&self.copy_age, v.age);
            1
        } else {
            bits += bit_cost_in_256ths(self.source_kind[1].probability_of_one(), v.source == SOURCE_SAME_FRAME);
            if v.source == SOURCE_SAME_FRAME {
                3
            } else {
                let delta = v.source.wrapping_sub(SOURCE_TILE_MEMORY) as i32 - self.last_tile_slot as i32;
                bits += self.signed_bits(0, delta);
                5
            }
        };
        bits + self.signed_bits(group, v.dx) + self.signed_bits(group + 1, v.dy)
    }

    fn age_bits(models: &[AdaptiveBit; HISTORY_AGES - 1], age: u32) -> u32 {
        (0..(age as usize + 1).min(HISTORY_AGES - 1)).map(|i| bit_cost_in_256ths(models[i].probability_of_one(), age as usize > i)).sum()
    }

    fn signed_bits(&self, group: usize, v: i32) -> u32 {
        if !self.plain_vectors {
            return self.gamma_bits(group, zigzag(v));
        }
        let sign = if v == 0 { 0 } else { bit_cost_in_256ths(self.gamma[self.gamma_group_at(group)][0].probability_of_one(), v < 0) };
        self.gamma_bits(group, v.unsigned_abs()) + sign
    }

    fn gamma_bits(&self, group: usize, v: u32) -> u32 {
        let models = &self.gamma[self.gamma_group_at(group)];
        let value = v.saturating_add(1);
        let length = 32 - value.leading_zeros();
        let mut bits = 0;
        for m in 1..length.min(GAMMA_PREFIX_LIMIT) {
            bits += bit_cost_in_256ths(models[m as usize].probability_of_one(), false);
        }
        bits += bit_cost_in_256ths(models[length.min(GAMMA_PREFIX_LIMIT - 1) as usize].probability_of_one(), true);
        for i in 0..length.saturating_sub(1) {
            bits += bit_cost_in_256ths(models[low_bit_slot(models.len(), length, value >> (i + 1), i)].probability_of_one(), (value >> i) & 1 == 1);
        }
        bits
    }

    /// 문맥 벡터 비트(장 시작 확률 — 장 안의 MTF 변화는 따라가지 않는다).
    pub(crate) fn context_vector_bits(&self, v: ContextVector) -> u32 {
        let mut bits = bit_cost_in_256ths(self.context_vector_moved.probability_of_one(), v != ContextVector::STILL);
        if v == ContextVector::STILL {
            return bits;
        }
        for i in 0..self.recent_context_vector_count {
            let hit = self.recent_context_vectors[i] == v;
            bits += bit_cost_in_256ths(self.repeat_context_vector[i].probability_of_one(), hit);
            if hit {
                return bits;
            }
        }
        bits + Self::age_bits(&self.context_age, v.age) + self.signed_bits(7, v.dx) + self.signed_bits(8, v.dy)
    }

    /// 직전 색 넷(MTF).
    pub(crate) fn recent_colors(&self) -> &[u32] {
        &self.recent_colors[..self.recent_color_count]
    }

    /// 블록 명령 하나를 쓴 것처럼 확률 · 직전 벡터 · 직전 색을 옮긴다(비트는 내지 않는다).
    pub(crate) fn learn_block_op(&mut self, context: usize, op: BlockOp) {
        let mut coder = LearningOnlyCoder;
        let mut syntax = StructureCoder { coder: &mut coder, corrupt: false };
        code_block_op(&mut syntax, self, context, op);
    }

    /// 채우기 색: 직전 색 목록 `recent` 에 있으면 그 자리까지, 없으면 색 나무.
    pub(crate) fn color_bits(&self, recent: &[u32], color: u32) -> u32 {
        let mut bits = 0;
        for (i, &seen) in recent.iter().enumerate() {
            let hit = seen == color;
            bits += bit_cost_in_256ths(self.repeat_color[i].probability_of_one(), hit);
            if hit {
                return bits;
            }
        }
        for channel in 0..3 {
            let byte = color >> (8 * channel) & 255;
            let mut node = 1usize;
            for b in (0..8).rev() {
                let bit = byte >> b & 1 == 1;
                bits += bit_cost_in_256ths(self.color_bits[channel * 256 + node].probability_of_one(), bit);
                node = node * 2 + bit as usize;
            }
        }
        bits
    }

    /// MB 방식 비트. 이웃 MB 의 방식은 아직 모르므로 왼쪽 · 위가 다 묶음이라고 본다.
    pub(crate) fn macroblock_mode_bits(&self, transform: bool) -> u32 {
        let context = MACROBLOCK_CLASS_BUNDLE * MACROBLOCK_CLASSES + MACROBLOCK_CLASS_BUNDLE;
        bit_cost_in_256ths(self.macroblock_transform[context].probability_of_one(), transform)
    }

    /// 변환 MB 의 "남긴다" 비트들(`keep` 은 MB 안 블록 순서대로).
    pub(crate) fn keep_bits(&self, keep: &[bool]) -> u32 {
        let (mut bits, mut kept_so_far, mut previous_kept) = (0, true, false);
        for (i, &k) in keep.iter().enumerate() {
            if !(i + 1 == keep.len() && kept_so_far) {
                bits += bit_cost_in_256ths(self.keep_block[i * 2 + previous_kept as usize].probability_of_one(), k);
            }
            kept_so_far &= k;
            previous_kept = k;
        }
        bits
    }
}

/// 한 번에 잡는 칸 수(4MB). 칸마다 따로 잡으면 칸마다 힙 할당 · 0 채우기를 따로 해 타일을 많이 넣는 장(슬라이드 넘김)이 몇 ms 늦다.
const TILE_SLOTS_PER_CHUNK: usize = 256;

/// 타일 기억 칸들. 실제로 넣은 칸만큼만(4MB 단위로) 잡는다 — 한 덩어리로 늘리면 늘 때마다 앞의 수십 MB 를 옮기고
/// (장 하나가 그만큼 늦는다), 용량이 두 배씩 커져 64MB 상한을 넘겨 잡는다.
pub(crate) struct TileMemory {
    chunks: Vec<Vec<u32>>,
    filled_slots: usize,
    pushes: usize,
}

impl TileMemory {
    pub(crate) fn new() -> TileMemory {
        TileMemory { chunks: Vec::new(), filled_slots: 0, pushes: 0 }
    }

    /// 다음에 넣을 칸(선입선출). 처음 쓰는 칸이면 이때 잡는다 — 칸 수가 상한이라 입력이 키우지 못한다.
    /// 디코더(WASM)는 이 할당이 장 도중에 일어나므로 못 잡으면 `Err` 로 그 장을 거절한다.
    pub(crate) fn claim_next_slot(&mut self) -> Result<usize, String> {
        let slot = self.pushes % TILE_MEMORY_SLOTS;
        if slot == self.filled_slots && slot % TILE_SLOTS_PER_CHUNK == 0 {
            self.chunks.push(crate::try_filled_vec(TILE_SLOTS_PER_CHUNK.min(TILE_MEMORY_SLOTS - slot) * TILE_PIXELS, 0, "tile memory")?);
        }
        if slot == self.filled_slots {
            self.filled_slots += 1;
        }
        self.pushes += 1;
        Ok(slot)
    }

    pub(crate) fn filled_slots(&self) -> usize {
        self.filled_slots
    }

    pub(crate) fn slot(&self, slot: usize) -> &[u32] {
        &self.chunks[slot / TILE_SLOTS_PER_CHUNK][slot % TILE_SLOTS_PER_CHUNK * TILE_PIXELS..][..TILE_PIXELS]
    }

    /// 칸마다 따로 빌려준다(칸 번호 순) — 여러 칸을 동시에 채울 때 쓴다.
    fn slots_mut(&mut self) -> impl Iterator<Item = &mut [u32]> {
        self.chunks.iter_mut().flat_map(|chunk| chunk.chunks_exact_mut(TILE_PIXELS))
    }
}

/// 뷰어가 가진 그림 쪽 상태: 장 시작 때의 캔버스 사본(직전 화면 복사용) · 그 앞 장들 · 타일 기억(복원 화면). 인코더도 똑같이 든다.
pub(crate) struct StructureReconstruction {
    geometry: StructureGeometry,
    /// 장 시작 때의 캔버스. 장 안에서 캔버스가 바뀌는 곳은 "그대로" 가 아닌 블록뿐이라(화소층 · 변환층도 그 블록만 고친다) 그 블록만 따라 고친다
    previous: Vec<u32>,
    /// 나이 1 .. `HISTORY_AGES` - 1 의 화면(`older[0]` = 두 장 전)
    older: Vec<Vec<u32>>,
    /// 블록마다 지난 장에서 "그대로" 가 아니었나
    blocks_touched_last_frame: Vec<bool>,
    /// 블록마다 마지막으로 "그대로" 가 아니었던 장 번호 — 화면 사본을 새 장으로 맞출 때 옮길 블록을 고른다
    block_touched_at: Vec<u32>,
    /// 블록 줄마다 그 줄의 가장 늦은 `block_touched_at` — 오래 그대로인 줄은 블록을 훑지 않고 건너뛴다(글자 치기 장의 복호 시간)
    row_touched_at: Vec<u32>,
    /// 이번 장 번호. 사본들이 처음엔 모두 0(빈 캔버스)이라 `HISTORY_AGES` 에서 시작한다 — 그 앞 장들도 빈 캔버스로 친다
    frame_number: u32,
    tile_memory: TileMemory,
    /// 이번 장의 같은 화면 복사(대상 시작, 소스 시작) — 화소층이 채운 뒤 래스터 순서로 적용한다
    same_frame_copies: Vec<(usize, usize)>,
}

impl StructureReconstruction {
    pub(crate) fn new(width: usize, height: usize) -> Result<StructureReconstruction, String> {
        Ok(StructureReconstruction {
            geometry: StructureGeometry::new(width, height),
            previous: crate::try_filled_vec(width * height, 0, "structure previous canvas")?,
            older: (1..HISTORY_AGES).map(|_| crate::try_filled_vec(width * height, 0, "structure older canvas")).collect::<Result<_, _>>()?,
            blocks_touched_last_frame: crate::try_filled_vec((width / 8) * (height / 8), false, "structure block flags")?,
            block_touched_at: crate::try_filled_vec((width / 8) * (height / 8), 0, "structure block stamps")?,
            row_touched_at: crate::try_filled_vec(height / 8, 0, "structure row stamps")?,
            frame_number: HISTORY_AGES as u32,
            tile_memory: TileMemory::new(),
            same_frame_copies: Vec::new(),
        })
    }

    #[cfg(test)]
    pub(crate) fn tile_memory_slots(&self) -> usize {
        self.tile_memory.filled_slots()
    }

    /// 마지막 `apply` 직전의 캔버스(직전 화면). 무손실 화소층이 시간 문맥으로 읽는다 — 장마다 캔버스를 한 번 더 베끼지 않으려고 같이 쓴다.
    #[cfg(test)]
    pub(crate) fn previous_canvas(&self) -> &[u32] {
        &self.previous
    }

    /// 나이마다 화면(0 = 직전 화면). `begin_frame` 앞에 부르면 한 장씩 밀린 값이다(인코더의 제안 단계가 그렇게 읽는다).
    pub(crate) fn references(&self) -> [&[u32]; HISTORY_AGES] {
        std::array::from_fn(|age| if age == 0 { &self.previous[..] } else { &self.older[age - 1][..] })
    }

    /// 명령을 캔버스에 적용한다(복호기 — 차례로). `coded_blocks` = 화소층이 채울 8x8 블록(`Code`). `code_is_drawn_unseen` = 화소층이 `Code` 블록의
    /// 앞 모습을 읽지 않고 덮어쓴다.
    ///
    /// 장 시작에 캔버스를 직전 화면으로 베끼는 대신(`begin_frame`) 버퍼째 넘기고, 가장 오래된 사본의 버퍼를 새 캔버스로 받는다. 받은 버퍼에서 낡은 블록 가운데
    /// 이번 장이 곧바로 덮어쓰지 않는 것만 옮긴다 — 온 화면이 바뀌는 영상 장에서는 옮길 것이 거의 없다.
    pub(crate) fn apply(&mut self, frame: &StructureFrame, canvas: &mut Vec<u32>, coded_blocks: &mut Vec<bool>, code_is_drawn_unseen: bool) -> Result<(), String> {
        let last_frame = self.stamp_touched_blocks();
        std::mem::swap(canvas, &mut self.previous);
        if let Some(oldest) = self.older.last_mut() {
            std::mem::swap(canvas, oldest);
            self.older.rotate_right(1);
        }
        let (width, blocks_wide) = (self.geometry.width, self.geometry.blocks_wide);
        let stale_after = last_frame.wrapping_sub(HISTORY_AGES as u32);
        let is_stale = |stamp: u32| stamp.wrapping_sub(stale_after) as i32 > 0;
        for by in (0..frame.ops.len() / blocks_wide).filter(|&by| is_stale(self.row_touched_at[by])) {
            let row = by * blocks_wide..(by + 1) * blocks_wide;
            let kept: Vec<bool> = self.block_touched_at[row.clone()].iter().zip(&frame.ops[row]).map(|(&stamp, op)| {
                is_stale(stamp) && match op {
                    BlockOp::Fill(_) => false,
                    BlockOp::Copy(v) => v.source == SOURCE_SAME_FRAME,
                    BlockOp::Code => !code_is_drawn_unseen,
                    BlockOp::Skip => true,
                }
            }).collect();
            for_each_run(&kept, |bx, run| {
                for at in (0..8).map(|row| (by * 8 + row) * width + bx * 8) {
                    canvas[at..at + run * 8].copy_from_slice(&self.previous[at..][..run * 8]);
                }
            });
        }
        self.apply_by_rows(frame, canvas, coded_blocks, None, &|jobs, work| (0..jobs).for_each(work))
    }

    /// 지난 장이 건드린 블록에 그 장 번호를 적고 장을 하나 넘긴다. 돌려주는 것은 지난 장의 번호다.
    fn stamp_touched_blocks(&mut self) -> u32 {
        let last_frame = self.frame_number;
        self.frame_number = self.frame_number.wrapping_add(1);
        let blocks_wide = self.geometry.blocks_wide;
        for ((stamps, touched), row_stamp) in self.block_touched_at.chunks_mut(blocks_wide).zip(self.blocks_touched_last_frame.chunks(blocks_wide)).zip(&mut self.row_touched_at) {
            if !touched.contains(&true) {
                continue;
            }
            *row_stamp = last_frame;
            for (stamp, _) in stamps.iter_mut().zip(touched).filter(|(_, &t)| t) {
                *stamp = last_frame;
            }
        }
        last_frame
    }

    /// 장 시작: 화면 사본들을 한 장씩 밀고, 직전 화면(`previous_canvas`)을 지금 캔버스로 맞춘다. 가장 오래된 사본을 직전 화면으로
    /// 다시 쓰므로 그 사본 뒤로 바뀐 블록(최근 `HISTORY_AGES` 장에 "그대로" 가 아니었던 블록)만 옮긴다. 인코더는 방식 결정 전에 부른다
    /// (결정이 직전 화면을 문맥으로 읽는다).
    pub(crate) fn begin_frame(&mut self, canvas: &[u32], run_jobs: JobRunner<'_>) {
        let last_frame = self.stamp_touched_blocks();
        rotate_history(&mut self.previous, &mut self.older, &self.block_touched_at, &self.row_touched_at, last_frame, canvas, &self.geometry, run_jobs);
        debug_assert!(self.previous == canvas, "a layer changed the canvas outside the blocks the structure layer touched");
    }

    /// `begin_frame` 뒤에 명령을 적용한다. 블록 줄로 나눠 하며(인코더 — `run_jobs` 는 `EncoderThreads::run`) 줄끼리 쓰는 곳이 겹치지 않는다:
    /// 직전 화면 · 타일 기억 복사는 따로 든 사본에서 읽고, 같은 화면 복사는 `finish` 가 래스터 순서로 한다.
    /// `op_rows` = 블록 줄마다 "그대로" 가 아닌 명령이 있을 수 있나(인코더는 바뀐 블록 줄을 안다). `None` 이면 명령을 훑어 본다.
    pub(crate) fn apply_by_rows(&mut self, frame: &StructureFrame, canvas: &mut [u32], coded_blocks: &mut Vec<bool>, op_rows: Option<&[bool]>, run_jobs: JobRunner<'_>) -> Result<(), String> {
        let StructureGeometry { width, height, blocks_wide, blocks_high } = self.geometry;
        if canvas.len() != width * height || frame.ops.len() != blocks_wide * blocks_high || frame.push_tile.len() != self.geometry.tiles_wide() * self.geometry.tiles_high() {
            return Err("structure: frame and canvas sizes differ".into());
        }
        let row_pixels = width * 8;
        let mut pushes = Vec::new();
        for tile in (0..frame.push_tile.len()).filter(|&tile| frame.push_tile[tile]) {
            pushes.push((tile, self.tile_memory.claim_next_slot()?));
        }
        store_pushed_tiles(&mut self.tile_memory, &pushes, &self.previous, width, height, run_jobs);
        coded_blocks.clear();
        coded_blocks.resize(frame.ops.len(), false);
        let references: [&[u32]; HISTORY_AGES] = std::array::from_fn(|age| if age == 0 { &self.previous[..] } else { &self.older[age - 1][..] });
        let sources = RowSources { geometry: self.geometry, references, tile_memory: &self.tile_memory };
        // 명령이 모두 "그대로" 이고 지난 장에 건드린 블록도 없는 줄은 쓸 것이 없다(부호화 표시는 위에서 비웠고 건드림 표시는 이미 거짓)
        let busy: Vec<bool> = (0..blocks_high)
            .map(|by| {
                let ops = &frame.ops[by * blocks_wide..(by + 1) * blocks_wide];
                let has_ops = op_rows.map_or_else(|| ops.iter().any(|&op| op != BlockOp::Skip), |rows| rows[by]);
                debug_assert!(has_ops || ops.iter().all(|&op| op == BlockOp::Skip), "a structure command outside the rows the encoder named");
                has_ops || self.blocks_touched_last_frame[by * blocks_wide..(by + 1) * blocks_wide].contains(&true)
            })
            .collect();
        let pieces = canvas
            .chunks_mut(row_pixels)
            .zip(coded_blocks.chunks_mut(blocks_wide))
            .zip(self.blocks_touched_last_frame.chunks_mut(blocks_wide))
            .map(|((canvas, coded), touched)| (BlockRowTargets { canvas, coded, touched }, Vec::new(), Ok(())));
        let rows = run_busy_pieces(pieces, |by| busy[by], run_jobs, &|by, (targets, same_frame_copies, result)| {
            *result = sources.apply_block_row(&frame.ops[by * blocks_wide..(by + 1) * blocks_wide], by, targets, same_frame_copies);
        });
        self.same_frame_copies.clear();
        for (_, (_, copies, result)) in rows {
            result?;
            self.same_frame_copies.extend(copies);
        }
        Ok(())
    }

    /// 화소층이 부호화 블록을 채운 뒤 부른다: 같은 화면 복사를 래스터 순서로 적용한다(순차 복호와 같은 결과).
    /// 소스가 앞서 복사한 블록과 겹칠 수 있어(dx = -8 의 줄 잇기 등) 블록마다 차례로 한다 — 묶어 옮기면 고치기 전 화소를 읽는다.
    pub(crate) fn finish(&mut self, canvas: &mut [u32]) {
        let width = self.geometry.width;
        for &(target, source) in &self.same_frame_copies {
            for row in 0..8 {
                // 8화소를 값으로 꺼냈다 넣는다 — copy_within(memmove 호출)보다 몇 배 빠르고, 겹쳐도 읽은 뒤에 쓰므로 결과가 같다
                let pixels: [u32; 8] = canvas[source + row * width..][..8].try_into().unwrap_or_else(|_| unreachable!());
                canvas[target + row * width..][..8].copy_from_slice(&pixels);
            }
        }
        self.same_frame_copies.clear();
    }
}

/// 일을 나눠 맡기는 함수: `run_jobs(n, work)` 가 `work(0)..work(n-1)` 을 모두 마치고 돌아온다(어느 순서로 · 몇 스레드로 하든 같은 결과여야 한다).
pub(crate) type JobRunner<'a> = &'a dyn Fn(usize, &(dyn Fn(usize) + Sync));

/// 조각들(줄 · 조각, 번호 차례) 가운데 `busy` 인 것만 일로 나눠 `work(번호, 조각)` 한다. `busy` 가 거짓인 조각에서 `work` 가 아무것도
/// 하지 않을 때만 쓴다 — 그러면 결과가 모든 조각을 돈 것과 같다. 블록 하나만 바뀐 장에서 줄 수백 개짜리 회차가 거의 빈 일을 나눠 주고
/// 줄마다 잠금을 잡던 것을 없앤다: 고른 조각이 하나 이하면 `run_jobs` 가 회차를 열지 않는다. 돌려주는 것은 고른 조각(번호 차례)이다.
pub(crate) fn run_busy_pieces<T: Send>(pieces: impl Iterator<Item = T>, busy: impl Fn(usize) -> bool, run_jobs: JobRunner<'_>, work: &(dyn Fn(usize, &mut T) + Sync)) -> Vec<(usize, T)> {
    let picked: Vec<(usize, Mutex<T>)> = pieces.enumerate().filter(|(i, _)| busy(*i)).map(|(i, piece)| (i, Mutex::new(piece))).collect();
    run_jobs(picked.len(), &|job| {
        let (i, piece) = &picked[job];
        work(*i, &mut piece.lock().unwrap_or_else(|e| e.into_inner()));
    });
    picked.into_iter().map(|(i, piece)| (i, piece.into_inner().unwrap_or_else(|e| e.into_inner()))).collect()
}

/// 블록 줄 하나가 쓰는 곳 — 캔버스 8행 · 그 줄의 부호화 표시 · 그 줄의 "그대로 아님" 표시.
struct BlockRowTargets<'a> {
    canvas: &'a mut [u32],
    coded: &'a mut [bool],
    touched: &'a mut [bool],
}

/// 블록 줄이 읽기만 하는 것.
struct RowSources<'a> {
    geometry: StructureGeometry,
    references: [&'a [u32]; HISTORY_AGES],
    tile_memory: &'a TileMemory,
}

impl RowSources<'_> {
    fn apply_block_row(&self, ops: &[BlockOp], by: usize, targets: &mut BlockRowTargets<'_>, same_frame_copies: &mut Vec<(usize, usize)>) -> Result<(), String> {
        let StructureGeometry { width, height, blocks_wide, .. } = self.geometry;
        let canvas = &mut *targets.canvas;
        let y = by * 8;
        let mut bx = 0;
        while bx < ops.len() {
            let op = ops[bx];
            let (x, k) = (bx * 8, by * blocks_wide + bx);
            targets.touched[bx] = op != BlockOp::Skip;
            targets.coded[bx] = op == BlockOp::Code;
            let BlockOp::Copy(v) = op else {
                if let BlockOp::Fill(color) = op {
                    for row in 0..8 {
                        canvas[row * width + x..][..8].fill(color);
                    }
                }
                bx += 1;
                continue;
            };
            match v.source {
                SOURCE_PREVIOUS => {
                    // 같은 벡터로 이어지는 블록은 한 번에 옮긴다(스크롤이면 한 줄 통째로) — 소스가 따로 든 사본이라 겹칠 일이 없다
                    let run = 1 + ops[bx + 1..].iter().take_while(|&&next| next == op).count();
                    let (sx, sy) = (x as i64 + v.dx as i64, y as i64 + v.dy as i64);
                    if sx < 0 || sy < 0 || sx as usize + run * 8 > width || sy as usize + 8 > height {
                        return Err(format!("structure: block {k} vector {v:?} points outside the picture"));
                    }
                    let (sx, sy) = (sx as usize, sy as usize);
                    let reference = self.references.get(v.age as usize).ok_or_else(|| format!("structure: block {k} copies from age {}", v.age))?;
                    for row in 0..8 {
                        canvas[row * width + x..][..run * 8].copy_from_slice(&reference[(sy + row) * width + sx..][..run * 8]);
                    }
                    targets.touched[bx..bx + run].fill(true);
                    bx += run;
                    continue;
                }
                SOURCE_SAME_FRAME => {
                    let (sx, sy) = (x as i64 + v.dx as i64, y as i64 + v.dy as i64);
                    if sx < 0 || sy < 0 || sx as usize + 8 > width || sy as usize + 8 > height {
                        return Err(format!("structure: block {k} vector {v:?} points outside the picture"));
                    }
                    let (sx, sy) = (sx as usize, sy as usize);
                    // 소스의 오른쪽 아래 블록이 래스터 순서로 앞서야 한다(이미 그린 곳만)
                    if (sy + 7) / 8 * blocks_wide + (sx + 7) / 8 >= k {
                        return Err(format!("structure: block {k} copies from a block not decoded yet"));
                    }
                    same_frame_copies.push((y * width + x, sy * width + sx));
                }
                source => {
                    let slot = (source - SOURCE_TILE_MEMORY) as usize;
                    if slot >= self.tile_memory.filled_slots() {
                        return Err(format!("structure: block {k} uses tile slot {slot} before it was filled"));
                    }
                    let (ox, oy) = ((x % TILE_EDGE) as i64 + v.dx as i64, (y % TILE_EDGE) as i64 + v.dy as i64);
                    if ox < 0 || oy < 0 || ox as usize + 8 > TILE_EDGE || oy as usize + 8 > TILE_EDGE {
                        return Err(format!("structure: block {k} tile offset {v:?} is outside the tile"));
                    }
                    let tile = &self.tile_memory.slot(slot)[oy as usize * TILE_EDGE + ox as usize..];
                    for row in 0..8 {
                        canvas[row * width + x..][..8].copy_from_slice(&tile[row * TILE_EDGE..][..8]);
                    }
                }
            }
            bx += 1;
        }
        Ok(())
    }
}

/// 화면 사본 고리를 한 장 민다: 가장 오래된 사본을 `current` 로 다시 쓰고(나머지는 나이가 하나씩 는다), `current` 를 `source` 로 맞춘다.
/// 다시 쓰는 사본은 (`last` - `HISTORY_AGES` + 1) 장의 화면이라 그 뒤 장들에 바뀐 블록(`stamps` 가 그 범위)만 옮긴다.
pub(crate) fn rotate_history(current: &mut Vec<u32>, older: &mut [Vec<u32>], stamps: &[u32], row_stamps: &[u32], last: u32, source: &[u32], geometry: &StructureGeometry, run_jobs: JobRunner<'_>) {
    let StructureGeometry { width, blocks_wide, blocks_high, .. } = *geometry;
    let row_pixels = width * 8;
    if let Some(oldest) = older.last_mut() {
        std::mem::swap(current, oldest);
        older.rotate_right(1);
    }
    let stale_after = last.wrapping_sub(HISTORY_AGES as u32);
    run_busy_pieces(current.chunks_mut(row_pixels).take(blocks_high), |by| row_stamps[by].wrapping_sub(stale_after) as i32 > 0, run_jobs, &|by, current| {
        // 한 변이 8192 이하라 블록 줄은 1024 칸을 넘지 않는다
        let mut row_changed = [false; 1024];
        let row_changed = &mut row_changed[..blocks_wide];
        for (flag, &stamp) in row_changed.iter_mut().zip(&stamps[by * blocks_wide..(by + 1) * blocks_wide]) {
            *flag = stamp.wrapping_sub(stale_after) as i32 > 0;
        }
        if !row_changed.contains(&true) {
            return;
        }
        for_each_run(row_changed, |bx, run| {
            for row in 0..8 {
                let at = row * width + bx * 8;
                current[at..at + run * 8].copy_from_slice(&source[by * row_pixels + at..][..run * 8]);
            }
        });
    });
}

/// 줄에서 이어진 참(true) 구간마다 (시작, 길이).
pub(crate) fn for_each_run(flags: &[bool], mut each: impl FnMut(usize, usize)) {
    let mut i = 0;
    while i < flags.len() {
        if !flags[i] {
            i += 1;
            continue;
        }
        let run = flags[i..].iter().take_while(|&&f| f).count();
        each(i, run);
        i += run;
    }
}

/// 이번 장에 넣는 타일(`(타일 번호, 칸)`, 넣은 순서)의 바뀌기 전 모습을 칸에 복사한다. 칸마다 따로라 나눠 한다.
/// 한 장에 칸 수보다 많이 넣으면(8192x8192) 같은 칸을 여러 번 쓴다 — 마지막에 넣은 타일만 남으면 된다.
pub(crate) fn store_pushed_tiles(memory: &mut TileMemory, pushes: &[(usize, usize)], picture: &[u32], width: usize, height: usize, run_jobs: JobRunner<'_>) {
    if pushes.is_empty() {
        return;
    }
    let tiles_wide = width.div_ceil(TILE_EDGE);
    let mut tile_for_slot = vec![usize::MAX; memory.filled_slots()];
    for &(tile, slot) in pushes {
        tile_for_slot[slot] = tile;
    }
    let stores: Vec<Mutex<(usize, &mut [u32])>> =
        memory.slots_mut().zip(&tile_for_slot).filter(|(_, &tile)| tile != usize::MAX).map(|(slot, &tile)| Mutex::new((tile, slot))).collect();
    run_jobs(stores.len(), &|i| {
        let mut guard = stores[i].lock().unwrap_or_else(|e| e.into_inner());
        let (tile, out) = &mut *guard;
        store_tile(picture, width, height, *tile % tiles_wide, *tile / tiles_wide, out);
    });
}

/// 화면 밖(오른쪽 · 아래 가장자리 타일의 남는 곳)은 0 이다. 칸을 다시 쓸 때 앞 타일이 남지 않게 그곳만 지운다 — 통째로 지우고 복사하면 쓰기가 두 번이다.
pub(crate) fn store_tile(picture: &[u32], width: usize, height: usize, tile_x: usize, tile_y: usize, out: &mut [u32]) {
    let (x0, y0) = (tile_x * TILE_EDGE, tile_y * TILE_EDGE);
    let (columns, rows) = (TILE_EDGE.min(width - x0), TILE_EDGE.min(height - y0));
    for row in 0..rows {
        out[row * TILE_EDGE..row * TILE_EDGE + columns].copy_from_slice(&picture[(y0 + row) * width + x0..][..columns]);
        out[row * TILE_EDGE + columns..(row + 1) * TILE_EDGE].fill(0);
    }
    out[rows * TILE_EDGE..].fill(0);
}

pub(crate) struct StructureDecoder {
    geometry: StructureGeometry,
    model: StructureModel,
    frame: StructureFrame,
    pub(crate) reconstruction: StructureReconstruction,
}

impl StructureDecoder {
    pub(crate) fn new(width: usize, height: usize, profile: ScreenCodecProfile) -> Result<StructureDecoder, String> {
        let geometry = StructureGeometry::new(width, height);
        Ok(StructureDecoder { geometry, model: StructureModel::new(profile), frame: geometry.empty_frame()?, reconstruction: StructureReconstruction::new(width, height)? })
    }

    /// 바이트를 풀어 캔버스에 적용한다. 그다음 화소층이 `coded_blocks` 를 채우고 `reconstruction.finish` 를 부른다.
    pub(crate) fn decode_apply(&mut self, bytes: &[u8], canvas: &mut Vec<u32>, coded_blocks: &mut Vec<bool>, transform_draws_unseen: bool) -> Result<&StructureFrame, String> {
        self.frame.push_tile.fill(false);
        self.frame.ops.fill(BlockOp::Skip);
        self.frame.transform_macroblocks.fill(false);
        // 빈 구조층 = 바뀐 블록이 없는 장(초기화 장일 수 있다)
        if !bytes.is_empty() {
            let mut decoder = RangeDecoder::new(bytes);
            if code_structure_frame(&mut decoder, &mut self.model, &self.geometry, &mut self.frame) {
                return Err(format!("structure: corrupt stream ({} bytes)", bytes.len()));
            }
            if !decoder.has_no_trailing_bytes() {
                return Err(format!("structure: {} bytes after the last block", bytes.len()));
            }
        }
        // 무손실층은 둘레 블록의 앞 모습까지 문맥으로 읽는다 — 그 층이 그리는 블록이 하나라도 있으면 모두 옮긴다
        let is_exact = |(k, op): (usize, &BlockOp)| *op == BlockOp::Code && !self.frame.transform_macroblocks[self.geometry.macroblock_of(k)];
        let code_is_drawn_unseen = transform_draws_unseen && !self.frame.ops.iter().enumerate().any(is_exact);
        self.reconstruction.apply(&self.frame, canvas, coded_blocks, code_is_drawn_unseen)?;
        Ok(&self.frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary_range_coder::RangeEncoder;

    /// 나무의 칸이 겹치면 오류가 아니라 압축만 조용히 나빠진다.
    #[test]
    fn low_bits_of_short_numbers_have_a_slot_for_every_prefix() {
        let mut taken = std::collections::HashSet::new();
        for length in 2..=GAMMA_TREE_LENGTH_MOST {
            for prefix in 1..1u32 << (length - 1) {
                let i = length - 2 - prefix.ilog2();
                let slot = low_bit_slot(GAMMA_GROUP + GAMMA_TREE, length, prefix, i);
                assert!((GAMMA_GROUP..GAMMA_GROUP + GAMMA_TREE).contains(&slot) && taken.insert(slot), "length {length}, prefix {prefix:b}: slot {slot}");
            }
        }
        // 나무가 없는 묶음(gsc1 · gsc2)과 긴 수는 비트 자리마다 한 칸이다
        assert_eq!(low_bit_slot(GAMMA_GROUP, 5, 2, 2), 34);
        assert_eq!(low_bit_slot(GAMMA_GROUP + GAMMA_TREE, GAMMA_TREE_LENGTH_MOST + 1, 1, 10), 42);
    }

    /// 방식 결정이 읽는 비트 값이 실제로 싣는 값과 같다.
    #[test]
    fn quoted_vector_bits_match_what_the_coder_spends() {
        struct Spent(u32);
        impl BinaryCoder for Spent {
            const ENCODES: bool = true;
            fn code(&mut self, probability_of_one: u32, bit: bool) -> bool {
                self.0 += bit_cost_in_256ths(probability_of_one, bit);
                bit
            }
            fn code_bits(&mut self, value: u32, count: u32) -> u32 {
                self.0 += count * 256;
                value
            }
        }
        for profile in [ScreenCodecProfile::Screen, ScreenCodecProfile::LargeBlock] {
            let mut model = StructureModel::new(profile);
            let mut seed = 7u32;
            for k in 0..400 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let near = |n: i32| (seed >> 16) as i32 % n - n / 2;
                let v = CopyVector { source: k % 2, age: 0, dx: near(3) * 8, dy: [near(40) * 22, near(4001)][k as usize % 7 / 6] };
                let quoted = model.new_vector_bits(v, 0);
                model.recent_vector_count = 0;
                let mut spent = Spent(0);
                StructureCoder { coder: &mut spent, corrupt: false }.vector(&mut model, v);
                assert_eq!(quoted, spent.0, "{profile:?} vector {k}: {v:?}");
            }
        }
    }

    /// 64x64 에서는 그림 안인 문맥 벡터 (40, 40)을, 같은 바이트를 48x48 로 풀면 MB 를 그림 밖으로 옮긴다 — 복호기는 손상으로 거절한다
    /// (무손실 층이 그림 밖을 읽지 않는다). 앞의 문법(64x64 묶음 하나 · 타일 하나 · 첫 MB)은 두 크기에서 같다.
    #[test]
    fn a_context_vector_that_leaves_the_picture_is_refused() {
        let wide = StructureGeometry::new(64, 64);
        let mut frame = wide.empty_frame().unwrap();
        frame.ops[0] = BlockOp::Code;
        frame.context_vectors[0] = ContextVector { age: 0, dx: 40, dy: 40 };
        assert!(wide.context_vector_fits(0, ContextVector { age: 0, dx: 40, dy: 40 }));
        let mut encoder = RangeEncoder::new(Vec::new());
        assert!(!code_structure_frame(&mut encoder, &mut StructureModel::new(ScreenCodecProfile::Screen), &wide, &mut frame));
        let bytes = encoder.finish();

        let mut same = wide.empty_frame().unwrap();
        assert!(!code_structure_frame(&mut RangeDecoder::new(&bytes), &mut StructureModel::new(ScreenCodecProfile::Screen), &wide, &mut same));
        assert_eq!(same.context_vectors[0], ContextVector { age: 0, dx: 40, dy: 40 });

        let narrow = StructureGeometry::new(48, 48);
        assert!(!narrow.context_vector_fits(0, ContextVector { age: 0, dx: 40, dy: 40 }));
        let mut refused = narrow.empty_frame().unwrap();
        assert!(code_structure_frame(&mut RangeDecoder::new(&bytes), &mut StructureModel::new(ScreenCodecProfile::Screen), &narrow, &mut refused));
        // 윗줄도 그림 안이어야 한다 — 맨 윗줄 MB 가 아닌 MB 를 맨 위로 올리는 벡터는 런 문맥이 -1 줄을 읽는다
        assert!(!narrow.context_vector_fits(narrow.macroblocks_wide(), ContextVector { age: 0, dx: 0, dy: -16 }));
        assert!(narrow.context_vector_fits(narrow.macroblocks_wide(), ContextVector { age: 0, dx: 0, dy: -15 }));
    }
}
