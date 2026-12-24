//! 무작위로 긴 장 열(씨앗 고정)을 캡쳐 루프 흉내로 돌려 `encode_bgra_changed` 가 지도 없는 인코더와 장마다 바이트까지 같은지 본다. 루프의
//! 넘기는 규칙(`encode_latest_picture` — 넘긴 뒤 바뀐 블록이 없으면 인코더를 부르지 않음 · 초기화와 첫 화면 띠는 지도 없이)을 그대로
//! 흉내 낸다. 크기는 8 배수가 아닌 것 · 기둥 경계에 걸친 변화 · 되돌아온 블록 · 알파만 바뀐 화소 · 넓힌 지도 · 모름을 섞는다.
//! 설정 48개에 몇 분이 걸려 손으로 돌린다(장 수는 GPV_EQUALITY_AUDIT_STEPS, 기본 1500):
//!   cargo test -p gpv-screen-codec --lib --offline --release equality_audit_random_long_loops -- --ignored --nocapture

use crate::tests::{text_like_bgra, Noise};
use crate::*;

fn exact_map(previous: &[u8], current: &[u8], width: u32, height: u32) -> Vec<u32> {
    let (width, height) = (width as usize, height as usize);
    let words_per_row = changed_block_words_per_row(width);
    let mut words = vec![0u32; words_per_row * height.div_ceil(SCREEN_BLOCK)];
    for (at, (before, now)) in previous.chunks_exact(4).zip(current.chunks_exact(4)).enumerate() {
        if before[..3] != now[..3] {
            let (x, y) = (at % width, at / width);
            words[y / SCREEN_BLOCK * words_per_row + x / (SCREEN_BLOCK * 32)] |= 1 << (x / SCREEN_BLOCK % 32);
        }
    }
    words
}

fn fill(picture: &mut [u8], width: u32, height: u32, (x, y, w, h): (u32, u32, u32, u32), random: &mut Noise, noisy: bool) {
    let colour = random.next();
    for row in y..(y + h).min(height) {
        for column in x..(x + w).min(width) {
            let at = ((row * width + column) * 4) as usize;
            let value = if noisy { random.next() } else { colour };
            picture[at..at + 3].copy_from_slice(&[value as u8, (value >> 8) as u8, (value >> 16) as u8]);
        }
    }
}

/// 화면을 한 번 바꾼다. 돌려주는 값 = 이 변화의 이름(실패 메시지용).
fn mutate(screen: &mut Vec<u8>, handed: &[u8], width: u32, height: u32, random: &mut Noise) -> &'static str {
    let r = random.next() % 100;
    let below = |random: &mut Noise, limit: u32| (random.next() % u64::from(limit.max(1))) as u32;
    match r {
        0..=29 => {
            let (w, h) = (1 + below(random, 12), 1 + below(random, 12));
            let (x, y) = (below(random, width), below(random, height));
            fill(screen, width, height, (x, y, w, h), random, false);
            "small rectangle"
        }
        30..=39 => {
            for _ in 0..1 + below(random, 6) {
                let at = (below(random, width * height) * 4) as usize;
                screen[at + (random.next() % 3) as usize] ^= 1 << (random.next() % 8);
            }
            "scattered bits"
        }
        40..=44 => {
            // 알파만 바뀐다 — 인코더도 지도도 "바뀌지 않음"
            for _ in 0..1 + below(random, 20) {
                let at = (below(random, width * height) * 4) as usize;
                screen[at + 3] ^= 0x5A;
            }
            "alpha only"
        }
        45..=52 => {
            // 마지막으로 넘긴 그림의 한 조각으로 되돌린다 — 바뀌었다 되돌아온 블록
            let (w, h) = (1 + below(random, 40), 1 + below(random, 40));
            let (x, y) = (below(random, width), below(random, height));
            for row in y..(y + h).min(height) {
                let start = ((row * width + x) * 4) as usize;
                let end = ((row * width + (x + w).min(width)) * 4) as usize;
                screen[start..end].copy_from_slice(&handed[start..end]);
            }
            "back to the handed picture"
        }
        53..=60 => {
            let shift = 1 + below(random, 16.min(height - 1).max(1));
            let cut = (shift * width * 4) as usize;
            screen.copy_within(cut.., 0);
            let start = screen.len() - cut;
            let fresh = text_like_bgra(width, shift, below(random, 97));
            screen[start..].copy_from_slice(&fresh);
            "scroll"
        }
        61..=66 => {
            // 기둥 경계(64 · 다른 배수)에 걸친 세로 띠
            let x = (64 * (1 + below(random, (width / 64).max(1)))).saturating_sub(1 + below(random, 9)).min(width - 1);
            fill(screen, width, height, (x, below(random, height), 2 + below(random, 18), 1 + below(random, height)), random, false);
            "across a column edge"
        }
        67..=71 => {
            // 오른쪽 · 아래 끝(8 배수가 아닌 끝 블록)
            fill(screen, width, height, (width - 1 - below(random, 3), height - 1 - below(random, 3), 3, 3), random, false);
            "edge corner"
        }
        72..=77 => {
            fill(screen, width, height, (0, below(random, height), width, 1 + below(random, height)), random, true);
            "video band"
        }
        78..=80 => {
            fill(screen, width, height, (0, 0, width, height), random, true);
            "whole screen"
        }
        _ => "nothing",
    }
}

