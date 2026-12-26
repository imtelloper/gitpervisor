//! 부호기의 움직임 미리 보기: 탐색용 8비트 사본(정수 · 반화소 격자)과 16×16 칸마다의 거친 벡터.
//! 비트열에는 아무것도 남기지 않는다. 128×128 구역마다 따로 돌아 스레드 수와 상관없이 결과가 같다.

use crate::encoder_threads::EncoderThreads;
use crate::large_block_kernels::{block_distances, byte_distance_16, half_pel_rows, mean_bytes, narrow_samples, wide_distances, WIDE_SPAN};
use crate::large_block_predict::{vector_in_range, widen, Picture, MARGIN, VECTOR_OUTSIDE_REACH};
use crate::large_block_syntax::CELL;
use crate::structure_layer::{for_each_run, run_busy_pieces, JobRunner};
use std::sync::Mutex;

/// 참조 한 장의 탐색용 8비트 밝기: 정수 자리와 반화소 자리 셋(오른쪽 · 아래 · 둘 다), 1/4 로 줄인 것, 그리고 16×16 칸마다의 평균.
#[derive(PartialEq)]
pub(crate) struct SearchPlanes {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) stride: usize,
    grid: [Vec<u8>; 4],
    small: Vec<u8>,
    means: Vec<u8>,
}

/// 여덟 이웃: 가로 · 세로로 닿는 넷 다음에 대각선 넷.
pub(crate) const AROUND: [(i16, i16); 8] = [(0, -1), (-1, 0), (1, 0), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)];

/// 줄인 그림의 비와 여백.
const SMALLER: usize = 4;
const SMALL_MARGIN: usize = MARGIN / SMALLER;
/// 여백 가운데 반화소를 만들지 않는 바깥 폭: 블록은 그림 밖으로 `VECTOR_OUTSIDE_REACH` 까지만 나간다.
const GRID_SKIP: usize = MARGIN - VECTOR_OUTSIDE_REACH;

fn small_stride(width: usize) -> usize {
    width / SMALLER + 2 * SMALL_MARGIN
}

/// 여백까지의 평면을 칸 줄마다 나눈다 — 첫 줄과 끝 줄은 위 · 아래 여백까지 갖는다. `scale` = 줄인 비.
fn cell_rows(plane: &mut [u8], stride: usize, scale: usize) -> impl Iterator<Item = &mut [u8]> {
    let (margin, cell) = (MARGIN / scale * stride, CELL / scale * stride);
    let down = (plane.len() - 2 * margin) / cell;
    let mut rest = plane;
    (0..down).map(move |cy| {
        let ends = usize::from(cy == 0) + usize::from(cy + 1 == down);
        let (row, after) = std::mem::take(&mut rest).split_at_mut(cell + ends * margin);
        rest = after;
        row
    })
}

/// 칸 줄 `cy` 의 첫 화소 줄과, 칸들의 가로 화소 범위(여백을 더한 자리). 끝에 닿은 칸은 여백까지 맡는다.
fn first_line(cy: usize) -> usize {
    if cy == 0 { 0 } else { MARGIN + cy * CELL }
}
fn columns_of(first: usize, count: usize, across: usize) -> [usize; 2] {
    [if first == 0 { 0 } else { MARGIN + first * CELL }, MARGIN + (first + count) * CELL + if first + count == across { MARGIN } else { 0 }]
}

/// 칸 줄 하나의 이어진 칸들을 8비트로 옮기고 1/4 로 줄인다(4×4 평균). `luma` 는 그 칸 줄의 첫 줄에서 시작한다.
fn narrow_cells(luma: &[i16], stride: usize, [left, right]: [usize; 2], whole: &mut [u8], small: &mut [u8]) {
    for (from, to) in luma.chunks_exact(stride).zip(whole.chunks_exact_mut(stride)) {
        narrow_samples(&from[left..right], &mut to[left..right]);
    }
    for (four, out) in whole.chunks_exact(SMALLER * stride).zip(small.chunks_exact_mut(stride / SMALLER)) {
        let rows: [&[u8]; SMALLER] = std::array::from_fn(|r| &four[r * stride + left..][..right - left]);
        for (x, out) in out[left / SMALLER..right / SMALLER].iter_mut().enumerate() {
            let sum: u32 = rows.iter().map(|row| row[SMALLER * x..][..SMALLER].iter().map(|&v| v as u32).sum::<u32>()).sum();
            *out = ((sum + 8) >> 4) as u8;
        }
    }
}

