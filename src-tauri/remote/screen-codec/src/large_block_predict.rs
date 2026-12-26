//! 큰 블록 변환층의 그림과 예측: 앞 장에서 옮겨 오기, 두 예측의 평균, 밝기 보상, 화면내.

use crate::large_block_coefficients::Corrupt;
use crate::large_block_kernels::{average_blocks, interpolate, interpolate_linear, scale_block, SAMPLE_MAX};
use crate::large_block_syntax::{Leaf, Motion, Weight, BLOCK, CELL, VECTOR_COMPONENT_MAX};
use crate::structure_layer::{for_each_run, run_busy_pieces, JobRunner};
use crate::transform_kernels::{rgb_row_to_ycbcr, ycbcr_row_to_rgb};

/// 그림 둘레에 가장자리 화소를 늘여 둔 폭. 벡터는 블록이 `VECTOR_OUTSIDE_REACH` 까지 나가게 하고, 보간이 넷을 더 읽는다.
pub(crate) const MARGIN: usize = 80;
pub(crate) const VECTOR_OUTSIDE_REACH: usize = 72;

/// YCbCr 그림 한 장: 세 평면 모두 전 해상도, ×4 화소(0 ..= `SAMPLE_MAX`), 색은 512 가 무채색이다. 둘레에 여백이 있다.
#[derive(Clone)]
pub(crate) struct Picture {
    pub(crate) planes: [Vec<i16>; 3],
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) stride: usize,
}

/// 색 평면의 무채색.
pub(crate) const NEUTRAL: i16 = 512;

impl Picture {
    /// `width` · `height` 는 16 의 배수다.
    pub(crate) fn new(width: usize, height: usize) -> Result<Picture, String> {
        let stride = width + 2 * MARGIN;
        let plane = || crate::try_filled_vec(stride * (height + 2 * MARGIN), 0i16, "a large block picture");
        Ok(Picture { planes: [plane()?, plane()?, plane()?], width, height, stride })
    }

    #[inline(always)]
    pub(crate) fn at(&self, x: usize, y: usize) -> usize {
        (y + MARGIN) * self.stride + x + MARGIN
    }

    /// 그림을 `rows` 줄 높이의 띠로 나눈다. 띠는 양옆 여백까지의 온 줄이고, 위 · 아래 여백은 뺀다.
    pub(crate) fn strips(&mut self, rows: usize) -> impl Iterator<Item = [&mut [i16]; 3]> {
        let (stride, height) = (self.stride, self.height);
        let [luma, cb, cr] = self.planes.each_mut().map(|plane| plane[MARGIN * stride..][..height * stride].chunks_mut(rows * stride));
        luma.zip(cb).zip(cr).map(|((luma, cb), cr)| [luma, cb, cr])
    }

    /// 화면(0x00RRGGBB, 줄 간격 `width`)에서 `cells` 의 16×16 칸들을 읽는다. 화면은 8 의 배수라 칸 안에서 끝날 수 있다 — 가장자리 화소를 되풀이한다.
    /// 여백은 `extend` 가 맞춘다.
    pub(crate) fn load(&mut self, screen: &[u32], width: usize, cells: &[bool], run_jobs: JobRunner<'_>) {
        let (across, stride, last) = (self.width / CELL, self.stride, screen.len() / width - 1);
        run_busy_pieces(self.strips(CELL), |cy| cells[cy * across..][..across].contains(&true), run_jobs, &|cy, planes| {
            for_each_run(&cells[cy * across..][..across], |first, count| {
                for y in 0..CELL {
                    let line = &screen[(cy * CELL + y).min(last) * width..][..width];
                    for x in (first..first + count).map(|cx| cx * CELL) {
                        let pixels: [u32; CELL] = line.get(x..x + CELL).and_then(|inside| inside.try_into().ok()).unwrap_or_else(|| std::array::from_fn(|k| line[(x + k).min(width - 1)]));
                        let [luma, cb, cr] = planes.each_mut().map(|plane| plane[y * stride + MARGIN + x..].first_chunk_mut::<CELL>().expect("sixteen pixels"));
                        rgb_row_to_ycbcr(&pixels, [luma, &mut *cb, &mut *cr]);
                        cb.iter_mut().chain(cr).for_each(|v| *v += NEUTRAL);
                    }
                }
            });
        });
    }

