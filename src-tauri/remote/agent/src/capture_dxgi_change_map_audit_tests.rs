//! 무작위 긴 장 열(씨앗 고정)을 GPU 변화 지도 길(거울 + 지도를 루프가 모아 인코더를 건너뛰거나 지도로 넘김)과 지금 길(통째 읽기 · 늘
//! 전부 견줌)에 넣어, 장마다 화면 버퍼 · 지도 · 비트열이 같은지 본다. 큰 변화 갈래(쉼 · 다시 보기)의 경계, 초기화 요청, 읽지 않은 갱신,
//! 주기 감사, 실행 중 오류로 내려간 장과 그 뒤, 첫 화면 띠, 상한 초과 재부호화를 무작위로 겹친다. 합성 텍스처만 쓴다.
//! 어댑터마다 몇 분이 걸려 손으로 돌린다(장 수는 GPV_EQUALITY_AUDIT_STEPS, 기본 1500):
//!   cargo test -p gpv-remote-agent --lib --offline equality_audit_random_captures -- --ignored --nocapture

use super::tests::{fill_rect, rgb_equal, test_devices, TestDevice, XorShift};
use super::*;
use crate::screen_codec_capture::{encode_latest_picture, first_screen_strip_rows, ScreenChangesSinceHanded};
use crate::screen_rate_control::ScreenRateControl;
use gpv_screen_codec::{ScreenCodecProfile, ScreenEncoder};
use std::time::Instant;

fn tail(history: &[String]) -> Vec<String> {
    history.iter().rev().take(10).cloned().collect()
}

fn bgra_bytes(pixels: &[u32]) -> Vec<u8> {
    pixels.iter().flat_map(|pixel| pixel.to_le_bytes()).collect()
}

struct LoopPath {
    encoder: ScreenEncoder,
    rate: ScreenRateControl,
    changes: ScreenChangesSinceHanded,
    out: Vec<u8>,
    latest: Vec<u8>,
}

#[derive(Default, Debug)]
struct Coverage {
    reads: usize,
    mapped: usize,
    rest_reads: usize,
    look_reads: usize,
    whole_requests: usize,
    whole_requests_on_look_or_rest: usize,
    audits: usize,
    skipped_encoder: usize,
    hands_with_map: usize,
    frames: usize,
    fell_back_at: Option<usize>,
}

struct RunPlan {
    size: (u32, u32),
    columns: usize,
    threads: usize,
    profile: ScreenCodecProfile,
    seed: u64,
    steps: usize,
    audit_every: u32,
    fail_map_in: Option<u32>,
}