/// 1/4 로 줄인 그림에서 `cells` 칸들의 평균을 다시 센다.
fn average_cells(small: &[u8], across: usize, cells: &[bool], means: &mut [u8]) {
    let stride = small_stride(across * CELL);
    for (cell, mean) in means.iter_mut().enumerate().filter(|&(cell, _)| cells[cell]) {
        let at = (cell / across * 4 + SMALL_MARGIN) * stride + cell % across * 4 + SMALL_MARGIN;
        let sum: u32 = (0..4).map(|r| small[at + r * stride..][..4].iter().map(|&v| v as u32).sum::<u32>()).sum();
        *mean = ((sum + 8) >> 4) as u8;
    }
}

/// 칸 평균들을 사방으로 `FAR_MARGIN` 만큼 끝값으로 늘인 것.
fn padded_means(means: &[u8], across: usize) -> Vec<u8> {
    let down = means.len() / across;
    let row = |cy: usize| {
        let row = &means[cy * across..][..across];
        let ends = |value: u8| std::iter::repeat(value).take(FAR_MARGIN);
        ends(row[0]).chain(row.iter().copied()).chain(ends(row[across - 1])).collect::<Vec<u8>>()
    };
    (0..down + 2 * FAR_MARGIN).flat_map(|y| row(y.saturating_sub(FAR_MARGIN).min(down - 1))).collect()
}

impl SearchPlanes {
    pub(crate) fn new(width: usize, height: usize) -> SearchPlanes {
        let (stride, rows) = (width + 2 * MARGIN, height + 2 * MARGIN);
        SearchPlanes { width, height, stride, grid: std::array::from_fn(|_| vec![0; stride * rows]), small: vec![0; stride / SMALLER * (rows / SMALLER)], means: vec![0; width / CELL * (height / CELL)] }
    }

    /// 참조의 `changed` 칸들이 바뀌었다. 반화소는 넷까지 떨어진 화소를 읽으므로 그 둘레 칸까지 다시 만든다.
    pub(crate) fn update(&mut self, picture: &Picture, changed: &[bool], run_jobs: JobRunner<'_>) {
        let (stride, across, down, luma) = (self.stride, self.width / CELL, self.height / CELL, &picture.planes[0]);
        let near = widen(changed, across);
        let [whole, right, below, both] = self.grid.each_mut().map(|plane| cell_rows(plane, stride, 1));
        let rows = whole.zip(right).zip(below).zip(both).zip(cell_rows(&mut self.small, stride / SMALLER, SMALLER));
        run_busy_pieces(rows, |cy| near[cy * across..][..across].contains(&true), run_jobs, &|cy, ((((whole, right), below), both), small)| {
            let (top, lines) = (first_line(cy), whole.len() / stride);
            // 반화소를 만드는 줄: 위 · 아래 여백의 바깥은 뺀다
            let skip = if cy == 0 { GRID_SKIP } else { 0 };
            let made = lines - skip - if cy + 1 == down { GRID_SKIP } else { 0 };
            for_each_run(&near[cy * across..][..across], |first, count| {
                let columns = columns_of(first, count, across);
                narrow_cells(&luma[top * stride..][..lines * stride], stride, columns, whole, small);
                // 벡터 폭으로 올림한다. 넘치는 몫은 바뀌지 않은 화소라 다시 만들어도 같은 값이다
                let [start, end] = [columns[0].max(GRID_SKIP), columns[1].min(stride - GRID_SKIP)];
                let width = (end - start).next_multiple_of(16);
                let start = start.min(stride - GRID_SKIP - width);
                let at = skip * stride + start;
                half_pel_rows(luma, top * stride + at, stride, width, made, &mut right[at..], &mut below[at..], &mut both[at..]);
            });
        });
        average_cells(&self.small, across, changed, &mut self.means);
    }

