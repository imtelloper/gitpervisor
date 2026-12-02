//! BGRA 프레임 축소 — 캡쳐 원본이 내보낼 크기(`--size`)가 화면보다 작을 때다(품질 사다리의 2/3 · 1/2, 뷰어 상자, 소프트웨어 인코더의
//! 상한 — DOCS/remote-native-capture-design.md §3 · §8 D4). 면적 평균(박스): 출력 한 점이 덮는 원본 넓이만큼 원본 점들을 섞는다 —
//! 가장 가까운 점 고르기처럼 1픽셀 획이 빠지지 않고, 겹선형처럼 큰 비율에서 점을 건너뛰지 않는다. 확대용이 아니다(1 보다 큰 비율은
//! 가장 가까운 점이 된다).
//!
//! 핫 루프는 디버그 빌드(최적화 0 — dev 앱 · e2e)에서도 버티게 단순하게 둔다: 한 점(u32 하나)의 네 바이트를 u64 의 16비트 칸
//! 넷에 펴서 곱셈 한 번으로 섞고(칸마다 가중치 합이 256 이라 255 × 256 + 128 < 65536 — 칸이 넘치지 않는다), 두 탭(2/3 · 1/2 축소는
//! 언제나 두 탭이다)은 한 루프에서 섞는다. 반복자 · 클로저 · 작은 함수 호출 없이 while 루프와 인덱스만 쓴다 — 최적화 0 에서는 그
//! 하나하나가 진짜 함수 호출이다(Vec 의 인덱스도 그렇다 — 첫 판은 1080p → 720p 한 장에 50ms 였다). 바이트마다 따로 섞으므로 채널의
//! 순서 · 엔디언과 상관이 없다.

/// 한 점의 가중치 합. 16비트 칸에 255 × 이 값이 들어가야 한다.
const BOX_WEIGHT_ONE: u64 = 256;
const BOX_LANE_MASK: u64 = 0x00ff_00ff_00ff_00ff;
/// 칸마다 0.5 — `>> 8` 의 반올림.
const BOX_LANE_ROUND: u64 = 0x0080_0080_0080_0080;
/// 한 점의 바이트 0 · 2 는 그 자리(칸 0 · 1)에, 바이트 1 · 3 은 24비트 올려 칸 2 · 3 에 편다.
const BOX_PIXEL_EVEN_BYTES: u64 = 0x00ff_00ff;
const BOX_PIXEL_ODD_BYTES: u64 = 0xff00_ff00;

/// 한 축의 탭: 출력 칸 `t` 는 `taps[spans[t].0..spans[t].1]` 의 (원본 칸, 가중치)를 섞는다. 칸마다 가중치 합이 `BOX_WEIGHT_ONE` 이다.
#[derive(Debug)]
struct BoxScaleTaps {
    spans: Vec<(usize, usize)>,
    taps: Vec<(usize, u64)>,
}

fn box_scale_taps(source: usize, target: usize) -> BoxScaleTaps {
    let mut spans = Vec::with_capacity(target);
    let mut taps = Vec::new();
    for t in 0..target {
        // 같은 눈금에서 원본 칸 s 는 [s × target, (s+1) × target), 출력 칸 t 는 [t × source, (t+1) × source) 를 덮는다 — 정수로 정확하다.
        let (from, to) = (t * source, (t + 1) * source);
        let start = taps.len();
        let (mut total, mut biggest) = (0, start);
        let mut s = from / target;
        while s * target < to {
            let overlap = to.min((s + 1) * target) - from.max(s * target);
            let weight = overlap as u64 * BOX_WEIGHT_ONE / source as u64;
            if weight > taps.get(biggest).map_or(0, |&(_, biggest_weight)| biggest_weight) {
                biggest = taps.len();
            }
            taps.push((s, weight));
            total += weight;
            s += 1;
        }
        // 버림으로 모자란 몫은 가장 무거운 칸에 — 합이 정확히 256 이어야 흰 화면이 흰색으로 남는다.
        taps[biggest].1 += BOX_WEIGHT_ONE - total;
        spans.push((start, taps.len()));
    }
    BoxScaleTaps { spans, taps }
}