/// 루프 흉내 한 회차. 장 수를 돌려준다(지도로 넘긴 장 수).
#[allow(clippy::too_many_arguments)]
fn run_random_loop(label: &str, width: u32, height: u32, columns: usize, threads: usize, profile: ScreenCodecProfile, seed: u64, steps: usize) -> Option<(usize, usize, usize)> {
    let make = || ScreenEncoder::new_with_profile(width, height, threads, columns, profile);
    let (Ok(mut plain), Ok(mut masked)) = (make(), make()) else { return None };
    let mut random = Noise(seed | 1);
    let words_len = changed_block_words_per_row(width as usize) * (height as usize).div_ceil(SCREEN_BLOCK);
    let mut screen = text_like_bgra(width, height, (seed % 50) as u32);
    let mut received = screen.clone();
    // 지도 없는 쪽이 마지막으로 넘긴 그림(되돌리기 변화의 기준)
    let mut handed = vec![0u8; screen.len()];
    // 루프의 `ScreenChangesSinceHanded`: None = 모름, Some(빈 것) = 넘긴 뒤 받은 그림 없음
    let mut since: Option<Vec<u32>> = None;
    let (mut plain_out, mut masked_out) = (Vec::new(), Vec::new());
    let mut history: Vec<String> = Vec::new();
    // 첫 화면 띠: 잡은 그림 · 띠 줄 수들 · 다음 띠
    let mut strip_rows: Vec<u32> = Vec::new();
    let mut row = 0;
    while row < height {
        row = (row + 8 + (random.next() % u64::from(height.max(9))) as u32).min(height);
        strip_rows.push(row);
    }
    let mut strips: Option<(Vec<u8>, usize)> = None;
    let mut first = true;
    let (mut mapped_hands, mut skipped_hands) = (0usize, 0usize);
    // 지도로 넘긴 장 가운데 기둥 넷 중 하나에만 바뀐 블록이 있던 장 — 나머지 셋은 회차 없이 "바뀌지 않음"으로 간다
    let mut one_of_four_hands = 0usize;
    let mut quality = 0u8;
    for step in 0..steps {
        let check = |what: String, kinds: (EncodedScreenFrame, EncodedScreenFrame), plain_out: &[u8], masked_out: &[u8], history: &[String]| {
            let tail: Vec<&String> = history.iter().rev().take(12).collect();
            assert_eq!(kinds.1, kinds.0, "{label}: step {step}: {what}: kinds differ; recent (newest first): {tail:?}");
            assert!(masked_out == plain_out, "{label}: step {step}: {what}: frames differ ({} vs {} bytes); recent (newest first): {tail:?}", masked_out.len(), plain_out.len());
        };
        // 받기: 0 ~ 3 번 화면이 바뀌고 그때마다 그림을 받는다
        for _ in 0..random.next() % 4 {
            let what = mutate(&mut screen, &handed, width, height, &mut random);
            let map = exact_map(&received, &screen, width, height);
            let roll = random.next() % 100;
            since = match since.take() {
                _ if roll < 3 => {
                    history.push(format!("receive {what} (unknown)"));
                    None
                }
                Some(mut words) => {
                    words.resize(words_len, 0);
                    words.iter_mut().zip(&map).for_each(|(word, changed)| *word |= changed);
                    if roll < 15 {
                        // 넓힌 지도 — 바뀌지 않은 블록 · 화면 밖 비트까지
                        words.iter_mut().for_each(|word| *word |= (random.next() & random.next() & random.next()) as u32);
                    }
                    history.push(format!("receive {what}"));
                    Some(words)
                }
                None => {
                    history.push(format!("receive {what} (still unknown)"));
                    None
                }
            };
            received.clone_from(&screen);
        }
        if random.next() % 4 == 0 {
            quality = [0u8, 8, 16, 24, 40, 48][(random.next() % 6) as usize];
        }
        let roll = random.next() % 100;
        if first {
            // 실행의 첫 장: 띠로 나눈다(줄 수가 하나면 화면 전체)
            first = false;
            let rows = strip_rows[0];
            for encoder in [&mut plain, &mut masked] {
                encoder.set_quality(quality);
            }
            let top = &received[..(width * rows * 4) as usize];
            let kinds = (plain.encode_bgra_rows(top, rows, &mut plain_out).unwrap(), masked.encode_bgra_rows(top, rows, &mut masked_out).unwrap());
            history.push(format!("first strip {rows}"));
            check("first strip".into(), kinds, &plain_out, &masked_out, &history);
            since = Some(Vec::new());
            if strip_rows.len() > 1 {
                strips = Some((received.clone(), 1));
            }
            handed.clone_from(&received);
            continue;
        }
        if let Some((picture, next)) = strips.as_mut() {
            if roll < 8 {
                // 띠 도중 초기화: 띠를 그만두고 가장 최근 그림을 초기화 장으로
                strips = None;
            } else {
                let rows = strip_rows[*next];
                *next += 1;
                for encoder in [&mut plain, &mut masked] {
                    encoder.set_quality(quality);
                }
                let top = &picture[..(width * rows * 4) as usize];
                let kinds = (plain.encode_bgra_rows(top, rows, &mut plain_out).unwrap(), masked.encode_bgra_rows(top, rows, &mut masked_out).unwrap());
                history.push(format!("strip {rows}"));
                check(format!("strip {rows}"), kinds, &plain_out, &masked_out, &history);
                if *next == strip_rows.len() {
                    // 마지막 띠까지 낸 뒤의 그림은 잡아 둔 그림 — 되돌리기 기준도 그것
                    handed.clone_from(picture);
                    strips = None;
                }
                continue;
            }
            let kinds = hand(&mut plain, &mut masked, &received, true, quality, &mut since, &mut plain_out, &mut masked_out);
            history.push("reset during strips".into());
            check("reset during strips".into(), kinds, &plain_out, &masked_out, &history);
            handed.clone_from(&received);
            continue;
        }
        if roll < 70 {
            let reset = random.next() % 100 < 4;
            let via_map = !reset && since.as_ref().is_some_and(|words| !words.is_empty() && words.iter().any(|&word| word != 0));
            let skip = !reset && since.as_ref().is_some_and(|words| words.iter().all(|&word| word == 0));
            if let Some(words) = since.as_deref().filter(|_| via_map) {
                one_of_four_hands += usize::from(masked.columns.len() == 4 && columns_with_mapped_changes(&masked, words) == 1);
            }
            let kinds = hand(&mut plain, &mut masked, &received, reset, quality, &mut since, &mut plain_out, &mut masked_out);
            mapped_hands += usize::from(via_map);
            skipped_hands += usize::from(skip);
            history.push(format!("hand reset={reset} map={via_map} skip={skip} q={quality}"));
            check(format!("hand reset={reset}"), kinds, &plain_out, &masked_out, &history);
            handed.clone_from(&received);
            if random.next() % 100 < 4 {
                // 상한 초과 재부호화
                let coarser = (quality + 8).min(48);
                plain.set_quality(coarser);
                masked.set_quality(coarser);
                let kinds = (plain.encode_last_picture_as_reset(&mut plain_out), masked.encode_last_picture_as_reset(&mut masked_out));
                history.push(format!("reencode as reset q={coarser}"));
                check("reencode as reset".into(), kinds, &plain_out, &masked_out, &history);
            }
        } else if roll < 73 {
            // 새 그림 없이 온 초기화(마지막 그림을 초기화 장으로) — 루프는 넘긴 것으로 치지 않는다
            plain.set_quality(quality);
            masked.set_quality(quality);
            let kinds = (plain.encode_last_picture_as_reset(&mut plain_out), masked.encode_last_picture_as_reset(&mut masked_out));
            history.push("reset without a new picture".into());
            check("reset without a new picture".into(), kinds, &plain_out, &masked_out, &history);
        } else {
            history.push("hold".into());
        }
    }
    Some((mapped_hands, skipped_hands, one_of_four_hands))
}

