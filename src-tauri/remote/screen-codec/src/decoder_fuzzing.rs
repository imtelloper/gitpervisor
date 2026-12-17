//! 디코더 퍼징(손으로 돌린다) — 진짜 스트림을 비트 뒤집기 · 바이트 끼우기 · 지우기 · 자르기 · 다른 장 붙이기로 망가뜨려 디코더에 넣는다.
//! 패닉하면 실패, 망가진 장과 멀쩡한 장의 디코드 시간 최댓값을 따로 찍는다(적대적 입력이 멀쩡한 장보다 디코더를 오래 붙잡을 수 있는지).
//!   CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true cargo test --release --lib decoder_fuzzing -- --ignored --nocapture
//! GSC_FUZZ_CASES = 작은 그림의 경우 수(기본 10000). 1080p 는 그 1/50, 2560x1600(기둥 둘) · 4K(기둥 넷)는 1/200 만큼 돈다(한 번이 길다).
//! 작은 그림은 기둥 하나와 넷 두 벌이다 — 기둥 길이 머리 · 일부만 초기화 장도 망가뜨린다.

use crate::*;
use std::time::Instant;

struct FuzzNoise(u64);
impl FuzzNoise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// 글자 · 사진 조각 · 움직이는 창이 섞인 장면을 눈금을 바꿔 가며 부호화한 (스트림 머리, 장들). `columns` 가 없으면 크기로 고른다.
fn fuzz_seed_stream(width: u32, height: u32, qualities: &[u8], columns: Option<usize>) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut encoder = match columns {
        Some(columns) => ScreenEncoder::new_with_columns(width, height, 4, columns).unwrap(),
        None => ScreenEncoder::new(width, height, 4).unwrap(),
    };
    let mut frames = Vec::new();
    for (index, &quality) in qualities.iter().enumerate() {
        encoder.set_quality(quality);
        let t = index as u32;
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let photo = x > width / 3 && y > height / 4;
                let value = if photo { (x * 5 + y * 3 + t * 7 + (x * y) / 17) % 256 } else if (x / 2 + y / 3 + t) % 7 == 0 { 0x20 } else { 0xf0 };
                bgra.extend([value as u8, (value * 3 % 256) as u8, (value / 2 + x % 64) as u8, 0xff]);
            }
        }
        let mut frame = Vec::new();
        if encoder.encode_bgra(&bgra, &mut frame).unwrap() != EncodedScreenFrame::Unchanged {
            frames.push(frame);
        }
    }
    (encoder.stream_header(), frames)
}

fn mutate(frame: &[u8], other: &[u8], noise: &mut FuzzNoise) -> Vec<u8> {
    let mut out = frame.to_vec();
    for _ in 0..1 + noise.below(4) {
        match noise.below(6) {
            0 if !out.is_empty() => {
                let at = noise.below(out.len());
                out[at] ^= 1 << noise.below(8);
            }
            1 if !out.is_empty() => {
                let at = noise.below(out.len());
                out[at] = noise.next() as u8;
            }
            2 => {
                let at = noise.below(out.len() + 1);
                out.insert(at, noise.next() as u8);
            }
            3 if !out.is_empty() => {
                let at = noise.below(out.len());
                out.remove(at);
            }
            4 => out.truncate(noise.below(out.len() + 1)),
            _ => {
                let at = noise.below(out.len() + 1);
                let from = noise.below(other.len() + 1);
                out.splice(at.., other[from..].iter().copied());
            }
        }
    }
    out
}

/// 망가뜨린 장을 받은 디코더 상태 그대로 다음 장(망가지지 않은 것 · 망가진 것)을 계속 넣는다 — 오류 뒤 상태도 시험한다.
/// 돌려주는 것: (거절된 장 수, 망가진 장의 최장 ms, 망가지지 않은 장의 최장 ms)
fn fuzz_stream(header: &[u8], frames: &[Vec<u8>], cases: usize, seed: u64) -> (usize, f64, f64) {
    let mut noise = FuzzNoise(seed);
    let (mut refused, mut slowest_broken, mut slowest_intact) = (0, 0f64, 0f64);
    for _ in 0..cases {
        let mut decoder = ScreenDecoder::new(header).unwrap();
        let broken_at = noise.below(frames.len());
        for (index, frame) in frames.iter().enumerate() {
            let broken = index == broken_at;
            let input = if broken { mutate(frame, &frames[noise.below(frames.len())], &mut noise) } else { frame.clone() };
            let started = Instant::now();
            let result = decoder.decode(&input);
            let ms = started.elapsed().as_secs_f64() * 1e3;
            let slowest = if broken { &mut slowest_broken } else { &mut slowest_intact };
            *slowest = slowest.max(ms);
            if result.is_err() {
                refused += 1;
            }
            if index > broken_at && noise.below(2) == 0 {
                break;
            }
        }
    }
    (refused, slowest_broken, slowest_intact)
}

#[test]
#[ignore]
fn decoder_fuzzing_never_panics_and_reports_the_slowest_frame() {
    let cases: usize = std::env::var("GSC_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    for (width, columns, seed) in [(160, 1, 0x5eed_0001), (320, 4, 0x5eed_0003)] {
        let (header, frames) = fuzz_seed_stream(width, 96, &[0, 0, 24, 24, 48, 8, 63, 0], Some(columns));
        let (refused, broken, intact) = fuzz_stream(&header, &frames, cases, seed);
        println!("{width}x96 in {columns} columns: {cases} cases, {refused} frames refused, slowest broken frame {broken:.2} ms, slowest intact frame {intact:.2} ms");
    }
    for (width, height, label) in [(1920, 1080, "1080p"), (2560, 1600, "2560x1600"), (3840, 2160, "4K")] {
        let (header, frames) = fuzz_seed_stream(width, height, &[0, 0, 32, 48], None);
        let big_cases = (cases / if width > 2000 { 200 } else { 50 }).max(1);
        let (refused, broken, intact) = fuzz_stream(&header, &frames, big_cases, 0x5eed_0002);
        println!("{label}: {big_cases} cases, {refused} frames refused, slowest broken frame {broken:.2} ms, slowest intact frame {intact:.2} ms");
    }
}