    /// 1/4 화소 자리의 정사각형 블록과 그 줄 간격. 1/4 은 가까운 격자값의 평균으로 어림해 `out` 에 만들고(정확한 예측은 `large_block_predict` 가 한다),
    /// 정수 · 반화소 자리면 격자를 그대로 빌려준다.
    #[inline(always)]
    pub(crate) fn block<'a>(&'a self, x: usize, y: usize, vector: [i16; 2], size: usize, out: &'a mut [u8], out_stride: usize) -> (&'a [u8], usize) {
        // 반화소 격자에서 이웃한 두 자리: 0 → (0, 0), 1/4 → (0, 1), 1/2 → (1, 1), 3/4 → (1, 2)
        let ends = |component: i16| [(component >> 1) as isize, ((component + 1) >> 1) as isize];
        let (across, down) = (ends(vector[0]), ends(vector[1]));
        let corner = |hx: isize, hy: isize| {
            let plane = (hx & 1) as usize + 2 * (hy & 1) as usize;
            let at = (y + MARGIN) as isize * self.stride as isize + (x + MARGIN) as isize + (hy >> 1) * self.stride as isize + (hx >> 1);
            (&self.grid[plane][..], at as usize)
        };
        if (vector[0] | vector[1]) & 1 == 0 {
            let (plane, at) = corner(across[0], down[0]);
            return (&plane[at..], self.stride);
        }
        let corners = [corner(across[0], down[0]), corner(across[1], down[0]), corner(across[0], down[1]), corner(across[1], down[1])];
        mean_bytes(corners.map(|c| c.0), corners.map(|c| c.1), self.stride, size, out, out_stride);
        (out, out_stride)
    }

    /// 위와 같되 늘 `out` 에 만든다.
    pub(crate) fn copy_block(&self, x: usize, y: usize, vector: [i16; 2], size: usize, out: &mut [u8], out_stride: usize) {
        let whole = (vector[0] | vector[1]) & 1 == 0;
        let (from, stride) = self.block(x, y, vector, size, out, out_stride);
        if whole {
            let from: *const [u8] = from;
            // SAFETY: 격자는 `self` 의 것이라 `out` 과 겹치지 않고, `self` 가 사는 동안 산다
            let from = unsafe { &*from };
            out.chunks_mut(out_stride).zip(from.chunks(stride)).take(size).for_each(|(to, from)| to[..size].copy_from_slice(&from[..size]));
        }
    }
}

/// 부호화할 장의 8비트 밝기와 1/4 로 줄인 것(둘 다 여백까지), 그리고 칸마다의 평균.
#[derive(Default, PartialEq)]
pub(crate) struct SourceLuma {
    pub(crate) bytes: Vec<u8>,
    pub(crate) stride: usize,
    small: Vec<u8>,
    means: Vec<u8>,
}

impl SourceLuma {
    /// 원본의 `changed` 칸들이 바뀌었다.
    pub(crate) fn update(&mut self, source: &Picture, changed: &[bool], run_jobs: JobRunner<'_>) {
        let (stride, across, luma) = (source.stride, source.width / CELL, &source.planes[0]);
        self.stride = stride;
        self.bytes.resize(luma.len(), 0);
        self.small.resize(luma.len() / (SMALLER * SMALLER), 0);
        self.means.resize(changed.len(), 0);
        let rows = cell_rows(&mut self.bytes, stride, 1).zip(cell_rows(&mut self.small, stride / SMALLER, SMALLER));
        run_busy_pieces(rows, |cy| changed[cy * across..][..across].contains(&true), run_jobs, &|cy, (whole, small)| {
            let luma = &luma[first_line(cy) * stride..][..whole.len()];
            for_each_run(&changed[cy * across..][..across], |first, count| narrow_cells(luma, stride, columns_of(first, count, across), whole, small));
        });
        average_cells(&self.small, across, changed, &mut self.means);
    }

