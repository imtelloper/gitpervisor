//! 큰 블록 변환층의 장 단위 흐름: 상태(앞 장들 · 확률), 복호기, 부호기와 복호기가 같이 쓰는 마무리(거르기 → 새 참조).

use crate::binary_range_coder::{BinaryCoder, RangeDecoder};
use crate::large_block_coefficients::{places_of, BlockLevels, Corrupt};
use crate::large_block_filter::{code_strengths, filter_plane_cell, threshold};
use crate::large_block_kernels::{add_doubled_residual, add_residual, inverse_transform, Quantizer, FILTER_CELL};
use crate::large_block_predict::{check_motions, mark, predict_inter, predict_intra, predict_motion, put_screen_pixels, widen, Picture, MARGIN};
use crate::large_block_syntax::{code_frame_blocks, BlockContent, LargeBlockModel, Leaf, ALL_CELLS, BLOCK, BLOCK_LOG2, CELL, REFERENCES_MAX};
use crate::large_block_tables::{CHROMA_STEP, LUMA_STEP};
use crate::structure_layer::{for_each_run, run_busy_pieces, JobRunner};

/// 앞 장 하나.
pub(crate) struct Reference {
    pub(crate) picture: Picture,
    /// `references[0]` 과 다를 수 있는 16×16 칸들 — 버퍼를 다시 쓸 때 이 칸들만 옮긴다
    behind: Vec<bool>,
}

/// 장마다 이어지는 상태. `references[0]` 은 직전 장 끝의 화면 전체, 그다음은 이 층이 그린 장들 바로 앞의 화면이다. 다른 층이 고친 칸은
/// `stale` 로 표시만 해 두고, 이 층이 다시 그릴 때(`sync`) 화면에서 읽는다 — 이 층이 쉬는 장에는 아무 일도 하지 않는다.
pub(crate) struct LargeBlockLayer {
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// 앞 장들(거른 것), 가까운 것부터
    pub(crate) references: Vec<Reference>,
    /// `references[0]` 이 화면보다 낡은 칸들
    stale: Vec<bool>,
    /// 이번 장의 거르기 앞 복원. 장이 끝나면 버퍼로만 남는다
    pub(crate) drawn: Picture,
    /// 부호기가 싣는 동안 떼어 갔다 돌려놓는다 — 옮겨도 자리가 바뀌지 않게 상자에 둔다
    pub(crate) model: Box<LargeBlockModel>,
}

/// 이 층이 그릴 때의 화면(0x00RRGGBB): 다른 층이 이번 장을 다 그린 뒤의 화소와, 이 층이 쓰는 8×8 블록들.
pub(crate) struct Screen<'a> {
    pub(crate) pixels: &'a mut [u32],
    pub(crate) width: usize,
    /// 8×8 마다(줄 우선). 이 층이 그리는 칸 안에서도 이 블록만 화면에 적는다
    pub(crate) coded: &'a [bool],
}

/// 평면마다의 양자화 눈금(밝기 · 색).
pub(crate) fn quantizers(step: u8) -> [Quantizer; 2] {
    [Quantizer::new(LUMA_STEP[step as usize & 127]), Quantizer::new(CHROMA_STEP[step as usize & 127])]
}

/// 변환 블록 하나의 되돌린 계수(뒤집힌 자리)와 0 아닌 범위.
pub(crate) struct ReadBlock {
    coefficients: [i16; 1024],
    size_log2: usize,
    quantizer: Quantizer,
    across: usize,
    down: usize,
    /// 부호기의 작업 자리: 정방향 계수, 순번마다의 수준값
    pub(crate) forward: [i16; 1024],
    pub(crate) by_rank: [i16; 1024],
}

impl ReadBlock {
    pub(crate) fn new(quantizer: Quantizer) -> ReadBlock {
        ReadBlock { coefficients: [0; 1024], size_log2: 2, quantizer, across: 0, down: 0, forward: [0; 1024], by_rank: [0; 1024] }
    }

    #[inline(always)]
    pub(crate) fn begin(&mut self, size_log2: usize, quantizer: Quantizer) {
        (self.size_log2, self.quantizer) = (size_log2, quantizer);
    }

    /// 계수를 역변환해 잔차를 내고, 다음 블록을 위해 비운다.
    pub(crate) fn residual(&mut self, residual: &mut [i16]) {
        let n = 1 << self.size_log2;
        inverse_transform(&self.coefficients, self.size_log2, self.across + 1, self.down + 1, residual);
        self.coefficients.chunks_mut(n).take(self.across + 1).for_each(|row| row[..=self.down].fill(0));
        (self.across, self.down) = (0, 0);
    }
}