/// 한 회차. 화면 버퍼 · 지도 · 비트열이 어긋나면 패닉한다.
fn run_random_capture(device: &TestDevice, plan: &RunPlan) -> Coverage {
    let (width, height) = plan.size;
    let (w, h) = (width as usize, height as usize);
    let label = format!("{} {width}x{height} {} columns {:?} seed {:#x} audit {} fail {:?}", device.name, plan.columns, plan.profile, plan.seed, plan.audit_every, plan.fail_map_in);
    let context = &device.context;
    let current = create_dxgi_texture(&device.device, plan.size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_SHADER_RESOURCE, false).expect("current");
    let gpu_staging = create_dxgi_texture(&device.device, plan.size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, Default::default(), true).expect("staging");
    let whole_staging = create_dxgi_texture(&device.device, plan.size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, Default::default(), true).expect("staging");
    let mut change_map = Some(DxgiChangeMap::open_checked(&device.device, context, &current, plan.size).unwrap_or_else(|why| panic!("{label}: {why}")));
    if let Some(map) = change_map.as_mut() {
        map.audit_every = plan.audit_every;
        map.fail_map_in = plan.fail_map_in;
    }
    let path = || LoopPath {
        encoder: ScreenEncoder::new_with_profile(width, height, plan.threads, plan.columns, plan.profile).expect("encoder"),
        rate: ScreenRateControl::new(Instant::now(), gpv_screen_codec::ScreenCodecProfile::Screen),
        changes: ScreenChangesSinceHanded::default(),
        out: Vec::new(),
        latest: Vec::new(),
    };
    let (mut gpu, mut whole) = (path(), path());
    let mut mirror = vec![0u32; w * h];
    let mut truth = vec![0u32; w * h];
    let mut last_read = vec![0u32; w * h];
    let mut random = XorShift(plan.seed | 1);
    let mut frame: Vec<u32> = (0..w * h).map(|_| random.next() as u32).collect();
    let strip_rows = first_screen_strip_rows(height);
    let mut strips: Option<(Vec<u8>, usize)> = None;
    let mut large_streak = 0usize;
    let mut coverage = Coverage::default();
    let mut history: Vec<String> = Vec::new();
    // 루프의 `ScreenChangesSinceHanded` 그림자(어느 갈래를 탔는지 세기만 한다): None = 모름, Some(바뀐 블록이 있다)
    let mut shadow: Option<bool> = None;
    for step in 0..plan.steps {
        // 화면을 바꾼다 — 큰 변화는 이어지는 꼴로(쉼 · 다시 보기 경계를 무작위로 지난다)
        if large_streak == 0 && random.below(1000) < 6 {
            large_streak = 1 + random.below(45);
        }
        let what = if large_streak > 0 {
            large_streak -= 1;
            frame.iter_mut().for_each(|pixel| *pixel = random.next() as u32);
            "whole screen"
        } else {
            match random.below(100) {
                0..=34 => {
                    let rect = (random.below(w), random.below(h), 1 + random.below(20), 1 + random.below(20));
                    fill_rect(&mut frame, w, (rect.0, rect.1, rect.2.min(w - rect.0), rect.3.min(h - rect.1)), random.next() as u32);
                    "rectangle"
                }
                35..=44 => {
                    for _ in 0..1 + random.below(5) {
                        let at = random.below(w * h);
                        frame[at] ^= 1 << random.below(24);
                    }
                    "bits"
                }
                45..=49 => {
                    for _ in 0..1 + random.below(30) {
                        let at = random.below(w * h);
                        frame[at] ^= 0x5A00_0000;
                    }
                    "alpha only"
                }
                50..=59 => {
                    // 마지막으로 읽은 장의 한 조각으로 되돌린다(바뀌었다 되돌아온 블록 — 쉬는 동안이면 낡은 앞 장과도 같아질 수 있다)
                    let (x, y, rw, rh) = (random.below(w), random.below(h), 1 + random.below(64), 1 + random.below(64));
                    for row in y..(y + rh).min(h) {
                        frame[row * w + x..row * w + (x + rw).min(w)].copy_from_slice(&last_read[row * w + x..row * w + (x + rw).min(w)]);
                    }
                    "back to the last read"
                }
                60..=64 => {
                    // 오른쪽 · 아래 끝 블록(8 배수가 아닌 끝)
                    let (x, y) = (w - 1 - random.below(3.min(w)), h - 1 - random.below(3.min(h)));
                    frame[y * w + x] ^= 0x0001_0101;
                    "edge pixel"
                }
                65..=66 => {
                    let rows = 1 + random.below(h / 2);
                    frame.copy_within(rows * w.., 0);
                    let tail = (h - rows) * w;
                    frame[tail..].iter_mut().for_each(|pixel| *pixel = random.next() as u32);
                    "scroll"
                }
                _ => "nothing",
            }
        };
        unsafe { context.UpdateSubresource(&current, 0, None, frame.as_ptr().cast(), width * 4, 0) };
        // DXGI 갱신을 루프가 안 읽은 장(몫이 없어 원본을 안 본 동안) — 변화는 다음 읽기에 쌓인다
        if step > 0 && random.below(100) < 15 {
            history.push(format!("{what} (not read)"));
            continue;
        }
        let pace_before = change_map.as_ref().and_then(|map| map.pace);
        // 초기화 요청은 무작위로, 다시 보는 장에는 더 자주(그 장의 갈래가 가장 얽혀 있다)
        let reset = step > 0 && (random.below(100) < 4 || (pace_before == Some(ChangeMapPace::Look) && random.below(3) == 0));
        if reset {
            coverage.whole_requests += 1;
            if matches!(pace_before, Some(ChangeMapPace::Look | ChangeMapPace::Rest { .. })) {
                coverage.whole_requests_on_look_or_rest += 1;
            }
            if let Some(map) = change_map.as_mut() {
                map.read_whole_next();
            }
        }
        let audits_before = change_map.as_ref().map(|map| map.mapped_since_audit);
        let had_map = change_map.is_some();
        let known = read_frame_through_change_map(context, &mut change_map, &current, &gpu_staging, plan.size, &mut mirror).unwrap_or_else(|code| panic!("{label}: step {step}: read failed ({code})"));
        read_whole_frame(context, &current, &whole_staging, plan.size, &mut truth).expect("whole read");
        coverage.reads += 1;
        match pace_before {
            Some(ChangeMapPace::Rest { .. }) => coverage.rest_reads += 1,
            Some(ChangeMapPace::Look) => coverage.look_reads += 1,
            _ => {}
        }
        if let (Some(before), Some(map)) = (audits_before, change_map.as_ref()) {
            if map.mapped_since_audit < before || (plan.audit_every == 1 && known) {
                coverage.audits += 1;
            }
        }
        if had_map && change_map.is_none() {
            assert!(plan.fail_map_in.is_some(), "{label}: step {step}: the GPU path fell back without an injected failure (an audit found a miss?)");
            coverage.fell_back_at.get_or_insert(step);
        }
        assert!(rgb_equal(&mirror, &truth), "{label}: step {step} ({what}, pace {pace_before:?}, reset {reset}): the mirror differs from a whole read; recent {:?}", tail(&history));
        let words = change_map.as_ref().filter(|_| known).map(|map| map.words().to_vec());
        if let Some(words) = &words {
            assert_eq!(words, &dxgi_change_map_between(&last_read, &truth, plan.size), "{label}: step {step} ({what}, pace {pace_before:?}): the map is not the change since the last read; recent {:?}", tail(&history));
            coverage.mapped += 1;
        }
        last_read.clone_from(&truth);
        gpu.changes.note(words.as_deref());
        shadow = match (shadow, &words) {
            (Some(any), Some(words)) => Some(any || words.iter().any(|&word| word != 0)),
            _ => None,
        };
        whole.changes.note(None);
        gpu.latest = bgra_bytes(&mirror);
        whole.latest = bgra_bytes(&truth);
        history.push(format!("{what} read known={known} pace={pace_before:?} reset={reset}"));
        // 루프가 이 장에 하는 일
        let quality = if what == "whole screen" { 48 } else { [0u8, 16, 24, 40][random.below(4)] };
        let strips_left = strips.as_ref().is_some_and(|(_, next)| *next < strip_rows.len());
        #[derive(Clone, Copy)]
        enum Act {
            FirstStrip,
            NextStrip,
            Hold,
            Hand(bool),
        }
        let act = if step == 0 && strip_rows.len() > 1 {
            Act::FirstStrip
        } else if reset {
            strips = None;
            Act::Hand(true)
        } else if strips_left {
            Act::NextStrip
        } else if random.below(100) < 25 || (what == "whole screen" && random.below(8) != 0) {
            Act::Hold
        } else {
            Act::Hand(false)
        };
        let now = Instant::now();
        let mut outcomes = Vec::new();
        for path in [&mut gpu, &mut whole] {
            let outcome = match act {
                Act::Hold => None,
                Act::FirstStrip => Some(encode_latest_picture(&mut path.encoder, &mut path.rate, &mut path.out, quality, now, &path.latest, plan.size, strip_rows[0], false, &mut path.changes).expect("first strip").0),
                Act::NextStrip => {
                    let (picture, next) = strips.as_ref().expect("strips");
                    let rows = strip_rows[*next];
                    path.encoder.set_quality(quality);
                    Some(path.encoder.encode_bgra_rows(&picture[..(width * rows * 4) as usize], rows, &mut path.out).expect("strip"))
                }
                Act::Hand(reset) => Some(encode_latest_picture(&mut path.encoder, &mut path.rate, &mut path.out, quality, now, &path.latest, plan.size, height, reset, &mut path.changes).expect("hand").0),
            };
            outcomes.push(outcome);
        }
        match act {
            Act::FirstStrip => {
                strips = Some((whole.latest.clone(), 1));
                shadow = Some(false);
            }
            Act::NextStrip => {
                if let Some((_, next)) = strips.as_mut() {
                    *next += 1;
                }
            }
            Act::Hand(reset) => {
                if !reset {
                    coverage.skipped_encoder += usize::from(shadow == Some(false));
                    coverage.hands_with_map += usize::from(shadow == Some(true));
                }
                shadow = Some(false);
            }
            Act::Hold => {}
        }
        assert_eq!(outcomes[0], outcomes[1], "{label}: step {step}: kinds differ; recent {:?}", tail(&history));
        assert!(gpu.out == whole.out, "{label}: step {step}: frames differ ({} vs {} bytes); recent {:?}", gpu.out.len(), whole.out.len(), tail(&history));
        if outcomes[0].is_some() {
            coverage.frames += 1;
        }
        // 상한 초과 재부호화(마지막 그림을 초기화 장으로)
        if matches!(act, Act::Hand(false)) && random.below(100) < 3 {
            for path in [&mut gpu, &mut whole] {
                path.encoder.set_quality(48);
                path.encoder.encode_last_picture_as_reset(&mut path.out);
            }
            assert!(gpu.out == whole.out, "{label}: step {step}: the re-encoded reset differs");
        }
    }
    eprintln!("{label}: {coverage:?}");
    coverage
}

