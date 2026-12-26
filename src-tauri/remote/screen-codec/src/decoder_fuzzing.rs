//! 디코더 퍼징(손으로 돌린다) — 진짜 스트림을 비트 뒤집기 · 바이트 끼우기 · 지우기 · 자르기 · 다른 장 붙이기로 망가뜨려 디코더에 넣는다.
//! 패닉하면 실패, 망가진 장과 멀쩡한 장의 디코드 시간 최댓값을 따로 찍고 네 배를 넘으면 실패다(적대적 입력이 디코더를 오래 붙잡을 수 있는지).
//!   CARGO_PROFILE_RELEASE_OVERFLOW_CHECKS=true cargo test --release --lib decoder_fuzzing -- --ignored --nocapture
//! GSC_FUZZ_CASES = 작은 그림의 경우 수(기본 10000). 1080p 는 그 1/50, 2560x1600(기둥 둘) · 4K(기둥 넷)는 1/200 만큼 돈다(한 번이 길다).
//! 작은 그림은 기둥 하나와 넷 두 벌에 동영상 프로필(머리 `GSC2`) 기둥 넷 한 벌 · 큰 블록 프로필(머리 `GSC3`) 한 벌이다 — 기둥 길이 머리 · 일부만 초기화 장도 망가뜨린다.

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
fn fuzz_seed_stream(width: u32, height: u32, qualities: &[u8], columns: Option<usize>, profile: ScreenCodecProfile) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut encoder = match columns {
        Some(columns) => ScreenEncoder::new_with_profile(width, height, 4, columns, profile).unwrap(),
        None => {
            assert_eq!(profile, ScreenCodecProfile::Screen, "sized columns are only for the screen profile here");
            ScreenEncoder::new(width, height, 4).unwrap()
        }
    };
    let mut frames = Vec::new();
    for (index, &quality) in qualities.iter().enumerate() {
        encoder.set_quality(quality);
        let mut frame = Vec::new();
        if encoder.encode_bgra(&fuzz_scene_bgra(width, height, index as u32), &mut frame).unwrap() != EncodedScreenFrame::Unchanged {
            frames.push(frame);
        }
    }
    (encoder.stream_header(), frames)
}

/// `t` 번째 그림 — 왼쪽은 글자처럼 줄무늬, 오른쪽 아래는 사진처럼 번지는 값. `t` 가 바뀌면 둘 다 움직인다.
fn fuzz_scene_bgra(width: u32, height: u32, t: u32) -> Vec<u8> {
    let mut bgra = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let photo = x > width / 3 && y > height / 4;
            let value = if photo { (x * 5 + y * 3 + t * 7 + (x * y) / 17) % 256 } else if (x / 2 + y / 3 + t) % 7 == 0 { 0x20 } else { 0xf0 };
            bgra.extend([value as u8, (value * 3 % 256) as u8, (value / 2 + x % 64) as u8, 0xff]);
        }
    }
    bgra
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
/// `GSC_FUZZ_THREADS` 가 있으면 그만큼의 스레드가 저마다 다른 씨앗으로 나눠 돈다(시간은 서로 밀려 부푼다).
fn fuzz_stream(header: &[u8], frames: &[Vec<u8>], cases: usize, seed: u64) -> (usize, f64, f64) {
    let threads: usize = std::env::var("GSC_FUZZ_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..threads as u64).map(|part| scope.spawn(move || fuzz_part(header, frames, cases.div_ceil(threads), seed + (part << 32)))).collect();
        parts.into_iter().map(|part| part.join().unwrap()).fold((0, 0.0, 0.0), |a, b| (a.0 + b.0, f64::max(a.1, b.1), f64::max(a.2, b.2)))
    })
}