impl BlockLevels for ReadBlock {
    fn zeros_from(&self, _: usize) -> Option<usize> {
        None
    }
    fn take(&mut self) -> i32 {
        0
    }
    #[inline(always)]
    fn store(&mut self, rank: usize, level: i32) {
        let place = places_of(self.size_log2)[rank] as usize;
        self.coefficients[place] = self.quantizer.restore(level);
        self.across = self.across.max(place >> self.size_log2);
        self.down = self.down.max(place & ((1 << self.size_log2) - 1));
    }
}

/// 복호기의 매크로블록: 조각마다 `drawn` 에 예측을 그리고 잔차를 더한다.
struct Drawing<'a> {
    drawn: &'a mut Picture,
    references: &'a [&'a Picture],
    quantizers: [Quantizer; 2],
    /// 매크로블록의 왼쪽 위
    x: usize,
    y: usize,
    /// 매크로블록마다 새로 부호화한 8×8 들. 맨 뒤가 지금 매크로블록이다
    fresh: Vec<u16>,
    block: ReadBlock,
}

/// 매크로블록 크기의 버퍼(줄 간격 `BLOCK`)에서 이 층이 그리는 16×16 칸들만 옮긴다.
pub(crate) fn put_cells(from: &[i16], cells: u8, to: &mut [i16], stride: usize) {
    for k in (0..4).filter(|k| cells >> k & 1 == 1) {
        let (x, y) = (k % 2 * CELL, k / 2 * CELL);
        for row in y..y + CELL {
            to[row * stride + x..][..CELL].copy_from_slice(&from[row * BLOCK + x..][..CELL]);
        }
    }
}

/// 매크로블록 안의 정사각형이 걸치는 8×8 들의 비트(줄 · 4 + 칸).
#[inline(always)]
pub(crate) fn touched_blocks(x: usize, y: usize, size: usize) -> u16 {
    let (left, top, cells) = (x / 8, y / 8, size.div_ceil(8));
    let row = ((1u32 << cells) - 1) << left;
    (top..top + cells).fold(0, |bits, by| bits | (row << (4 * by)) as u16)
}

impl Drawing<'_> {
    fn touch(&mut self, blocks: u16) {
        if let Some(fresh) = self.fresh.last_mut() {
            *fresh |= blocks;
        }
    }
}

impl BlockContent for Drawing<'_> {
    type Levels = ReadBlock;

    fn begin_block(&mut self, x: usize, y: usize) {
        (self.x, self.y) = (x, y);
        self.fresh.push(0);
    }

    fn upcoming(&self) -> Leaf {
        Leaf::at(0, 0, BLOCK_LOG2)
    }

    fn begin_intra(&mut self, block: &Leaf, cells: u8, [has_above, has_left]: [bool; 2]) {
        let (at, stride) = (self.drawn.at(self.x, self.y), self.drawn.stride);
        for plane in &mut self.drawn.planes {
            let (mut above, mut left, mut whole) = ([0i16; BLOCK], [0i16; BLOCK], [0i16; BLOCK * BLOCK]);
            above.copy_from_slice(&plane[at - stride..at - stride + BLOCK]);
            left.iter_mut().enumerate().for_each(|(k, v)| *v = plane[at + k * stride - 1]);
            predict_intra(block.direction, has_above.then_some(&above[..]), has_left.then_some(&left[..]), BLOCK_LOG2, &mut whole, BLOCK);
            put_cells(&whole, cells, &mut plane[at..], stride);
        }
        for k in (0..4).filter(|k| cells >> k & 1 == 1) {
            self.touch(touched_blocks(k % 2 * CELL, k / 2 * CELL, CELL));
        }
    }

    fn begin_leaf(&mut self, leaf: &Leaf) -> Result<(), Corrupt> {
        if leaf.intra {
            return Ok(());
        }
        let (x, y, size, stride) = (self.x + leaf.x as usize, self.y + leaf.y as usize, leaf.size(), self.drawn.stride);
        let at = self.drawn.at(x, y);
        check_motions(self.drawn.width, self.drawn.height, leaf, x, y)?;
        for (k, plane) in self.drawn.planes.iter_mut().enumerate() {
            if leaf.predictions == 1 && leaf.weight.is_none() {
                let motion = leaf.motions[0];
                predict_motion(self.references[motion.reference as usize], k, x, y, size, motion.vector, &mut plane[at..], stride);
            } else {
                let mut block = [0; BLOCK * BLOCK];
                predict_inter(self.references, leaf, x, y, k, &mut block);
                block.chunks_exact(size).take(size).enumerate().for_each(|(row, line)| plane[at + row * stride..][..size].copy_from_slice(line));
            }
        }
        Ok(())
    }

    fn next_is_filled(&mut self, _: usize) -> bool {
        false
    }

    #[inline(always)]
    fn levels(&mut self, plane: usize, size_log2: usize) -> &mut ReadBlock {
        self.block.begin(size_log2, self.quantizers[(plane > 0) as usize]);
        &mut self.block
    }

    fn finish_block(&mut self, plane: usize, x: usize, y: usize, size_log2: usize) {
        let mut residual = [0; 1024];
        self.block.residual(&mut residual);
        let (stride, n) = (self.drawn.stride, 1 << size_log2);
        if plane == 0 {
            let at = self.drawn.at(self.x + x, self.y + y);
            add_residual(&residual, n, &mut self.drawn.planes[0][at..], stride);
            self.touch(touched_blocks(x, y, n));
        } else {
            let at = self.drawn.at(self.x + 2 * x, self.y + 2 * y);
            add_doubled_residual(&residual, n, &mut self.drawn.planes[plane][at..], stride);
            self.touch(touched_blocks(2 * x, 2 * y, 2 * n));
        }
    }
}