    #[inline(always)]
    pub(crate) fn from(&self, x: usize, y: usize) -> &[u8] {
        &self.bytes[(y + MARGIN) * self.stride + x + MARGIN..]
    }
}

/// 벡터 차의 어림 비트(고정 표): 성분마다 [0 인가?] · 부호 · 지수 골롬 0차.
#[inline(always)]
pub(crate) fn rough_bits(a: [i16; 2], b: [i16; 2]) -> f32 {
    const BITS: [f32; 17] = [0.4, 3.4, 5.2, 7.0, 8.8, 10.6, 12.4, 14.2, 16.0, 17.8, 19.6, 21.4, 23.2, 25.0, 26.8, 28.6, 30.4];
    let one = |c: usize| BITS[(31 - ((a[c] as i32 - b[c] as i32).unsigned_abs() + 1).leading_zeros()) as usize];
    one(0) + one(1)
}

/// 128×128 구역 하나에서 찾은 벡터들(1/4 화소).
#[derive(Clone, Copy)]
struct TileVectors {
    /// 구역 전체와 그 네 등분(64×64)
    whole: [i16; 2],
    quarters: [[i16; 2]; 4],
    /// 16×16 칸마다(줄 차례)
    cells: [[i16; 2]; TILE_CELLS * TILE_CELLS],
}

/// 구역 한 변의 화소와 칸.
const TILE: usize = 128;
const TILE_CELLS: usize = TILE / CELL;

/// 참조 하나의 거친 벡터. 비었으면(찾은 적이 없으면) 어디서나 없음이다.
#[derive(Clone, Default)]
pub(crate) struct CoarseField {
    tiles: Vec<TileVectors>,
    /// 가로 구역 수
    across: usize,
}

impl CoarseField {
    /// 칸의 벡터. 그림 오른쪽 · 아래로 구역 하나 안까지는 물어도 된다.
    #[inline(always)]
    pub(crate) fn cell(&self, cx: usize, cy: usize) -> Option<[i16; 2]> {
        let (tx, ty) = (cx / TILE_CELLS, cy / TILE_CELLS);
        if tx >= self.across {
            return None;
        }
        self.tiles.get(ty * self.across + tx).map(|tile| tile.cells[cy % TILE_CELLS * TILE_CELLS + cx % TILE_CELLS])
    }

    /// 이 화소를 담은 64×64 구역과 128×128 구역의 벡터.
    #[inline(always)]
    pub(crate) fn regions_at(&self, x: usize, y: usize) -> [[i16; 2]; 2] {
        let tile = &self.tiles[y / TILE * self.across + x / TILE];
        [tile.quarters[y % TILE / 64 * 2 + x % TILE / 64], tile.whole]
    }
}

/// 거친 탐색: 큰 구역에서 작은 구역으로, 많이 줄인 그림에서 덜 줄인 그림으로 내려온다(계층 블록 맞추기 — Bierling 1988, 평균 피라미드 — Nam 외 1995).
/// 참조마다 이것을 처음부터 한 번씩 돈다 — 다른 참조에서 찾은 벡터도, 이번 장의 다른 칸에서 찾은 벡터도 후보로 쓰지 않는다.
/// 왼쪽 칸의 벡터는 비트를 어림하는 기준일 뿐이다. 구역은 서로를 보지 않는다 — 어느 스레드가 어느 차례로 해도 같은 값이 나온다.
pub(crate) struct CoarseSearch<'a> {
    pub(crate) source: &'a SourceLuma,
    pub(crate) reference: &'a SearchPlanes,
    /// 바로 앞 장이 아닌 참조는 고정 무늬로 솎는다(블록 솎기 — Liu · Zaccarin 1993): 64×64 구역마다 32×32 창 하나만 견주고, 32×32 마다 칸 하나만 다듬는다.
    /// 128×128 구역의 가까운 벡터는 따로 찾지 않는다
    pub(crate) sparse: bool,
    /// 앞 장이 같은 번호의 참조에서 찾은 벡터들(없으면 비어 있다)
    pub(crate) previous: &'a CoarseField,
    /// 16×16 칸들 가운데 이 층이 그리는 것
    pub(crate) mask: &'a [bool],
    /// SAD 로 친 1비트의 값
    pub(crate) price: f32,
}