    /// `changed` 칸이 그림의 가장자리에 닿은 곳만 여백을 `reach` 화소까지 다시 늘인다.
    pub(crate) fn extend(&mut self, changed: &[bool], reach: usize, run_jobs: JobRunner<'_>) {
        let (stride, across, rows) = (self.stride, self.width / CELL, self.height * self.stride);
        let row = |cy: usize| &changed[cy * across..][..across];
        run_busy_pieces(self.strips(CELL), |cy| row(cy)[0] || row(cy)[across - 1], run_jobs, &|cy, planes| {
            for line in planes.iter_mut().flat_map(|plane| plane.chunks_exact_mut(stride)) {
                let (first, last) = (line[MARGIN], line[stride - MARGIN - 1]);
                if row(cy)[0] {
                    line[MARGIN - reach..MARGIN].fill(first);
                }
                if row(cy)[across - 1] {
                    line[stride - MARGIN..][..reach].fill(last);
                }
            }
        });
        // 위 · 아래는 양옆 여백까지의 온 줄을 베낀다
        let [top, bottom] = [&changed[..across], &changed[changed.len() - across..]].map(|row| row.contains(&true));
        let ends = self.planes.iter_mut().flat_map(|plane| {
            let (above, rest) = plane.split_at_mut(MARGIN * stride);
            let (inside, below) = rest.split_at_mut(rows);
            let inside = &*inside;
            [(top, &mut above[(MARGIN - reach) * stride..], &inside[..stride]), (bottom, &mut below[..reach * stride], &inside[rows - stride..])]
        });
        run_busy_pieces(ends.filter(|end| end.0), |_| true, run_jobs, &|_, (_, lines, edge)| lines.chunks_exact_mut(stride).for_each(|line| line.copy_from_slice(edge)));
    }
}

/// 세 평면의 이어진 한 줄을 화면 화소로 적는다(색은 `NEUTRAL` 이 무채색).
pub(crate) fn put_screen_pixels([luma, cb, cr]: [&[i16]; 3], out: &mut [u32]) {
    const PART: usize = 128;
    for (((out, luma), cb), cr) in out.chunks_mut(PART).zip(luma.chunks(PART)).zip(cb.chunks(PART)).zip(cr.chunks(PART)) {
        let centered = |from: &[i16]| {
            let mut to = [0i16; PART];
            to.iter_mut().zip(from).for_each(|(to, from)| *to = from - NEUTRAL);
            to
        };
        let n = out.len();
        ycbcr_row_to_rgb(luma, &centered(cb)[..n], &centered(cr)[..n], out);
    }
}

/// 고른 칸과 그 여덟 이웃.
pub(crate) fn widen(cells: &[bool], across: usize) -> Vec<bool> {
    let mut rows = vec![false; cells.len()];
    for (wide, row) in rows.chunks_exact_mut(across).zip(cells.chunks_exact(across)) {
        for x in 0..across {
            wide[x] = row[x] || (x > 0 && row[x - 1]) || (x + 1 < across && row[x + 1]);
        }
    }
    (0..cells.len()).map(|at| rows[at] || (at >= across && rows[at - across]) || (at + across < cells.len() && rows[at + across])).collect()
}

/// `cells` 의 칸들도 고른 것으로 친다.
pub(crate) fn mark(to: &mut [bool], cells: &[bool]) {
    to.iter_mut().zip(cells).for_each(|(to, &cell)| *to |= cell);
}

/// 문법이 실을 수 있는 벡터이고, (x, y)의 `size` 블록이 그만큼 옮겨 가도 여백 안인가.
#[inline(always)]
pub(crate) fn vector_in_range(width: usize, height: usize, x: usize, y: usize, size: usize, vector: [i16; 2]) -> bool {
    let inside = |at: usize, component: i16, length: usize| {
        let to = at as isize + (component >> 2) as isize;
        (component as i32).abs() <= VECTOR_COMPONENT_MAX && to >= -(VECTOR_OUTSIDE_REACH as isize) && to + size as isize <= (length + VECTOR_OUTSIDE_REACH) as isize
    };
    inside(x, vector[0], width) && inside(y, vector[1], height)
}

