//! 가짜 모드(e2e 74 · 실제 프로세스 시험)의 캡쳐 원본 — 화면을 잡지 않고 BGRA 프레임을 코드로 그린다
//! (DOCS/remote-native-capture-design.md §3 "시험 무늬 원본"). e2e 는 뷰어 canvas 를 96×54 로 줄여 색 가짓수 · 채도 높은 점 ·
//! 해시를 잰다 — 위 2/3 는 색 막대 여덟 개가 왼쪽으로, 아래 1/3 은 색상환 띠가 오른쪽으로 흘러 세 판정을 넉넉히 넘는다.

/// testsrc 의 색 막대 순서(B, G, R): 흰 · 노랑 · 청록 · 초록 · 자홍 · 빨강 · 파랑 · 검정.
const TEST_PATTERN_BARS_BGR: [[u8; 3]; 8] = [[255, 255, 255], [0, 255, 255], [255, 255, 0], [0, 255, 0], [255, 0, 255], [0, 0, 255], [255, 0, 0], [0, 0, 0]];
/// 한 장마다 흐르는 픽셀 수. 1280 폭이면 막대 무늬는 320장(30fps 로 10.7초)마다 제자리에 온다 — e2e 의 1.2초 간격 세 번은 늘 다르다.
const TEST_PATTERN_BARS_STEP_PX: usize = 4;
const TEST_PATTERN_HUE_STEP_PX: usize = 8;

pub(crate) struct TestPatternSource {
    width: usize,
    height: usize,
    frame_index: usize,
    bgra: Vec<u8>,
    cursor_shape_sent: bool,
}

/// 첫 장 앞에 한 번 내는 커서 모양 — 실제 원본처럼 실행마다 지금 모양을 먼저 쓰는 동선을 relay_session · e2e 가 거친다.
pub(crate) fn test_pattern_cursor_shape() -> gpv_remote_core::flv::FlvCursorShape {
    // 4×4 의 검은 사각형에 흰 테두리, 핫스팟은 가운데쯤
    let rgba = (0..16).flat_map(|at| if matches!(at, 5 | 6 | 9 | 10) { [0, 0, 0, 255] } else { [255, 255, 255, 255] }).collect();
    gpv_remote_core::flv::FlvCursorShape { width: 4, height: 4, hot_x: 1, hot_y: 2, rgba }
}

impl TestPatternSource {
    pub(crate) fn new(width: u32, height: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self { width, height, frame_index: 0, bgra: vec![0; width * height * 4], cursor_shape_sent: false }
    }

    pub(crate) fn next_frame(&mut self) -> &[u8] {
        draw_test_pattern_bgra(&mut self.bgra, self.width, self.height, self.frame_index);
        self.frame_index += 1;
        &self.bgra
    }
}

// 기다리지 않는다 — 장 사이 간격은 `run_bgra_capture_with_openh264` 의 루프가 맞춘다. 같은 이름의 고유 메서드가 먼저 불리므로
// `next_frame()` 호출처(테스트)는 그대로다.
impl crate::native_capture::CaptureBgraSource for TestPatternSource {
    fn next_frame(&mut self, _wait_until: std::time::Instant) -> Result<Option<&[u8]>, i32> {
        Ok(Some(TestPatternSource::next_frame(self)))
    }

    fn take_cursor_shape(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        (!std::mem::replace(&mut self.cursor_shape_sent, true)).then(test_pattern_cursor_shape)
    }
}

/// 색상환 위의 자리 `position / span` 의 채도 · 명도 최대 색(B, G, R).
fn hue_bgr(position: usize, span: usize) -> [u8; 3] {
    let scaled = position * 6 * 255 / span.max(1);
    let (sector, rising) = (scaled / 255 % 6, (scaled % 255) as u8);
    let falling = 255 - rising;
    let (r, g, b) = match sector {
        0 => (255, rising, 0),
        1 => (falling, 255, 0),
        2 => (0, 255, rising),
        3 => (0, falling, 255),
        4 => (rising, 0, 255),
        _ => (255, 0, falling),
    };
    [b, g, r]
}