fn fuzz_part(header: &[u8], frames: &[Vec<u8>], cases: usize, seed: u64) -> (usize, f64, f64) {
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
    // 동영상 프로필은 368 폭 — 기둥 경계(64 · 64 · 128 · 112)가 화면 프로필(64 · 64 · 64 · 176)과 다르다
    let small = [
        (160, 1, ScreenCodecProfile::Screen, 0x5eed_0001),
        (320, 4, ScreenCodecProfile::Screen, 0x5eed_0003),
        (368, 4, ScreenCodecProfile::Video, 0x5eed_0004),
        (168, 1, ScreenCodecProfile::LargeBlock, 0x5eed_0005),
    ];
    for (width, columns, profile, seed) in small {
        let (header, frames) = fuzz_seed_stream(width, 96, &[0, 0, 24, 24, 48, 8, 63, 0], Some(columns), profile);
        let (refused, broken, intact) = fuzz_stream(&header, &frames, cases, seed);
        println!("{width}x96 in {columns} columns, {profile:?}: {cases} cases, {refused} frames refused, slowest broken frame {broken:.2} ms, slowest intact frame {intact:.2} ms");
        assert!(broken < 4.0 * intact.max(5.0), "a broken frame held the decoder for {broken:.1} ms, an intact one {intact:.1} ms");
    }
    // 동영상 프로필(gsc2)은 [화면] 동영상 단계의 크기(1080p 기둥 넷)에서도 — 반 해상도 색 잔차 · 고른 기둥 경계가 큰 화면의 가장자리를 지난다
    let big = [
        (1920, 1080, None, ScreenCodecProfile::Screen, "1080p"),
        (1920, 1080, Some(4), ScreenCodecProfile::Video, "1080p gsc2"),
        (1920, 1080, Some(1), ScreenCodecProfile::LargeBlock, "1080p gsc3"),
        (2560, 1600, None, ScreenCodecProfile::Screen, "2560x1600"),
        (3840, 2160, None, ScreenCodecProfile::Screen, "4K"),
        (3840, 2160, Some(1), ScreenCodecProfile::LargeBlock, "4K gsc3"),
    ];
    for (width, height, columns, profile, label) in big {
        let (header, frames) = fuzz_seed_stream(width, height, &[0, 0, 32, 48], columns, profile);
        let big_cases = (cases / if width > 2000 { 200 } else { 50 }).max(1);
        let (refused, broken, intact) = fuzz_stream(&header, &frames, big_cases, 0x5eed_0002);
        println!("{label}: {big_cases} cases, {refused} frames refused, slowest broken frame {broken:.2} ms, slowest intact frame {intact:.2} ms");
        assert!(broken < 4.0 * intact.max(5.0), "a broken frame held the decoder for {broken:.1} ms, an intact one {intact:.1} ms");
    }
}

/// 흐름 시험의 스트림: 장 0 은 첫 초기화 장, 1 ~ 5 는 차이, 6 은 청한 초기화 장(`request_reset`), 7 ~ 8 은 차이. `phase` 가 다르면 그림이 다르다
/// (다른 실행).
const FLOW_RECOVERY_FRAME: usize = 6;

fn flow_stream(width: u32, height: u32, columns: usize, profile: ScreenCodecProfile, phase: u32) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut encoder = ScreenEncoder::new_with_profile(width, height, 2, columns, profile).unwrap();
    encoder.set_quality(24);
    let frames = (0..9)
        .map(|index| {
            if index == FLOW_RECOVERY_FRAME {
                encoder.request_reset();
            }
            let mut frame = Vec::new();
            let kind = encoder.encode_bgra(&fuzz_scene_bgra(width, height, phase + index as u32), &mut frame).unwrap();
            let expected = if index == 0 || index == FLOW_RECOVERY_FRAME { EncodedScreenFrame::Reset } else { EncodedScreenFrame::Difference };
            assert_eq!(kind, expected, "frame {index}");
            frame
        })
        .collect();
    (encoder.stream_header(), frames)
}

#[derive(Debug, Clone, Copy)]
enum FlowFault {
    /// 장 k 를 빠뜨린다.
    Skip(usize),
    /// 장 k 를 두 번 넣는다.
    Twice(usize),
    /// 장 k 와 k + 1 의 순서를 바꾼다.
    Swap(usize),
    /// 장 k 자리에 다른 실행의 장 k 를 넣는다.
    Foreign(usize),
}