/// 1/4 해상도에서 32×32 화소 창 하나의 모든 자리의 어긋남.
type Surface = [u16; WIDE_SPAN * WIDE_SPAN];

/// 칸 평균으로 줄인 그림(1/16)에서 128×128 구역마다 훑는 거리(칸) — 화면 넘김 · 빠른 스크롤은 한 장에 수백 화소를 옮긴다.
const FAR_REACH: usize = WIDE_SPAN;
/// 그 그림의 여백: 구역(여덟 칸)이 이 거리만큼 나가도 읽을 수 있다.
const FAR_MARGIN: usize = FAR_REACH + 8;

/// 참조마다의 탐색을 한 회차로 돈다 — 일감 하나가 참조 하나의 128×128 구역 하나다.
pub(crate) fn search_coarse(searches: &[CoarseSearch], threads: &EncoderThreads) -> Vec<CoarseField> {
    let empty = TileVectors { whole: [0; 2], quarters: [[0; 2]; 4], cells: [[0; 2]; TILE_CELLS * TILE_CELLS] };
    let mut fields: Vec<CoarseField> = searches
        .iter()
        .map(|search| CoarseField { tiles: vec![empty; search.reference.width.div_ceil(TILE) * search.reference.height.div_ceil(TILE)], across: search.reference.width.div_ceil(TILE) })
        .collect();
    let means: Vec<[Vec<u8>; 2]> = searches.iter().map(|search| [&search.source.means, &search.reference.means].map(|means| padded_means(means, search.reference.width / CELL))).collect();
    let jobs: Vec<_> = fields.iter_mut().enumerate().flat_map(|(number, field)| field.tiles.iter_mut().enumerate().map(move |(tile, to)| (number, tile, Mutex::new(to)))).collect();
    threads.run(jobs.len(), &|job| {
        let (number, tile, to) = &jobs[job];
        let search = &searches[*number];
        let across = search.reference.width.div_ceil(TILE);
        search.search_tile(tile % across * TILE, tile / across * TILE, &means[*number], &mut to.lock().unwrap_or_else(|e| e.into_inner()));
    });
    drop(jobs);
    fields
}