/// 지도에 바뀐 블록이 있는 기둥 수(`encode_columns` 가 기둥마다 뽑는 블록 줄과 같은 범위).
fn columns_with_mapped_changes(encoder: &ScreenEncoder, words: &[u32]) -> usize {
    let words_per_row = changed_block_words_per_row(encoder.size.width as usize);
    encoder.columns.iter().filter(|column| changed_block_rows(words, words_per_row, column.left / SCREEN_BLOCK..(column.left + column.width) / SCREEN_BLOCK).contains(&true)).count()
}

/// `encode_latest_picture` 흉내: 넘긴 뒤 바뀐 블록이 없다고 알면 인코더를 부르지 않고, 알면 지도로, 모르면 전부 견준다.
#[allow(clippy::too_many_arguments)]
fn hand(plain: &mut ScreenEncoder, masked: &mut ScreenEncoder, picture: &[u8], reset: bool, quality: u8, since: &mut Option<Vec<u32>>, plain_out: &mut Vec<u8>, masked_out: &mut Vec<u8>) -> (EncodedScreenFrame, EncodedScreenFrame) {
    plain.set_quality(quality);
    masked.set_quality(quality);
    if reset {
        plain.request_reset();
    }
    let plain_kind = plain.encode_bgra(picture, plain_out).unwrap();
    let unchanged = !reset && since.as_ref().is_some_and(|words| words.iter().all(|&word| word == 0));
    let masked_kind = if unchanged {
        masked_out.clear();
        EncodedScreenFrame::Unchanged
    } else {
        if reset {
            masked.request_reset();
        }
        match since.as_deref().filter(|words| !words.is_empty() && !reset) {
            Some(words) => masked.encode_bgra_changed(picture, words, masked_out).unwrap(),
            None => masked.encode_bgra(picture, masked_out).unwrap(),
        }
    };
    *since = Some(Vec::new());
    (plain_kind, masked_kind)
}