/// `bgra` 는 `width * height * 4` 바이트. 띠마다 한 줄만 계산하고 나머지 줄은 복사한다 — 디버그 빌드의 가짜 모드도 30fps 를 낸다.
pub(crate) fn draw_test_pattern_bgra(bgra: &mut [u8], width: usize, height: usize, frame_index: usize) {
    let row_bytes = width * 4;
    let bars_rows = height * 2 / 3;
    let bars_shift = frame_index * TEST_PATTERN_BARS_STEP_PX % width.max(1);
    let hue_shift = frame_index * TEST_PATTERN_HUE_STEP_PX % width.max(1);
    let mut paint_band = |rows: std::ops::Range<usize>, color_at: &dyn Fn(usize) -> [u8; 3]| {
        let Some(first) = rows.clone().next() else { return };
        let first_row = first * row_bytes;
        for (x, pixel) in bgra[first_row..first_row + row_bytes].chunks_exact_mut(4).enumerate() {
            let [b, g, r] = color_at(x);
            pixel.copy_from_slice(&[b, g, r, 255]);
        }
        for row in rows.skip(1) {
            bgra.copy_within(first_row..first_row + row_bytes, row * row_bytes);
        }
    };
    paint_band(0..bars_rows, &|x| TEST_PATTERN_BARS_BGR[(x + bars_shift) % width * TEST_PATTERN_BARS_BGR.len() / width]);
    paint_band(bars_rows..height, &|x| hue_bgr((x + width - hue_shift) % width, width));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// e2e 74 의 `SAMPLE_CANVAS` 와 같은 판정(96×54 로 줄여 채널마다 3비트로 센 색 가짓수 · 채도 높은 점 · 해시). 줄이기는
    /// 가장 가까운 점이다 — canvas 는 섞어 줄여 색이 더 늘 뿐이다.
    fn e2e_canvas_sample(bgra: &[u8], width: usize, height: usize) -> (usize, usize, u32) {
        let mut colors = std::collections::HashSet::new();
        let (mut saturated, mut hash) = (0, 0u32);
        for sample_y in 0..54 {
            for sample_x in 0..96 {
                let at = ((sample_y * height / 54) * width + sample_x * width / 96) * 4;
                let (b, g, r) = (u32::from(bgra[at]), u32::from(bgra[at + 1]), u32::from(bgra[at + 2]));
                colors.insert(((r >> 5) << 6) | ((g >> 5) << 3) | (b >> 5));
                if r.max(g).max(b) - r.min(g).min(b) > 120 {
                    saturated += 1;
                }
                hash = hash.wrapping_mul(31).wrapping_add(r * 7 + g * 13 + b * 17);
            }
        }
        (colors.len(), saturated, hash)
    }

    #[test]
    fn the_pattern_passes_the_e2e_picture_checks_with_room_to_spare() {
        let mut source = TestPatternSource::new(1280, 720);
        let mut hashes = Vec::new();
        for frame_index in 0..400 {
            let frame = source.next_frame();
            let (colors, saturated, hash) = e2e_canvas_sample(frame, 1280, 720);
            // e2e 의 문턱은 색 12가지 · 채도 높은 점 200/5184
            assert!(colors >= 36 && saturated >= 3_500, "frame {frame_index}: {colors} colors, {saturated} saturated");
            hashes.push(hash);
        }
        // 매 장 움직인다 — e2e 는 1.2초(30fps 로 36장) 간격 세 번이 전부 달라야 한다
        assert!(hashes.windows(2).all(|pair| pair[0] != pair[1]));
        for start in 0..hashes.len() - 72 {
            let three = [hashes[start], hashes[start + 36], hashes[start + 72]];
            assert!(three[0] != three[1] && three[1] != three[2] && three[0] != three[2], "frames {start} · +36 · +72");
        }
    }

    #[test]
    fn every_pixel_is_opaque_and_bands_hold_their_colors() {
        let (width, height) = (64, 30);
        let mut bgra = vec![0; width * height * 4];
        draw_test_pattern_bgra(&mut bgra, width, height, 0);
        assert!(bgra.chunks_exact(4).all(|pixel| pixel[3] == 255));
        let pixel = |x: usize, y: usize| bgra[(y * width + x) * 4..(y * width + x) * 4 + 3].to_vec();
        // 첫 장: 막대 띠는 흰색으로 시작해 검정으로 끝나고, 아래 띠는 빨강에서 시작한다
        assert_eq!((pixel(0, 0), pixel(width - 1, 19)), (vec![255, 255, 255], vec![0, 0, 0]));
        assert_eq!(pixel(0, 20), vec![0, 0, 255]);
        // 한 띠 안의 줄은 같다
        assert!((1..20).all(|y| pixel(13, y) == pixel(13, 0)) && (21..height).all(|y| pixel(13, y) == pixel(13, 20)));
    }

    #[test]
    fn tiny_and_odd_sizes_do_not_panic() {
        for (width, height) in [(2, 2), (2, 1), (1, 1), (3, 7), (800, 450)] {
            let mut source = TestPatternSource::new(width, height);
            for _ in 0..3 {
                assert_eq!(source.next_frame().len(), (width * height * 4) as usize);
            }
        }
    }
}