#[test]
#[ignore = "long random audit, run by hand with --ignored"]
fn equality_audit_random_captures_give_the_same_screens_maps_and_bytes() {
    let steps: usize = std::env::var("GPV_EQUALITY_AUDIT_STEPS").ok().and_then(|value| value.parse().ok()).unwrap_or(1500);
    let mut total = Coverage::default();
    for (index, device) in test_devices(false).iter().enumerate() {
        let seed = 0x6E0_E9A1 ^ (index as u64) << 40;
        let plans = [
            RunPlan { size: (263, 71), columns: 1, threads: 1, profile: ScreenCodecProfile::Screen, seed, steps, audit_every: CHANGE_MAP_AUDIT_EVERY, fail_map_in: None },
            RunPlan { size: (640, 360), columns: 2, threads: 3, profile: ScreenCodecProfile::Video, seed: seed ^ 1, steps, audit_every: 7, fail_map_in: None },
            RunPlan { size: (333, 190), columns: 1, threads: 1, profile: ScreenCodecProfile::Video, seed: seed ^ 2, steps, audit_every: 1, fail_map_in: Some(20 + (index as u32 * 13) % 40) },
            RunPlan { size: (1023, 767), columns: 4, threads: 3, profile: ScreenCodecProfile::Screen, seed: seed ^ 3, steps: steps / 4, audit_every: 31, fail_map_in: None },
        ];
        for plan in &plans {
            let coverage = run_random_capture(device, plan);
            total.reads += coverage.reads;
            total.mapped += coverage.mapped;
            total.rest_reads += coverage.rest_reads;
            total.look_reads += coverage.look_reads;
            total.whole_requests += coverage.whole_requests;
            total.whole_requests_on_look_or_rest += coverage.whole_requests_on_look_or_rest;
            total.audits += coverage.audits;
            total.skipped_encoder += coverage.skipped_encoder;
            total.hands_with_map += coverage.hands_with_map;
            total.frames += coverage.frames;
            if plan.fail_map_in.is_some() {
                assert!(coverage.fell_back_at.is_some(), "{}: the injected failure never happened", device.name);
            }
        }
    }
    eprintln!("equality audit total: {total:?}");
    assert!(total.rest_reads > 0 && total.look_reads > 0 && total.audits > 0 && total.whole_requests_on_look_or_rest > 0, "{total:?}");
    assert!(total.skipped_encoder > 0 && total.hands_with_map > 0 && total.mapped * 4 > total.reads, "{total:?}");
}