/// `k` 번째 매크로블록에서 장 안에 있는 16×16 칸들의 비트.
pub(crate) fn cells_inside(k: usize, width: usize, height: usize) -> u8 {
    let blocks = width.div_ceil(BLOCK);
    let across = if (k % blocks + 1) * BLOCK > width { 0b0101 } else { ALL_CELLS };
    let down = if (k / blocks + 1) * BLOCK > height { 0b0011 } else { ALL_CELLS };
    across & down
}

/// 매크로블록마다 그릴 16×16 칸들의 비트. `mask` 는 16×16 마다(줄 우선), 폭은 `width` / 16 칸이다.
/// 장의 오른쪽 · 아래 끝에 걸친 매크로블록은 장 안의 칸을 모두 그리면 통째로 그린다 — 장 밖의 화소는 여백에 풀고 버린다.
pub(crate) fn block_cells(mask: &[bool], width: usize, height: usize) -> Vec<u8> {
    let (across, blocks) = (width / CELL, width.div_ceil(BLOCK));
    let mut cells = vec![0u8; blocks * height.div_ceil(BLOCK)];
    for (k, _) in mask.iter().enumerate().filter(|(_, &m)| m) {
        let (x, y) = (k % across, k / across);
        cells[y / 2 * blocks + x / 2] |= 1 << (y % 2 * 2 + x % 2);
    }
    for (k, cells) in cells.iter_mut().enumerate() {
        if *cells == cells_inside(k, width, height) {
            *cells = ALL_CELLS;
        }
    }
    cells
}

/// 새로 부호화한 8×8 들에서 장 밖의 것을 뺀다 — 거르기는 장 안만 본다.
pub(crate) fn drop_outside(fresh: &mut [u16], width: usize, height: usize) {
    for (k, blocks) in fresh.iter_mut().enumerate() {
        let inside = cells_inside(k, width, height);
        *blocks &= (0..4).filter(|cell| inside >> cell & 1 == 1).fold(0, |bits, cell| bits | touched_blocks(cell % 2 * CELL, cell / 2 * CELL, CELL));
    }
}

/// 장 머리: 이 장이 쓰는 앞 장의 수(0 = 모두 화면내). `available` = 지금 있는 앞 장의 수.
pub(crate) fn code_reference_count<C: BinaryCoder>(coder: &mut C, references: u8, available: usize) -> Result<u8, Corrupt> {
    let references = coder.code_bits(references as u32, 3) as u8;
    if references as usize > available.min(REFERENCES_MAX) {
        return Err(Corrupt("the frame uses references that do not exist"));
    }
    Ok(references)
}

/// 간격 번호의 상한.
pub(crate) const STEP_MAX: u8 = 127;

#[cfg(test)]
impl LargeBlockLayer {
    /// 이어 쓰는 참조를 확인한다: 여백은 새로 늘인 것과 같고, `behind` 밖의 칸은 `references[0]` 과 같다.
    pub(crate) fn audit(&self, what: &str) {
        let (across, all) = (self.width / CELL, vec![true; self.stale.len()]);
        for (number, Reference { picture, behind }) in self.references.iter().enumerate() {
            let mut fresh = Picture::new(self.width, self.height).unwrap();
            fresh.planes.clone_from(&picture.planes);
            fresh.extend(&all, MARGIN, &|jobs, work| (0..jobs).for_each(work));
            assert!(fresh.planes == picture.planes, "{what}: the margin of reference {number}");
            for (cell, _) in behind.iter().enumerate().filter(|(_, &behind)| !behind) {
                for y in 0..CELL {
                    let at = picture.at(cell % across * CELL, cell / across * CELL + y);
                    let same = (0..3).all(|plane| picture.planes[plane][at..at + CELL] == self.references[0].picture.planes[plane][at..at + CELL]);
                    assert!(same, "{what}: cell {cell} of reference {number}");
                }
            }
        }
    }
}