/// 장 사이의 흐름 결함(장을 하나씩 받는 뷰어 경로의 사고) — 패닉하지 않고, 틀린 그림을 내놓지 않고(풀렸다면 그 장의 참 그림이다), 결함마다
/// 초기화 장 전에 실패를 내며(뷰어가 초기화를 청할 계기), 실패한 뒤로는 초기화 장까지 `NeedsReset` 이고, 다음 초기화 장과 그 뒤 차이 장으로
/// 참 그림에 돌아온다. 다른 실행의 **초기화 장**은 넣지 않는다 — 혼자 풀리는 장이라 디코더가 가를 수 없고, 실행은 net 이 머리로 가른다.
#[test]
fn flow_faults_between_frames_never_show_a_wrong_picture_and_the_next_reset_frame_recovers() {
    for (width, columns, profile) in [(160, 1, ScreenCodecProfile::Screen), (320, 4, ScreenCodecProfile::Screen), (168, 1, ScreenCodecProfile::LargeBlock)] {
        let (header, frames) = flow_stream(width, 96, columns, profile, 0);
        let (other_header, other) = flow_stream(width, 96, columns, profile, 50);
        assert_eq!(header, other_header, "the other run must look like the same stream");
        let mut intact = ScreenDecoder::new(&header).unwrap();
        let reference: Vec<Vec<u32>> = frames
            .iter()
            .map(|frame| {
                intact.decode(frame).unwrap();
                intact.picture()
            })
            .collect();
        let faults = (1..FLOW_RECOVERY_FRAME - 1).flat_map(|k| [FlowFault::Skip(k), FlowFault::Twice(k), FlowFault::Swap(k), FlowFault::Foreign(k)]);
        for fault in faults {
            // (넣는 장, 그 장의 참 그림 번호 — 다른 실행의 장이면 None)
            let mut fed: Vec<(&[u8], Option<usize>)> = Vec::new();
            for index in 0..frames.len() {
                let own = (frames[index].as_slice(), Some(index));
                match fault {
                    FlowFault::Skip(k) if index == k => {}
                    FlowFault::Twice(k) if index == k => fed.extend([own, own]),
                    FlowFault::Swap(k) if index == k => fed.extend([(frames[k + 1].as_slice(), Some(k + 1)), own]),
                    FlowFault::Swap(k) if index == k + 1 => {}
                    FlowFault::Foreign(k) if index == k => fed.push((other[k].as_slice(), None)),
                    _ => fed.push(own),
                }
            }
            let mut decoder = ScreenDecoder::new(&header).unwrap();
            let (mut failed, mut ever_failed) = (false, false);
            for (position, (input, truth)) in fed.into_iter().enumerate() {
                let result = decoder.decode(input);
                let is_reset = truth.is_some_and(|index| index == 0 || index == FLOW_RECOVERY_FRAME);
                if is_reset {
                    failed = false;
                }
                match result {
                    Ok(()) => {
                        assert!(!failed, "{width}x96 {fault:?}: input {position} decoded after a failure without a reset frame");
                        let truth = truth.unwrap_or_else(|| panic!("{width}x96 {fault:?}: input {position}, a frame of another run, decoded"));
                        assert!(decoder.picture() == reference[truth], "{width}x96 {fault:?}: input {position} decoded to a wrong picture (truth: frame {truth})");
                    }
                    Err(ScreenCodecError::NeedsReset) if failed => {}
                    Err(error) => {
                        assert!(!failed && !is_reset, "{width}x96 {fault:?}: input {position} failed with {error}");
                        assert!(matches!(error, ScreenCodecError::BadFrame(_) | ScreenCodecError::NeedsReset), "{width}x96 {fault:?}: {error}");
                        failed = true;
                        ever_failed = true;
                    }
                }
            }
            assert!(!failed && decoder.picture() == reference[frames.len() - 1], "{width}x96 {fault:?}: did not come back after the reset frame");
            assert!(ever_failed, "{width}x96 {fault:?}: no failure before the reset frame — the viewer would never ask for one");
        }
    }
}