/// 벡터 하나의 예측 블록. 벡터가 `vector_in_range` 안이라야 한다.
#[inline(always)]
pub(crate) fn predict_motion(reference: &Picture, plane: usize, x: usize, y: usize, size: usize, vector: [i16; 2], out: &mut [i16], stride: usize) {
    let at = reference.at(x, y) as isize + (vector[1] >> 2) as isize * reference.stride as isize + (vector[0] >> 2) as isize;
    let phase = [(vector[0] & 3) as usize, (vector[1] & 3) as usize];
    let (from, at) = (&reference.planes[plane], at as usize);
    if plane == 0 {
        interpolate(from, at, reference.stride, phase, size, size, out, stride);
    } else {
        // 색은 쌍선형이다: 8탭을 걸어도 크기가 1% 안에서 줄 뿐인데 뷰어의 복호 시간이 8% 는다
        interpolate_linear(from, at, reference.stride, phase, size, size, out, stride);
    }
}

/// 밝기 보상의 (배율, 더하기): 값 = (화소 · 배율 + 더하기) >> 6. 색은 무채색을 가운데로 같은 배율만 건다.
#[inline(always)]
pub(crate) fn weight_terms(weight: Weight, plane: usize) -> (i16, i16) {
    let scale = 64 + weight.scale as i16;
    (scale, if plane == 0 { weight.add as i16 * 256 + 32 } else { (64 - scale) * 512 + 32 })
}

/// 화면간 조각의 예측 평면 하나를 `out`(줄 간격 = 조각 한 변)에 만든다.
pub(crate) fn predict_inter(references: &[&Picture], leaf: &Leaf, x: usize, y: usize, plane: usize, out: &mut [i16]) {
    let size = leaf.size();
    let one = |motion: Motion, out: &mut [i16]| predict_motion(references[motion.reference as usize], plane, x, y, size, motion.vector, out, size);
    one(leaf.motions[0], out);
    if leaf.predictions == 2 {
        let mut second = [0; BLOCK * BLOCK];
        one(leaf.motions[1], &mut second);
        average_blocks(out, &second, size * size);
    }
    if let Some(weight) = leaf.weight {
        let (scale, add) = weight_terms(weight, plane);
        scale_block(out, size * size, scale, add);
    }
}

/// 벡터가 모두 그림(과 여백) 안을 가리키나.
pub(crate) fn check_motions(width: usize, height: usize, leaf: &Leaf, x: usize, y: usize) -> Result<(), Corrupt> {
    let fits = |motion: &Motion| vector_in_range(width, height, x, y, leaf.size(), motion.vector);
    if leaf.motions[..leaf.predictions as usize].iter().all(fits) {
        Ok(())
    } else {
        Err(Corrupt("a vector points outside the picture"))
    }
}

/// 최소제곱 기울기 = 2 · Σ (2i − n + 1) · p_i / Σ (2i − n + 1)², 분모는 n(n² − 1) / 3 이다. 2^33 / 분모를 n = 8 · 16 · 32 · 64 마다.
const SLOPE_SCALE: [i64; 4] = [slope_scale(8), slope_scale(16), slope_scale(32), slope_scale(64)];
const fn slope_scale(n: i64) -> i64 {
    let squares = n * (n * n - 1) / 3;
    ((1 << 33) + squares / 2) / squares
}

