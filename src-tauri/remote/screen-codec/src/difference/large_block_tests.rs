//! 큰 블록 프로필(gsc3)이 장 사이에 이어 쓰는 상태의 시험. 참조 · 탐색용 사본 · 원본을 바뀐 칸만 고치므로, 하나라도 빠뜨리면 오류가 아니라
//! 조용히 어긋난 그림(부호기와 복호기가 다름)이나 스레드 수 · 이력에 따라 다른 바이트가 된다.

use super::*;

struct Noise(u64);
impl Noise {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
}

/// 사진 결: 번지는 색 + 옅은 잡음. `(u, v)` 를 옮기면 그림이 움직인다.
fn photo(u: usize, v: usize) -> u32 {
    let grain = (u.wrapping_mul(374_761_393) ^ v.wrapping_mul(668_265_263)).wrapping_mul(2_246_822_519) >> 40 & 7;
    let wave = |a: usize, b: usize| (128.0 + 100.0 * ((u * a + v * b) as f32 / 97.0).sin()) as usize + grain;
    (wave(5, 3) << 16 | wave(2, 7) << 8 | wave(4, 1)) as u32
}

/// 한 장에 화면을 몇 군데 고친다: 움직이는 사진 창 · 글자 · 스크롤 · 화면 안 복사 · 흐려지기 · 잡음 · 그대로.
fn change(screen: &mut [u32], width: usize, height: usize, frame: usize, noise: &mut Noise) {
    for _ in 0..noise.below(4) {
        let (w, h) = (1 + noise.below(width), 1 + noise.below(height));
        let (x0, y0) = (noise.below(width - w + 1), noise.below(height - h + 1));
        let kind = noise.below(8);
        let before = screen.to_vec();
        let shift = (noise.below(9), noise.below(9));
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                let at = y * width + x;
                screen[at] = match kind {
                    0..=2 => photo(x + frame * shift.0, y + frame * shift.1),
                    3 => if (x / 2 + y / 3 * 7 + shift.0) % 5 == 0 { 0x203040 } else { 0xfaf8f6 },
                    4 => before[(y + shift.1).min(height - 1) * width + x],
                    5 => before[(y0 + (y - y0) / 2) * width + x0 + (x - x0) / 2],
                    6 => before[at] >> 1 & 0x7f7f7f,
                    _ => noise.below(1 << 24) as u32,
                };
            }
        }
    }
}