impl CoarseSearch<'_> {
    /// 128×128 구역 하나: 32×32 창마다 ±64 화소 안을 모두 훑고, 그 어긋남을 더해 64 · 128 구역의 가장 나은 자리도 찾은 다음, 칸마다 다듬는다.
    fn search_tile(&self, x: usize, y: usize, means: &[Vec<u8>; 2], to: &mut TileVectors) {
        let is_drawn = |k: usize| self.is_window_drawn(x + k % 4 * 32, y + k / 4 * 32);
        // 그릴 칸이 없는 구역의 벡터는 아무도 보지 않는다
        if !(0..16).any(is_drawn) {
            return;
        }
        let mut windows = [[0i16; 2]; 16];
        let mut surface: Surface = [0; WIDE_SPAN * WIDE_SPAN];
        // 네 창의 합은 u16 에 든다(4 · 64 화소 · 255). 구역 전체는 그 넷의 1/4 을 더한다
        let mut whole: Surface = [0; WIDE_SPAN * WIDE_SPAN];
        for (quarter, vector) in to.quarters.iter_mut().enumerate() {
            let mut sum: Surface = [0; WIDE_SPAN * WIDE_SPAN];
            let first = quarter / 2 * 8 + quarter % 2 * 2;
            for k in [first, first + 1, first + 4, first + 5].into_iter().take(if self.sparse { 1 } else { 4 }).filter(|&k| is_drawn(k)) {
                self.search_window(x + k % 4 * 32, y + k / 4 * 32, &mut surface);
                windows[k] = lowest(&surface);
                sum.iter_mut().zip(&surface).for_each(|(sum, &v)| *sum += v);
            }
            *vector = lowest(&sum);
            whole.iter_mut().zip(&sum).for_each(|(whole, &v)| *whole += v >> 2);
        }
        for (quarter, vector) in to.quarters.iter_mut().enumerate() {
            *vector = self.refine_region(x + quarter % 2 * 64, y + quarter / 2 * 64, 64, *vector, &[8, 4]);
        }
        if !self.sparse {
            to.whole = self.refine_region(x, y, TILE, lowest(&whole), &[8, 4]);
        }
        let far = self.search_far(x, y, means);
        let across = self.reference.width / CELL;
        let is_cell_drawn = |i: usize| {
            let (cx, cy) = (x / CELL + i % TILE_CELLS, y / CELL + i / TILE_CELLS);
            cx < across && self.mask.get(cy * across + cx) == Some(&true)
        };
        for i in 0..TILE_CELLS * TILE_CELLS {
            let (cx, cy) = (i % TILE_CELLS, i / TILE_CELLS);
            if self.sparse && (cx | cy) & 1 == 1 {
                // 32×32 는 제 첫 칸이 찾은 벡터를 나눠 쓴다
                to.cells[i] = to.cells[(cy & !1) * TILE_CELLS + (cx & !1)];
                continue;
            }
            let drawn = if self.sparse { [i, i + 1, i + TILE_CELLS, i + TILE_CELLS + 1].into_iter().find(|&i| is_cell_drawn(i)) } else { is_cell_drawn(i).then_some(i) };
            if let Some(own) = drawn {
                let base = if cx > 0 { to.cells[i - 1] } else if cy > 0 { to.cells[i - TILE_CELLS] } else { [0; 2] };
                let regions = [to.quarters[cy / 4 * 2 + cx / 4], to.whole];
                to.cells[i] = self.search_cell(x / CELL + own % TILE_CELLS, y / CELL + own / TILE_CELLS, base, regions, windows[cy / 2 * 4 + cx / 2], far);
            }
        }
    }

    /// 32×32 창이 이 층이 그리는 칸을 하나라도 담았나.
    fn is_window_drawn(&self, x: usize, y: usize) -> bool {
        let across = self.reference.width / CELL;
        [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().any(|(dx, dy)| x / CELL + dx < across && self.mask.get((y / CELL + dy) * across + x / CELL + dx) == Some(&true))
    }

    /// 128×128 구역 하나를 칸 평균끼리 `FAR_REACH` 칸 안의 모든 자리와 견준다. 가장 나은 자리가 1/4 그림에서 이미 훑은 가까운 곳이면 없음이다.
    fn search_far(&self, x: usize, y: usize, [source, reference]: &[Vec<u8>; 2]) -> Option<[i16; 2]> {
        let (across, down) = (self.reference.width / CELL, self.reference.height / CELL);
        let stride = across + 2 * FAR_MARGIN;
        let (cx, cy) = ((x / CELL).min(across.saturating_sub(8)), (y / CELL).min(down.saturating_sub(8)));
        let at = (cy + FAR_MARGIN) * stride + cx + FAR_MARGIN;
        let block: [u8; 64] = std::array::from_fn(|k| source[at + k / 8 * stride + k % 8]);
        let mut surface: Surface = [0; WIDE_SPAN * WIDE_SPAN];
        let mut best = (u32::MAX, [0i32; 2]);
        for (left, up) in [(0, 0), (WIDE_SPAN, 0), (0, WIDE_SPAN), (WIDE_SPAN, WIDE_SPAN)] {
            wide_distances(&block, reference, at + up * stride + left - FAR_REACH * (stride + 1), stride, &mut surface);
            for (p, &distance) in surface.iter().enumerate() {
                let [dx, dy] = [left + p % WIDE_SPAN, up + p / WIDE_SPAN].map(|v| v as i32 - FAR_REACH as i32);
                let cost = distance as u32 + (dx.abs() + dy.abs()).min(8) as u32;
                let inside = |at: usize, d: i32, count: usize| at as i32 + d >= 0 && at as i32 + d + 8 <= count.max(8) as i32;
                if cost < best.0 && inside(cx, dx, across) && inside(cy, dy, down) {
                    best = (cost, [dx, dy]);
                }
            }
        }
        let vector = best.1.map(|v| (v * 4 * CELL as i32) as i16);
        // 1/4 그림에서 훑은 거리: 창 하나에서 ±64 화소
        let near = (WIDE_SPAN / 2 * SMALLER / CELL) as i32;
        (best.1.iter().any(|v| v.abs() >= near)).then(|| self.refine_region(x, y, 128, vector, &[32, 16, 8, 4]))
    }

    /// 구역 하나의 벡터를 걸음마다 여덟 이웃으로 다듬는다. 어긋남만 본다.
    fn refine_region(&self, x: usize, y: usize, size: usize, start: [i16; 2], steps: &[i16]) -> [i16; 2] {
        let (width, height, apart) = (self.reference.width, self.reference.height, if self.sparse { 64 } else { 32 });
        let windows: Vec<(usize, usize)> = (y..(y + size).min(height)).step_by(apart).flat_map(|y| (x..(x + size).min(width)).step_by(apart).map(move |x| (x, y))).filter(|&(x, y)| self.is_window_drawn(x, y)).collect();
        let distance = |vector: [i16; 2]| -> u32 {
            if !windows.iter().all(|&(x, y)| vector_in_range(width, height, x, y, 32, vector)) {
                return u32::MAX;
            }
            let (mut bytes, mut sums) = ([0u8; 32 * 32], [0u32; 16]);
            windows
                .iter()
                .map(|&(x, y)| {
                    let (at, stride) = self.reference.block(x, y, vector, 32, &mut bytes, 32);
                    block_distances(self.source.from(x, y), self.source.stride, at, stride, &mut sums);
                    sums.iter().sum::<u32>()
                })
                .sum()
        };
        if windows.is_empty() {
            return [0; 2];
        }
        let mut best = (distance(start), start);
        for &step in steps {
            let center = best.1;
            for (dx, dy) in AROUND {
                let vector = [center[0] + dx * step, center[1] + dy * step];
                let cost = distance(vector);
                if cost < best.0 {
                    best = (cost, vector);
                }
            }
        }
        best.1
    }

    fn search_cell(&self, cx: usize, cy: usize, base: [i16; 2], regions: [[i16; 2]; 2], window: [i16; 2], far: Option<[i16; 2]>) -> [i16; 2] {
        let (x, y) = (cx * CELL, cy * CELL);
        let (reference, from, stride) = (self.reference, self.source.from(x, y), self.source.stride);
        let fits = |vector: [i16; 2]| vector_in_range(reference.width, reference.height, x, y, CELL, vector);
        let raw = |vector: [i16; 2]| -> u32 {
            let mut block = [0u8; CELL * CELL];
            let (at, at_stride) = reference.block(x, y, vector, CELL, &mut block, CELL);
            byte_distance_16(from, stride, at, at_stride).iter().sum::<u32>()
        };
        let distance = |vector: [i16; 2]| -> f32 { raw(vector) as f32 + self.price * rough_bits(vector, base) };
        let mut best = (distance([0; 2]), [0i16; 2]);
        let consider = |vector: [i16; 2], best: &mut (f32, [i16; 2])| {
            if fits(vector) {
                let cost = distance(vector);
                if cost < best.0 {
                    *best = (cost, vector);
                }
            }
        };
        regions.into_iter().chain([window]).chain(far).for_each(|vector| consider(vector, &mut best));
        // 앞 장에서 찾은 같은 칸과 그 둘레의 벡터(32×32 마다 찾은 참조면 그 간격으로)
        let apart = if self.sparse { 2 } else { 1 };
        for (cx, cy) in [Some((cx, cy)), Some((cx + apart, cy)), cx.checked_sub(apart).map(|cx| (cx, cy)), Some((cx, cy + apart)), cy.checked_sub(apart).map(|cy| (cx, cy))].into_iter().flatten() {
            self.previous.cell(cx, cy).into_iter().for_each(|vector| consider(vector, &mut best));
        }
        self.walk(&mut best, &fits, &distance);
        // 정수 자리 다섯의 차 합에 꺾인 선을 맞춰(Shimizu · Okutomi 2001) 1/4 화소 자리 하나를 짚고, 거기서 1/4 화소 다이아몬드로 나아지는 동안
        // 걷는다(JVT-F017, 2002). 반화소에서 하나를 먼저 고르는 단계는 없다
        let center = best.1.map(|v| (v + 2) & !3);
        let ends = [[-4, 0], [4, 0], [0, -4], [0, 4]].map(|d: [i16; 2]| [center[0] + d[0], center[1] + d[1]]);
        if fits(center) && ends.iter().all(|&end| fits(end)) {
            let (middle, [left, right, up, down]) = (raw(center) as f32, ends.map(|end| raw(end) as f32));
            let shift = |a: f32, b: f32| {
                let rise = a.max(b) - middle;
                if rise > 0.0 { (2.0 * (a - b) / rise).round().clamp(-2.0, 2.0) as i16 } else { 0 }
            };
            consider([center[0] + shift(left, right), center[1] + shift(up, down)], &mut best);
        }
        for _ in 0..3 {
            let center = best.1;
            AROUND[..4].iter().for_each(|&(dx, dy)| consider([center[0] + dx, center[1] + dy], &mut best));
            if best.1 == center {
                break;
            }
        }
        best.1
    }

    /// 가장 나은 벡터에 가까운 정수 자리에서 나아지는 동안 네 이웃으로 걷는다.
    #[inline(always)]
    fn walk(&self, best: &mut (f32, [i16; 2]), fits: &impl Fn([i16; 2]) -> bool, distance: &impl Fn([i16; 2]) -> f32) {
        let start = best.1.map(|v| (v + 2) & !3);
        let mut here = if start == best.1 { *best } else if fits(start) { (distance(start), start) } else { return };
        for _ in 0..16 {
            let center = here.1;
            for (dx, dy) in [(0, -4), (-4, 0), (4, 0), (0, 4)] {
                let vector = [center[0] + dx, center[1] + dy];
                if fits(vector) {
                    let cost = distance(vector);
                    if cost < here.0 {
                        here = (cost, vector);
                    }
                }
            }
            if here.1 == center {
                break;
            }
        }
        if here.0 < best.0 {
            *best = here;
        }
    }

    /// 1/4 로 줄인 그림에서 32×32 화소 창을 ±64 화소 안의 모든 자리와 견준다.
    fn search_window(&self, x: usize, y: usize, surface: &mut Surface) {
        let reference = self.reference;
        let across = small_stride(reference.width);
        let (sx, sy) = (x.min(reference.width.saturating_sub(32)) / 4 + SMALL_MARGIN, y.min(reference.height.saturating_sub(32)) / 4 + SMALL_MARGIN);
        let block: [u8; 64] = std::array::from_fn(|k| self.source.small[(sy + k / 8) * across + sx + k % 8]);
        wide_distances(&block, &reference.small, (sy - WIDE_SPAN / 2) * across + sx - WIDE_SPAN / 2, across, surface);
    }
}

/// 가운데에서 먼 자리에 더하는 값 — 엇비슷하면 가운데에 가까운 쪽을 고른다.
const NEARER: Surface = {
    let (mut out, mut p) = ([0u16; WIDE_SPAN * WIDE_SPAN], 0);
    while p < out.len() {
        let away = (p % WIDE_SPAN).abs_diff(WIDE_SPAN / 2) + (p / WIDE_SPAN).abs_diff(WIDE_SPAN / 2);
        out[p] = if away < 8 { away as u16 } else { 8 };
        p += 1;
    }
    out
};

/// 어긋남이 가장 작은 자리의 벡터(같으면 앞선 자리).
fn lowest(surface: &Surface) -> [i16; 2] {
    let mut costs = *surface;
    costs.iter_mut().zip(&NEARER).for_each(|(cost, &nearer)| *cost = cost.saturating_add(nearer));
    let least = costs.iter().fold(u16::MAX, |least, &cost| least.min(cost));
    let p = costs.iter().position(|&cost| cost == least).unwrap_or(0);
    [p % WIDE_SPAN, p / WIDE_SPAN].map(|v| (v as i16 - WIDE_SPAN as i16 / 2) * 16)
}