#[test]
#[ignore = "long random audit, run by hand with --ignored"]
fn equality_audit_random_long_loops_give_the_same_bytes_with_and_without_the_map() {
    let steps: usize = std::env::var("GPV_EQUALITY_AUDIT_STEPS").ok().and_then(|value| value.parse().ok()).unwrap_or(1500);
    let (mut configs, mut mapped, mut skipped, mut one_of_four) = (0, 0, 0, 0);
    for (size_index, (width, height)) in [(17u32, 23u32), (65, 9), (130, 70), (263, 71), (200, 137), (321, 64)].into_iter().enumerate() {
        for profile in [ScreenCodecProfile::Screen, ScreenCodecProfile::Video] {
            for columns in [1usize, 2, 4] {
                for threads in [1usize, 3] {
                    let seed = 0xE0A1_u64 << 32 ^ (size_index as u64) << 16 ^ (columns as u64) << 8 ^ threads as u64 ^ (profile == ScreenCodecProfile::Video) as u64 * 0x77;
                    let label = format!("{width}x{height} {profile:?} {columns} columns {threads} threads seed {seed:#x}");
                    if let Some((m, s, o)) = run_random_loop(&label, width, height, columns, threads, profile, seed, steps) {
                        configs += 1;
                        mapped += m;
                        skipped += s;
                        one_of_four += o;
                    }
                }
            }
        }
    }
    eprintln!("equality audit: {configs} configurations x {steps} steps, {mapped} hands through the map ({one_of_four} with changes in one of four columns), {skipped} skipped hands");
    assert!(configs >= 30 && mapped >= configs * steps / 10, "the random loops barely used the map ({configs} configurations, {mapped} mapped hands)");
    assert!(one_of_four >= 100, "too few mapped hands with changes in only one of four columns ({one_of_four})");
}