/// 크기 한 쌍의 축소기 — 탭은 만들 때 한 번 계산하고, 프레임마다 `scale` 만 부른다.
pub(crate) struct BgraBoxScaler {
    source_width: usize,
    source_height: usize,
    target_width: usize,
    target_height: usize,
    columns: BoxScaleTaps,
    rows: BoxScaleTaps,
    /// 세로로 섞은 한 줄(원본 폭)의 칸들.
    row_lanes: Vec<u64>,
}

impl BgraBoxScaler {
    pub(crate) fn new(source_width: u32, source_height: u32, target_width: u32, target_height: u32) -> Self {
        let (source_width, source_height, target_width, target_height) = (source_width as usize, source_height as usize, target_width as usize, target_height as usize);
        Self {
            source_width,
            source_height,
            target_width,
            target_height,
            columns: box_scale_taps(source_width, target_width),
            rows: box_scale_taps(source_height, target_height),
            row_lanes: vec![0; source_width],
        }
    }

    /// `source` 는 원본 크기, `target` 은 출력 크기의 BGRA 화소(u32 하나 = 한 점, 행 간격 = 폭). 세로로 먼저 섞어 원본 폭의 한 줄을
    /// 만들고 그 줄을 가로로 섞는다 — 중간 그림 전체를 두지 않는다.
    pub(crate) fn scale(&mut self, source: &[u32], target: &mut [u32]) {
        assert_eq!(source.len(), self.source_width * self.source_height, "the source is not a {}x{} frame", self.source_width, self.source_height);
        assert_eq!(target.len(), self.target_width * self.target_height, "the target is not a {}x{} frame", self.target_width, self.target_height);
        // 슬라이스로 받아 둔다 — 최적화 0 에서 Vec 의 인덱스는 함수 호출(IndexMut)이고 슬라이스의 인덱스는 그렇지 않다.
        let lanes: &mut [u64] = &mut self.row_lanes;
        let (row_spans, row_taps): (&[(usize, usize)], &[(usize, u64)]) = (&self.rows.spans, &self.rows.taps);
        let (column_spans, column_taps): (&[(usize, usize)], &[(usize, u64)]) = (&self.columns.spans, &self.columns.taps);
        let (source_width, target_width) = (self.source_width, self.target_width);
        let mut ty = 0;
        while ty < self.target_height {
            let (row_taps_start, row_taps_end) = row_spans[ty];
            let (row0, weight0) = row_taps[row_taps_start];
            let (mut x, mut at0) = (0, row0 * source_width);
            if row_taps_end - row_taps_start == 1 {
                // 탭 하나는 가중치 256 이다 — 섞을 것 없이 편다.
                while x < source_width {
                    let p = source[at0] as u64;
                    lanes[x] = (p & BOX_PIXEL_EVEN_BYTES) | (p & BOX_PIXEL_ODD_BYTES) << 24;
                    x += 1;
                    at0 += 1;
                }
            } else if row_taps_end - row_taps_start == 2 {
                // 2/3 · 1/2 축소의 줄은 늘 이 경우다 — 반올림까지 한 루프에서 한다.
                let (row1, weight1) = row_taps[row_taps_start + 1];
                let mut at1 = row1 * source_width;
                while x < source_width {
                    let (p, q) = (source[at0] as u64, source[at1] as u64);
                    let sum = ((p & BOX_PIXEL_EVEN_BYTES) | (p & BOX_PIXEL_ODD_BYTES) << 24) * weight0 + ((q & BOX_PIXEL_EVEN_BYTES) | (q & BOX_PIXEL_ODD_BYTES) << 24) * weight1;
                    lanes[x] = (sum + BOX_LANE_ROUND) >> 8 & BOX_LANE_MASK;
                    x += 1;
                    at0 += 1;
                    at1 += 1;
                }
            } else {
                while x < source_width {
                    let p = source[at0] as u64;
                    lanes[x] = ((p & BOX_PIXEL_EVEN_BYTES) | (p & BOX_PIXEL_ODD_BYTES) << 24) * weight0;
                    x += 1;
                    at0 += 1;
                }
                let mut k = row_taps_start + 1;
                while k < row_taps_end {
                    let (row, weight) = row_taps[k];
                    let (mut x, mut at) = (0, row * source_width);
                    while x < source_width {
                        let p = source[at] as u64;
                        lanes[x] += ((p & BOX_PIXEL_EVEN_BYTES) | (p & BOX_PIXEL_ODD_BYTES) << 24) * weight;
                        x += 1;
                        at += 1;
                    }
                    k += 1;
                }
                // 반올림해 칸마다 0~255 로 — 가로로 섞을 때 칸이 넘치지 않는다.
                x = 0;
                while x < source_width {
                    lanes[x] = (lanes[x] + BOX_LANE_ROUND) >> 8 & BOX_LANE_MASK;
                    x += 1;
                }
            }
            let (mut tx, mut out) = (0, ty * target_width);
            while tx < target_width {
                let (column_taps_start, column_taps_end) = column_spans[tx];
                let (column0, weight0) = column_taps[column_taps_start];
                let mut sum = lanes[column0] * weight0;
                let mut k = column_taps_start + 1;
                while k < column_taps_end {
                    let (column, weight) = column_taps[k];
                    sum += lanes[column] * weight;
                    k += 1;
                }
                let pixel = (sum + BOX_LANE_ROUND) >> 8 & BOX_LANE_MASK;
                target[out] = (pixel as u32) | ((pixel >> 32) as u32) << 8;
                tx += 1;
                out += 1;
            }
            ty += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(width: usize, height: usize, bgra: [u8; 4]) -> Vec<u8> {
        bgra.repeat(width * height)
    }

    fn scaled(source: &[u8], (source_width, source_height): (u32, u32), (target_width, target_height): (u32, u32)) -> Vec<u8> {
        let source: Vec<u32> = source.chunks_exact(4).map(|pixel| u32::from_ne_bytes(pixel.try_into().unwrap())).collect();
        let mut target = vec![0; target_width as usize * target_height as usize];
        BgraBoxScaler::new(source_width, source_height, target_width, target_height).scale(&source, &mut target);
        target.into_iter().flat_map(u32::to_ne_bytes).collect()
    }

    #[test]
    fn every_output_cell_weighs_exactly_one_whatever_the_ratio() {
        for (source, target) in [(1920, 1280), (1080, 720), (3840, 2560), (2160, 1440), (1366, 910), (1920, 1366), (767, 766), (100, 100), (3840, 2), (1, 1), (2, 3), (640, 1280)] {
            let taps = box_scale_taps(source, target);
            assert_eq!(taps.spans.len(), target);
            for (t, &(start, end)) in taps.spans.iter().enumerate() {
                assert!(start < end, "{source}->{target}: cell {t} has no taps");
                assert_eq!(taps.taps[start..end].iter().map(|&(_, weight)| weight).sum::<u64>(), BOX_WEIGHT_ONE, "{source}->{target}: cell {t}");
                assert!(taps.taps[start..end].iter().all(|&(s, _)| s < source), "{source}->{target}: cell {t} reads past the source");
            }
        }
        // 2/3: 원본 세 칸 → 출력 두 칸, 가운데 칸은 반씩 나뉜다
        let two_thirds = box_scale_taps(3, 2);
        assert_eq!(two_thirds.taps, [(0, 171), (1, 85), (1, 85), (2, 171)]);
        // 1/2: 두 칸을 반씩
        assert_eq!(box_scale_taps(4, 2).taps, [(0, 128), (1, 128), (2, 128), (3, 128)]);
    }

    #[test]
    fn a_solid_screen_stays_the_same_colour() {
        let colour = [17, 200, 255, 0];
        for (source, target) in [((1920, 1080), (1280, 720)), ((1920, 1080), (960, 540)), ((1366, 768), (910, 512)), ((2560, 1600), (1706, 1066))] {
            let frame = solid_frame(source.0 as usize, source.1 as usize, colour);
            assert!(scaled(&frame, source, target).chunks_exact(4).all(|pixel| pixel == colour), "{source:?} -> {target:?}");
        }
    }

    #[test]
    fn a_half_scale_averages_two_by_two_blocks() {
        // 검정 · 흰 바둑판 → 128 회색, 채널마다 따로
        let mut frame = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                frame.extend(if (x + y) % 2 == 0 { [0, 0, 0, 0] } else { [255, 100, 10, 255] });
            }
        }
        let half = scaled(&frame, (4, 4), (2, 2));
        assert!(half.chunks_exact(4).all(|pixel| pixel == [128, 50, 5, 128]), "{half:?}");
    }