impl LargeBlockLayer {
    /// `width` · `height` 는 16 의 배수로 채운 크기다.
    pub(crate) fn new(width: usize, height: usize) -> Result<LargeBlockLayer, String> {
        Ok(LargeBlockLayer {
            width,
            height,
            references: Vec::new(),
            stale: vec![true; width / CELL * (height / CELL)],
            drawn: Picture::new(width, height)?,
            model: Box::new(LargeBlockModel::initial()),
        })
    }

    /// 다른 층이 고친 칸들. 장이 끝날 때마다 부른다.
    pub(crate) fn mark_stale(&mut self, cells: &[bool]) {
        mark(&mut self.stale, cells);
    }

    /// `references[0]` 을 직전 장 끝의 화면에 맞춘다. 이 층이 그리는 장마다(초기화 장은 빼고) 다른 층이 이번 장을 그리기 전에 부른다.
    /// 다시 읽은 칸들을 돌려준다.
    pub(crate) fn sync(&mut self, screen: &[u32], width: usize, run_jobs: JobRunner<'_>) -> Result<Option<Vec<bool>>, String> {
        if !self.stale.contains(&true) {
            return Ok(None);
        }
        let nothing = vec![false; self.stale.len()];
        if self.references.is_empty() {
            self.references.push(Reference { picture: Picture::new(self.width, self.height)?, behind: nothing.clone() });
        }
        let stale = std::mem::replace(&mut self.stale, nothing);
        self.references[0].picture.load(screen, width, &stale, run_jobs);
        self.references[0].picture.extend(&stale, MARGIN, run_jobs);
        self.references[1..].iter_mut().for_each(|reference| mark(&mut reference.behind, &stale));
        Ok(Some(stale))
    }

    /// 한 장을 푼다. `mask` = 이 층이 그리는 16×16 칸들. 끝나면 `references[0]` 이 그 장이다.
    pub(crate) fn decode(&mut self, bytes: &[u8], step: u8, mask: &[bool], screen: Option<Screen<'_>>) -> Result<(), Corrupt> {
        if step > STEP_MAX {
            return Err(Corrupt("the quantizer step is out of range"));
        }
        let coder = &mut RangeDecoder::new(bytes);
        let used = code_reference_count(coder, 0, self.references.len())?;
        let (across, cells) = (self.width.div_ceil(BLOCK), block_cells(mask, self.width, self.height));
        let quantizers = quantizers(step);
        let references: Vec<&Picture> = self.references.iter().map(|reference| &reference.picture).collect();
        let mut content = Drawing { drawn: &mut self.drawn, references: &references, quantizers, x: 0, y: 0, fresh: Vec::with_capacity(cells.len()), block: ReadBlock::new(quantizers[0]) };
        code_frame_blocks(coder, &mut self.model, used, across, &cells, &mut content)?;
        let mut fresh = content.fresh;
        drop_outside(&mut fresh, self.width, self.height);
        let mut strengths = [0; 3];
        code_strengths(coder, &mut strengths);
        if !coder.has_no_trailing_bytes() {
            return Err(Corrupt("bytes are left after the last symbol"));
        }
        let run_jobs: JobRunner<'_> = &|jobs, work| (0..jobs).for_each(work);
        self.surround_drawn(mask, screen.as_ref(), run_jobs);
        self.finish(strengths, &fresh, &quantizers, mask, screen, run_jobs)?;
        Ok(())
    }

    /// 거르기는 새로 그린 자리의 둘레 7화소까지 읽는다: 그린 칸의 이웃 칸을 화면에서 읽고 그림 밖은 늘인다.
    /// 화면이 없으면(시험 도구) 모든 칸을 그린 장이어야 한다.
    pub(crate) fn surround_drawn(&mut self, mask: &[bool], screen: Option<&Screen<'_>>, run_jobs: JobRunner<'_>) {
        let near = widen(mask, self.width / CELL);
        if let Some(screen) = screen {
            let beside: Vec<bool> = near.iter().zip(mask).map(|(&near, &drawn)| near && !drawn).collect();
            self.drawn.load(screen.pixels, screen.width, &beside, run_jobs);
        }
        self.drawn.extend(&near, 8, run_jobs);
    }