/// 무작위 스트림 하나: 장마다 복호기의 화면이 부호기와 같고, 이어 쓴 상태가 새로 만든 것과 같다. 바이트와, 시험이 지난 자리의 수(칸 일부만 변환인 장 ·
/// 참조 넷인 장)를 돌려준다.
fn random_stream(seed: u64, threads: usize) -> (Vec<Vec<u8>>, [usize; 2]) {
    let mut noise = Noise(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (width, height) = (8 * (2 + noise.below(50)), 8 * (2 + noise.below(40)));
    let mut encoder = DifferenceEncoder::with_threads(width, height, EncoderThreads::new(threads), ScreenCodecProfile::LargeBlock);
    let mut decoder = DifferenceDecoder::new(width, height, ScreenCodecProfile::LargeBlock).unwrap();
    let mut screen: Vec<u32> = (0..width * height).map(|at| if seed % 3 == 0 { photo(at % width, at / width) } else { 0xf0f0f0 }).collect();
    let (mut stream, mut seen) = (Vec::new(), [0; 2]);
    for frame in 0..24 {
        change(&mut screen, width, height, frame, &mut noise);
        encoder.set_quality([0, 1, 8, 24, 32, 40, 48, 63][noise.below(8)]);
        if noise.below(12) == 0 {
            encoder.request_reset();
        }
        let mut out = Vec::new();
        if encoder.encode(&screen, &mut out) != EncodedScreenFrame::Unchanged {
            decoder.decode(&out).unwrap_or_else(|e| panic!("seed {seed} {width}x{height} frame {frame}: {e}"));
        }
        assert!(decoder.canvas() == encoder.canvas(), "seed {seed} {width}x{height} frame {frame}");
        let (TransformEncoder::LargeBlock(large), Some(TransformDecoder::LargeBlock(layer))) = (&encoder.core.transform, decoder.core.as_ref().map(|core| &core.transform)) else {
            panic!("the large block profile uses the large block layer")
        };
        let what = format!("seed {seed} {width}x{height} frame {frame}");
        large.audit(&encoder.core.target, width, &what);
        layer.audit(&what);
        if !out.is_empty() && encoder.transform.contains(&true) {
            seen[0] += encoder.transform.contains(&false) as usize;
            seen[1] += (layer.references.len() == 4) as usize;
        }
        stream.push(out);
    }
    (stream, seen)
}

#[test]
fn random_streams_keep_the_carried_state_right_and_the_same_bytes_at_any_thread_count() {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let next = std::sync::atomic::AtomicU64::new(0);
    let seen = Mutex::new([0; 2]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed >= 48 {
                    return;
                }
                let one = random_stream(seed, 1);
                assert!(one == random_stream(seed, 2 + seed as usize % 5), "seed {seed}: the thread count changed the bitstream");
                seen.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().zip(one.1).for_each(|(sum, one)| *sum += one);
            });
        }
    });
    let [partial, four_references] = seen.into_inner().unwrap();
    assert!(partial > 100 && four_references > 100, "{partial} frames with a partial mask, {four_references} with four references");
}

/// 정한 뒤에 거절한 매크로블록은 칸이 마스크에서 빠지고 화면에 그대로 남는다. 나머지는 복호기도 똑같이 그린다. 모두 거절하면 그릴 칸이 없다.
#[test]
fn macroblocks_refused_after_the_decision_stay_untouched() {
    let (width, height, step) = (96, 64, 64);
    let threads = EncoderThreads::new(2);
    let target: Vec<u32> = (0..width * height).map(|at| photo(at % width, at / width)).collect();
    let everything = vec![true; width / 16 * (height / 16)];
    let coded = vec![true; width / 8 * (height / 8)];
    for refused in [1, 4, usize::MAX] {
        let mut encoder = LargeBlockEncoder::new(width, height).unwrap();
        let mut mask = everything.clone();
        encoder.look(&target, width, &everything, &threads);
        encoder.search_nearest(&mask, step, &threads);
        encoder.decide(step, &mut mask, &|block, cells, bits| {
            assert!(cells == 15 && bits > 0.0, "macroblock {block}: cells {cells:b}, {bits} bits");
            block != refused && refused != usize::MAX
        }, &threads);
        let block_of = |cell: usize| cell / 6 / 2 * 3 + cell % 6 / 2;
        assert!(mask.iter().enumerate().all(|(cell, &drawn)| drawn == (block_of(cell) != refused && refused != usize::MAX)), "{refused}: {mask:?}");
        if refused == usize::MAX {
            continue;
        }
        let (mut screen, mut shown) = (vec![0x80_8080; width * height], vec![0x80_8080; width * height]);
        let bytes = encoder.encode(step, &mask, Some(Screen { pixels: &mut screen, width, coded: &coded }), &threads, &threads.lane_beside());
        let mut layer = LargeBlockLayer::new(width, height).unwrap();
        layer.decode(&bytes, step, &mask, Some(Screen { pixels: &mut shown, width, coded: &coded })).unwrap_or_else(|_| panic!("{refused}: refused stream"));
        assert!(screen == shown, "{refused}: the decoder drew something else");
        let untouched = |at: usize| block_of(at / width / 16 * 6 + at % width / 16) == refused;
        assert!(screen.iter().enumerate().all(|(at, &pixel)| !untouched(at) || pixel == 0x80_8080), "{refused}: a refused macroblock was drawn");
    }
}