    #[test]
    fn a_one_pixel_line_never_vanishes() {
        // 가장 가까운 점 고르기는 2/3 축소에서 세 줄 중 한 줄을 버린다 — 글자의 세로 획이 사라진다. 박스는 어느 자리의 선이든 남긴다.
        let (width, height) = (24, 6);
        for line_x in 0..width {
            let mut frame = solid_frame(width, height, [0, 0, 0, 0]);
            for y in 0..height {
                frame[(y * width + line_x) * 4..][..4].copy_from_slice(&[255, 255, 255, 255]);
            }
            let small = scaled(&frame, (width as u32, height as u32), (16, 4));
            let brightest = small.chunks_exact(4).map(|pixel| pixel[0]).max().unwrap();
            assert!(brightest >= 80, "a line at x={line_x} faded to {brightest}");
            // 선 밖까지 번지지 않는다: 밝은 칸은 많아야 두 칸
            let lit_columns = (0..16).filter(|&x| small[x * 4] > 0).count();
            assert!((1..=2).contains(&lit_columns), "a line at x={line_x} lit {lit_columns} columns");
        }
    }

    #[test]
    fn the_same_size_is_a_copy() {
        let frame: Vec<u8> = (0..40 * 30 * 4).map(|at| (at * 7 % 251) as u8).collect();
        assert_eq!(scaled(&frame, (40, 30), (40, 30)), frame);
    }

    /// 한 장 축소의 ms — 디버그 빌드(이 크레이트의 dev 프로필)에서 잰다:
    /// `cargo test -p gpv-remote-agent --lib -- --ignored --nocapture box_scaling_time`
    #[test]
    #[ignore = "timing — run by hand"]
    fn box_scaling_time() {
        for (source, target) in [((1920u32, 1080u32), (1280u32, 720u32)), ((3840, 2160), (2560, 1440)), ((1920, 1080), (960, 540))] {
            let frame: Vec<u32> = (0..source.0 as usize * source.1 as usize).map(|at| (at as u32).wrapping_mul(0x9e37_79b9)).collect();
            let mut out = vec![0; target.0 as usize * target.1 as usize];
            let mut scaler = BgraBoxScaler::new(source.0, source.1, target.0, target.1);
            let mut times: Vec<std::time::Duration> = (0..15)
                .map(|_| {
                    let started = std::time::Instant::now();
                    scaler.scale(&frame, &mut out);
                    started.elapsed()
                })
                .collect();
            times.sort();
            println!("  {}x{} -> {}x{}: p50 {:?}, min {:?}, max {:?}", source.0, source.1, target.0, target.1, times[times.len() / 2], times[0], times[times.len() - 1]);
        }
    }
}