    /// `drawn` 에 거르기를 걸어 새 참조를 만들고 앞 장들을 한 칸 민다. `fresh` 는 장 안의 것만(`drop_outside`). 이 층이 그린 블록은 화면에도 적는다. 새 `references[0]` 이 물려받은 버퍼에서
    /// 달라진 칸들을 돌려준다.
    pub(crate) fn finish(&mut self, strengths: [u8; 3], fresh: &[u16], quantizers: &[Quantizer; 2], mask: &[bool], screen: Option<Screen<'_>>, run_jobs: JobRunner<'_>) -> Result<Vec<bool>, Corrupt> {
        let oldest = if self.references.len() == REFERENCES_MAX { self.references.pop() } else { None };
        let (mut next, mut changed) = match oldest {
            Some(oldest) => (oldest.picture, oldest.behind),
            None => (Picture::new(self.width, self.height).map_err(|_| Corrupt("no memory for another reference"))?, vec![true; mask.len()]),
        };
        mark(&mut changed, mask);
        let (drawn, last) = (&self.drawn, self.references.first().map(|reference| &reference.picture));
        let (stride, across, blocks) = (drawn.stride, self.width / CELL, self.width.div_ceil(BLOCK));
        let limits: [Option<i16>; 3] = std::array::from_fn(|plane| (strengths[plane] > 0).then(|| threshold(strengths[plane], quantizers[(plane > 0) as usize].step)));
        let (pixels, width, coded) = screen.map_or((&mut [][..], 1, &[][..]), |screen| (screen.pixels, screen.width, screen.coded));
        let mut rows = pixels.chunks_mut(BLOCK * width);
        // 띠 하나 = 매크로블록 한 줄
        let strips = next.strips(BLOCK).map(|planes| (planes, rows.next().unwrap_or_default()));
        let cells_of = |by: usize| 2 * by * across..(2 * (by + 1) * across).min(mask.len());
        run_busy_pieces(strips, |by| changed[cells_of(by)].contains(&true), run_jobs, &|by, (planes, pixels)| {
            let cells = cells_of(by);
            for (plane, to) in planes.iter_mut().enumerate() {
                let above = (MARGIN + by * BLOCK) * stride;
                let mut copy = |from: &Picture, pick: &dyn Fn(usize) -> bool| {
                    for (cy, first) in cells.clone().step_by(across).enumerate() {
                        let row: Vec<bool> = (first..first + across).map(pick).collect();
                        for_each_run(&row, |cx, count| {
                            for at in (0..CELL).map(|y| (cy * CELL + y) * stride + MARGIN + cx * CELL) {
                                to[at..at + count * CELL].copy_from_slice(&from.planes[plane][above + at..][..count * CELL]);
                            }
                        });
                    }
                };
                copy(drawn, &|cell| mask[cell]);
                // 첫 참조라면 나머지 칸은 아직 낡은 채다(`stale`)
                if let Some(last) = last {
                    copy(last, &|cell| changed[cell] && !mask[cell]);
                }
                if let Some(limit) = limits[plane] {
                    for (bx, &blocks) in fresh[by * blocks..][..blocks].iter().enumerate().filter(|(_, &blocks)| blocks != 0) {
                        filter_plane_cell(drawn, plane, bx * FILTER_CELL, by * FILTER_CELL, limit, blocks, &mut to[MARGIN + bx * FILTER_CELL..]);
                    }
                }
            }
            for (y, lines) in pixels.chunks_exact_mut(8 * width).enumerate() {
                let (blocks, by) = (width / 8, by * BLOCK / 8 + y);
                let row: Vec<bool> = (0..blocks).map(|bx| coded[by * blocks + bx] && mask[by / 2 * across + bx / 2]).collect();
                for_each_run(&row, |bx, count| {
                    for (line, out) in lines.chunks_exact_mut(width).enumerate() {
                        let at = (y * 8 + line) * stride + MARGIN + bx * 8;
                        put_screen_pixels(planes.each_ref().map(|plane| &plane[at..at + count * 8]), &mut out[bx * 8..][..count * 8]);
                    }
                });
            }
        });
        next.extend(&changed, MARGIN, run_jobs);
        self.references.iter_mut().for_each(|reference| mark(&mut reference.behind, mask));
        self.references.insert(0, Reference { picture: next, behind: vec![false; mask.len()] });
        self.stale.iter_mut().zip(mask).for_each(|(stale, &drawn)| *stale &= !drawn);
        Ok(changed)
    }
}