/// 화면내 예측: 조각 바로 위 한 줄과 바로 왼쪽 한 줄만 본다(TML-1, 1999 의 가로 · 세로 · DC 와 Telenor 의 16×16 평면 맞춤, 2000).
/// 없는 이웃은 512 로 본다. 방식 3 은 두 줄의 평균과 줄마다의 최소제곱 기울기로 그린 평면이다.
pub(crate) fn predict_intra(direction: u8, above: Option<&[i16]>, left: Option<&[i16]>, size_log2: usize, out: &mut [i16], stride: usize) {
    const NOTHING: [i16; 64] = [512; 64];
    let n = 1usize << size_log2;
    let (above, left) = (&above.unwrap_or(&NOTHING)[..n], &left.unwrap_or(&NOTHING)[..n]);
    let rows = out.chunks_mut(stride).take(n);
    let sum: i32 = above.iter().chain(left).map(|&v| v as i32).sum();
    match direction {
        0 => {
            let mean = ((sum + n as i32) >> (size_log2 + 1)) as i16;
            rows.for_each(|row| row[..n].fill(mean));
        }
        1 => rows.zip(left).for_each(|(row, &v)| row[..n].fill(v)),
        2 => rows.for_each(|row| row[..n].copy_from_slice(above)),
        _ => {
            let slope = |line: &[i16]| {
                let moment: i64 = line.iter().enumerate().map(|(i, &v)| (2 * i as i64 + 1 - n as i64) * v as i64).sum();
                // 1/2^16 단위
                (moment * SLOPE_SCALE[size_log2 - 3]) >> 16
            };
            let (across, down) = (slope(above), slope(left));
            // 1/2^16 단위: 평균 + 기울기 · (자리 − 가운데), 가운데 = (n − 1) / 2
            let mean = ((sum as i64) << 16) >> (size_log2 + 1);
            for (y, row) in rows.enumerate() {
                let mut value = mean + (down * (2 * y as i64 + 1 - n as i64) - across * (n as i64 - 1)) / 2 + (1 << 15);
                for v in &mut row[..n] {
                    *v = (value >> 16).clamp(0, SAMPLE_MAX as i64) as i16;
                    value += across;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 평면으로 채운 이웃에서 방식 3 은 그 평면을 그대로 잇는다. 나머지 방식은 정의 그대로다.
    #[test]
    fn vectors_beyond_the_grammar_are_out_of_range_on_a_wide_picture() {
        let far = VECTOR_COMPONENT_MAX as i16;
        for (vector, fits) in [(far, true), (far + 1, false)] {
            assert_eq!(vector_in_range(8192, 8192, 0, 0, 32, [vector, 0]), fits);
            assert_eq!(vector_in_range(8192, 8192, 0, 0, 32, [0, vector]), fits);
            assert_eq!(vector_in_range(8192, 8192, 8160, 8160, 32, [-vector, -vector]), fits);
        }
    }

    #[test]
    fn intra_directions_continue_their_neighbours() {
        for size_log2 in 3..=6 {
            let n = 1usize << size_log2;
            for (gx, gy) in [(0, 0), (3, 0), (0, -4), (2, 5), (-3, 1)] {
                let value = |x: i32, y: i32| 500 + gx * (x - n as i32 / 2) + gy * (y - n as i32 / 2);
                // 두 줄의 평균이 가운데의 값이 되게 이웃 줄도 가운데 열 · 줄에서 잰다
                let above: Vec<i16> = (0..n as i32).map(|x| value(x, n as i32 / 2).clamp(0, 1023) as i16).collect();
                let left: Vec<i16> = (0..n as i32).map(|y| value(n as i32 / 2, y).clamp(0, 1023) as i16).collect();
                let mut out = vec![0; n * n];
                predict_intra(3, Some(&above), Some(&left), size_log2, &mut out, n);
                for y in 0..n {
                    for x in 0..n {
                        let want = value(x as i32, y as i32);
                        if (0..=1023).contains(&want) && above.iter().chain(&left).all(|&v| v > 0 && v < 1023) {
                            assert!((out[y * n + x] as i32 - want).abs() <= 3, "{n}: {gx} {gy} ({x}, {y}) {} {want}", out[y * n + x]);
                        }
                    }
                }
                predict_intra(1, Some(&above), Some(&left), size_log2, &mut out, n);
                assert!((0..n * n).all(|i| out[i] == left[i / n]));
                predict_intra(2, Some(&above), Some(&left), size_log2, &mut out, n);
                assert!((0..n * n).all(|i| out[i] == above[i % n]));
            }
            let mut out = vec![0; n * n];
            predict_intra(0, None, None, size_log2, &mut out, n);
            assert!(out.iter().all(|&v| v == 512));
        }
    }
}
