//! `encode_bgra_changed`(바뀐 블록 지도를 받는 입구)의 계약: 지도가 실제 변화를 덮으면 `encode_bgra` 와 비트열이 바이트까지 같고(문 G1),
//! 지도를 쓸 수 없는 때는 스스로 무시하며, 실제 변화보다 좁은 지도는 부른 쪽의 잘못이다(디버그 빌드는 패닉, 릴리스는 틀린 그림).

use crate::tests::{text_like_bgra, Noise};
use crate::*;

/// 알파를 버린 BGRA 두 장의 8x8 블록 지도(`encode_bgra_changed` 의 모양) — 기준 구현.
fn changed_blocks_between(previous: &[u8], current: &[u8], width: u32, height: u32) -> Vec<u32> {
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

fn paint(picture: &mut [u8], width: u32, (x, y, w, h): (u32, u32, u32, u32), bgr: [u8; 3]) {
    for row in y..y + h {
        for column in x..x + w {
            let at = ((row * width + column) * 4) as usize;
            picture[at..at + 3].copy_from_slice(&bgr);
        }
    }
}

/// 캡쳐 루프가 인코더에 하는 일 하나.
enum MaskStep {
    /// 원본에서 그림을 받았다(넘기지는 않는다 — 몫이 없을 때 · 띠 도중에 받아 덮어쓴 그림).
    Receive(Vec<u8>),
    /// 가장 최근에 받은 그림을 화면 전체로 넘긴다.
    Hand { quality: u8, reset: bool },
    /// 실행의 첫 화면 띠: `first` 면 가장 최근에 받은 그림을 잡아 위쪽 `rows` 줄을, 아니면 잡아 둔 그림의 위쪽 `rows` 줄을 넘긴다.
    Strip { rows: u32, first: bool },
    /// 장 상한을 넘어 마지막 그림을 초기화 장으로 다시 낸다.
    ReencodeAsReset { quality: u8 },
}

/// 첫 화면 띠 · 타자 · 정지 · 건너뛴 장 · 바뀌었다 되돌아온 블록 · 스크롤(8 배수 · 아닌 것) · 동영상 꼴 · 초기화 장 · 상한 초과 재부호화.
fn masked_encode_steps(width: u32, height: u32) -> Vec<MaskStep> {
    let mut noise = Noise(0x6765_3034 ^ u64::from(width) << 20 ^ u64::from(height));
    let mut picture = text_like_bgra(width, height, 0);
    let mut steps = vec![MaskStep::Receive(picture.clone()), MaskStep::Strip { rows: 64, first: true }];
    // 띠 사이에 바뀐 그림(넘기지 않음) — 띠는 잡아 둔 그림으로 마저 채우고, 그 뒤 첫 보통 장이 띠 사이 변화를 낸다
    paint(&mut picture, width, (10, height - 20, 30, 12), [1, 2, 3]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Strip { rows: 128, first: false });
    steps.push(MaskStep::Strip { rows: height, first: false });
    paint(&mut picture, width, (100, 40, 9, 9), [200, 10, 10]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Hand { quality: 0, reset: false });
    // 타자 — 눈금이 바뀌어 변환층도 돈다
    for index in 0..12 {
        paint(&mut picture, width, (20 + index * 7, 70 + index % 3, 6, 10), [(index * 20) as u8, 0x30, 0x40]);
        steps.push(MaskStep::Receive(picture.clone()));
        steps.push(MaskStep::Hand { quality: [0, 24, 40][index as usize % 3], reset: false });
    }
    // 정지: 갱신은 왔는데 화소가 같다(지도 0)
    for _ in 0..3 {
        steps.push(MaskStep::Receive(picture.clone()));
        steps.push(MaskStep::Hand { quality: 24, reset: false });
    }
    // 건너뛴 장: 셋을 받고 넷째만 넘긴다(지도는 넷의 합집합)
    for _ in 0..3 {
        for _ in 0..4 {
            let (x, y) = ((noise.next() % u64::from(width - 40)) as u32, (noise.next() % u64::from(height - 30)) as u32);
            paint(&mut picture, width, (x, y, 37, 23), [noise.next() as u8, noise.next() as u8, noise.next() as u8]);
            steps.push(MaskStep::Receive(picture.clone()));
        }
        steps.push(MaskStep::Hand { quality: 8, reset: false });
    }
    // 바뀌었다 되돌아온 블록: 지도에는 있고 화소는 마지막으로 넘긴 그림과 같다
    let before = picture.clone();
    paint(&mut picture, width, (width - 20, 3, 15, 15), [9, 9, 9]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Receive(before.clone()));
    steps.push(MaskStep::Hand { quality: 0, reset: false });
    picture = before;
    // 스크롤: 8 배수 · 아닌 것, 아래를 새로 채운다
    for shift in [8u32, 8, 5, 8, 13] {
        let cut = (shift * width * 4) as usize;
        picture.copy_within(cut.., 0);
        let fresh = text_like_bgra(width, shift, noise.next() as u32 % 97);
        let start = picture.len() - fresh.len();
        picture[start..].copy_from_slice(&fresh);
        steps.push(MaskStep::Receive(picture.clone()));
        steps.push(MaskStep::Hand { quality: 24, reset: false });
    }
    // 동영상 꼴: 아래 절반 · 화면 전체가 장마다 바뀐다(손실 눈금)
    for index in 0..6 {
        let from = if index % 2 == 0 { height / 2 } else { 0 };
        for row in from..height {
            for column in 0..width {
                let at = ((row * width + column) * 4) as usize;
                let value = noise.next();
                picture[at..at + 3].copy_from_slice(&[value as u8, (value >> 8) as u8, (value >> 16) as u8]);
            }
        }
        steps.push(MaskStep::Receive(picture.clone()));
        steps.push(MaskStep::Hand { quality: 40, reset: false });
    }
    // 초기화 장(지도는 무시해야 한다) — 그대로인 화면과 바뀐 화면
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Hand { quality: 24, reset: true });
    paint(&mut picture, width, (width - 33, height - 21, 33, 21), [0x55, 0xAA, 0x55]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Hand { quality: 24, reset: true });
    // 상한 초과 재부호화: 지도로 넘긴 장 뒤에 그 그림을 초기화 장으로, 그 뒤 다시 지도로
    paint(&mut picture, width, (50, 50, 64, 40), [7, 70, 140]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Hand { quality: 0, reset: false });
    steps.push(MaskStep::ReencodeAsReset { quality: 8 });
    steps.push(MaskStep::ReencodeAsReset { quality: 16 });
    paint(&mut picture, width, (60, 55, 10, 10), [1, 1, 1]);
    steps.push(MaskStep::Receive(picture.clone()));
    steps.push(MaskStep::Hand { quality: 16, reset: false });
    steps
}

/// 같은 장 열을 지도 없는 인코더와 지도 받는 인코더에 넣어 장마다 출력을 견준다. `widen` 이면 지도에 바뀌지 않은 블록을 덤으로 켠다.
fn assert_masked_steps_match(label: &str, make: &dyn Fn() -> ScreenEncoder, width: u32, height: u32, widen: bool) {
    let (mut plain, mut masked) = (make(), make());
    let mut widen_noise = Noise(0x5eed_0000 | u64::from(widen));
    let mut received = vec![0u8; (width * height * 4) as usize];
    let mut strip_picture = Vec::new();
    // None = 모름(아직 아무것도 넘기지 않았다)
    let mut since_handed: Option<Vec<u32>> = None;
    let (mut plain_out, mut masked_out) = (Vec::new(), Vec::new());
    let mut masked_hands = 0;
    for (index, step) in masked_encode_steps(width, height).into_iter().enumerate() {
        let (plain_kind, masked_kind) = match step {
            MaskStep::Receive(picture) => {
                if let Some(words) = since_handed.as_mut() {
                    words.iter_mut().zip(changed_blocks_between(&received, &picture, width, height)).for_each(|(word, changed)| *word |= changed);
                }
                received = picture;
                continue;
            }
            MaskStep::Hand { quality, reset } => {
                for encoder in [&mut plain, &mut masked] {
                    encoder.set_quality(quality);
                    if reset {
                        encoder.request_reset();
                    }
                }
                let plain_kind = plain.encode_bgra(&received, &mut plain_out).unwrap();
                let masked_kind = match since_handed.as_mut() {
                    Some(words) => {
                        if widen {
                            words.iter_mut().for_each(|word| *word |= (widen_noise.next() & widen_noise.next() & widen_noise.next()) as u32);
                        }
                        masked_hands += 1;
                        masked.encode_bgra_changed(&received, words, &mut masked_out).unwrap()
                    }
                    None => masked.encode_bgra(&received, &mut masked_out).unwrap(),
                };
                since_handed = Some(vec![0; changed_block_words_per_row(width as usize) * (height as usize).div_ceil(SCREEN_BLOCK)]);
                (plain_kind, masked_kind)
            }
            MaskStep::Strip { rows, first } => {
                if first {
                    strip_picture.clone_from(&received);
                    since_handed = Some(vec![0; changed_block_words_per_row(width as usize) * (height as usize).div_ceil(SCREEN_BLOCK)]);
                }
                let top = &strip_picture[..(width * rows * 4) as usize];
                (plain.encode_bgra_rows(top, rows, &mut plain_out).unwrap(), masked.encode_bgra_rows(top, rows, &mut masked_out).unwrap())
            }
            MaskStep::ReencodeAsReset { quality } => {
                plain.set_quality(quality);
                masked.set_quality(quality);
                (plain.encode_last_picture_as_reset(&mut plain_out), masked.encode_last_picture_as_reset(&mut masked_out))
            }
        };
        assert_eq!(masked_kind, plain_kind, "{label}: step {index}");
        assert!(masked_out == plain_out, "{label}: step {index}: the frames differ ({} vs {} bytes)", masked_out.len(), plain_out.len());
    }
    assert!(masked_hands >= 30, "{label}: only {masked_hands} frames went through the map");
}

/// 문 G1(코덱 쪽): 기둥 1 · 2 · 4 × 스레드 1 · 3 · 8 × 화면 · 동영상 프로필, 맞는 지도와 넓은 지도.
#[test]
fn a_changed_block_map_that_covers_the_changes_gives_the_same_bytes_as_comparing_everything() {
    let (width, height) = (333u32, 190u32);
    for profile in [ScreenCodecProfile::Screen, ScreenCodecProfile::Video] {
        for columns in [1usize, 2, 4] {
            for threads in [1usize, 3, 8] {
                for widen in [false, true] {
                    let label = format!("{profile:?} {columns} columns {threads} threads widen={widen}");
                    assert_masked_steps_match(&label, &|| ScreenEncoder::new_with_profile(width, height, threads, columns, profile).unwrap(), width, height, widen);
                }
            }
        }
    }
}

/// 지도를 쓸 수 없는 때는 인코더가 스스로 무시한다 — 일부러 틀린 지도(전부 0)를 줘도 지도 없는 인코더와 같은 장이 나온다.
#[test]
fn the_encoder_ignores_a_map_it_cannot_trust() {
    let lying = |width: u32, height: u32| vec![0u32; changed_block_words_per_row(width as usize) * (height as usize).div_ceil(SCREEN_BLOCK)];
    let check = |label: &str, width: u32, height: u32, before: &dyn Fn(&mut ScreenEncoder), map: Vec<u32>| {
        let (mut plain, mut masked) = (ScreenEncoder::new_with_columns(width, height, 2, 1).unwrap(), ScreenEncoder::new_with_columns(width, height, 2, 1).unwrap());
        before(&mut plain);
        before(&mut masked);
        let mut picture = text_like_bgra(width, height, 7);
        paint(&mut picture, width, (0, 0, width.min(5), height.min(5)), [3, 4, 5]);
        let (mut plain_out, mut masked_out) = (Vec::new(), Vec::new());
        let kind = plain.encode_bgra(&picture, &mut plain_out).unwrap();
        assert_ne!(kind, EncodedScreenFrame::Unchanged, "{label}: the picture must have changed for this check");
        assert_eq!(masked.encode_bgra_changed(&picture, &map, &mut masked_out).unwrap(), kind, "{label}");
        assert!(masked_out == plain_out, "{label}: the frames differ");
    };
    let (width, height) = (120u32, 70u32);
    let whole = |encoder: &mut ScreenEncoder| {
        encoder.encode_bgra(&text_like_bgra(120, 70, 0), &mut Vec::new()).unwrap();
    };
    check("a new encoder", width, height, &|_| {}, lying(width, height));
    check("during the first screen strips", width, height, &|encoder| {
        encoder.encode_bgra_rows(&text_like_bgra(120, 70, 0)[..120 * 32 * 4], 32, &mut Vec::new()).unwrap();
    }, lying(width, height));
    check("a reset", width, height, &|encoder| {
        whole(encoder);
        encoder.request_reset();
    }, lying(width, height));
    let mut short = lying(width, height);
    short.pop();
    check("a map of the wrong length", width, height, &whole, short);
    for (width, height) in [(8u32, 40u32), (40, 8), (5, 3)] {
        let whole = move |encoder: &mut ScreenEncoder| {
            encoder.encode_bgra(&text_like_bgra(width, height, 0), &mut Vec::new()).unwrap();
        };
        check(&format!("{width}x{height}"), width, height, &whole, lying(width, height));
    }
    // 크기가 맞지 않는 BGRA 는 지도와 상관없이 거절한다
    let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
    assert!(matches!(encoder.encode_bgra_changed(&[0; 16], &lying(width, height), &mut Vec::new()), Err(ScreenCodecError::BadSize(_))));
}

/// 실제 변화보다 좁은 지도 — 부른 쪽의 계약 위반. 디버그 빌드는 옮기지 않는 줄을 견줘 패닉한다.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "changed outside the changed-block map")]
fn a_map_narrower_than_the_changes_panics_in_a_debug_build() {
    let (width, height) = (120u32, 70u32);
    let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
    let mut picture = text_like_bgra(width, height, 0);
    encoder.encode_bgra(&picture, &mut Vec::new()).unwrap();
    paint(&mut picture, width, (40, 40, 3, 3), [1, 2, 3]);
    encoder.encode_bgra_changed(&picture, &vec![0; changed_block_words_per_row(120) * 9], &mut Vec::new()).unwrap();
}

/// 같은 위반이 릴리스 빌드에서 무엇을 내는지: 지도 밖 변화는 인코더가 보지 못해 뷰어 화면에 옛 그림이 남는다.
#[cfg(not(debug_assertions))]
#[test]
fn a_map_narrower_than_the_changes_leaves_the_old_picture_in_a_release_build() {
    let (width, height) = (120u32, 70u32);
    let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
    let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
    let mut frame = Vec::new();
    let mut picture = text_like_bgra(width, height, 0);
    encoder.encode_bgra(&picture, &mut frame).unwrap();
    decoder.decode(&frame).unwrap();
    let shown_before = decoder.picture();
    paint(&mut picture, width, (40, 40, 3, 3), [1, 2, 3]);
    let narrow = vec![0; changed_block_words_per_row(120) * 9];
    assert_eq!(encoder.encode_bgra_changed(&picture, &narrow, &mut frame).unwrap(), EncodedScreenFrame::Unchanged, "the change outside the map is not seen");
    // 그 블록을 다시 견주는 장(지도 없는 장 · 그 블록을 덮는 지도 · 초기화)이 올 때까지 뷰어에 옛 그림이 남는다
    assert_eq!(encoder.encode_bgra(&picture, &mut frame).unwrap(), EncodedScreenFrame::Difference, "comparing everything finds it again");
    decoder.decode(&frame).unwrap();
    assert_ne!(decoder.picture(), shown_before);
}

// ---- 반박 검토(2026-12-24): 지도 · E6(그림 견주기) · E1(기둥 건너뛰기)이 만나는 곳 ----

/// 그림의 x0..x1 열만 `dy` 줄 위로 굴리고 아래를 새로 채운다 — 기둥 하나(또는 몇 개) 안의 스크롤.
fn review_scroll_band(picture: &mut [u8], width: u32, height: u32, (x0, x1): (u32, u32), dy: u32, seed: u32) {
    let fresh = text_like_bgra(width, height, seed);
    for y in 0..height {
        for x in x0..x1 {
            let at = ((y * width + x) * 4) as usize;
            let from = if y + dy < height { (((y + dy) * width + x) * 4) as usize } else { at };
            let value: [u8; 4] = if y + dy < height { picture[from..from + 4].try_into().unwrap() } else { fresh[at..at + 4].try_into().unwrap() };
            picture[at..at + 4].copy_from_slice(&value);
        }
    }
}

/// 기둥 넷 가운데 왼쪽 기둥은 70장 동안 지도에 바뀐 블록이 없어 회차 없이 건너뛰고(E1), 그동안 다른 기둥들만 표 · 장 번호 · 타일 기억을
/// 돌린다. 그 뒤 왼쪽 기둥이 바뀐다: 오래전 내용으로 되돌림(낡은 참조 · 기억) · 기둥 경계에 걸친 칠 · 기둥 안 스크롤 · 아무것도 안 바뀜.
/// 부르는 길은 다섯 장에 한 번 지도 없이(루프의 "모름"), 중간에 상한 초과 재부호화 · 초기화. 지도 없는 인코더와 장마다 바이트가 같아야 한다.
#[test]
fn review_a_column_skipped_for_many_frames_then_changed_matches_with_mixed_calls() {
    let (width, height) = (333u32, 190u32);
    for profile in [ScreenCodecProfile::Screen, ScreenCodecProfile::Video] {
        for threads in [1usize, 3] {
            let make = || ScreenEncoder::new_with_profile(width, height, threads, 4, profile).unwrap();
            let (mut plain, mut masked) = (make(), make());
            let edge = masked.columns[1].left as u32;
            let label = format!("{profile:?} {threads} threads edge {edge}");
            let words_per_row = changed_block_words_per_row(width as usize);
            let mut noise = Noise(0x5e1f_0000 ^ threads as u64 ^ u64::from(profile == ScreenCodecProfile::Video) << 8);
            let mut picture = text_like_bgra(width, height, 1);
            let old = picture.clone();
            let mut handed = picture.clone();
            let (mut plain_out, mut masked_out) = (Vec::new(), Vec::new());
            assert_eq!(plain.encode_bgra(&picture, &mut plain_out).unwrap(), masked.encode_bgra(&picture, &mut masked_out).unwrap());
            assert!(plain_out == masked_out, "{label}: first frame");
            let (mut skipped_left, mut left_changed_after) = (0, 0);
            for step in 0..110u32 {
                let quality = [0u8, 16, 40][step as usize % 3];
                let mut colour = || [noise.next() as u8, noise.next() as u8, noise.next() as u8];
                if step < 70 {
                    match step % 4 {
                        0 => review_scroll_band(&mut picture, width, height, (edge, width), 8, step),
                        1 => paint(&mut picture, width, (edge + (step * 7) % (width - edge - 20), (step * 13) % (height - 20), 17, 11), colour()),
                        2 => review_scroll_band(&mut picture, width, height, (edge * 2, width), 5, step + 50),
                        _ => {
                            // 오른쪽 기둥들의 일부를 오래전 그림으로 되돌린다(앞 장 · 기억 참조를 돌린다)
                            for y in 30..120 {
                                let (from, to) = (((y * width + edge) * 4) as usize, ((y * width + edge * 3) * 4) as usize);
                                picture[from..to].copy_from_slice(&old[from..to]);
                            }
                        }
                    }
                } else {
                    match step % 5 {
                        0 => {
                            // 왼쪽 기둥을 70장 전의 내용으로 되돌린다
                            for y in 20..100 {
                                let (from, to) = ((y * width * 4) as usize, ((y * width + edge) * 4) as usize);
                                picture[from..to].copy_from_slice(&old[from..to]);
                            }
                        }
                        1 => paint(&mut picture, width, (edge - 3, (step * 11) % (height - 10), 7, 9), colour()),
                        2 => review_scroll_band(&mut picture, width, height, (0, edge), 5, step),
                        3 => paint(&mut picture, width, (width - 9, (step * 5) % (height - 9), 9, 9), colour()),
                        _ => {}
                    }
                }
                let map = changed_blocks_between(&handed, &picture, width, height);
                let left_in_map = changed_block_rows(&map, words_per_row, 0..edge as usize / SCREEN_BLOCK).contains(&true);
                let mapless = step % 5 == 2;
                if step < 70 && !mapless && !left_in_map {
                    skipped_left += 1;
                }
                if step >= 70 && left_in_map {
                    left_changed_after += 1;
                }
                for encoder in [&mut plain, &mut masked] {
                    encoder.set_quality(quality);
                    if step == 90 {
                        encoder.request_reset();
                    }
                }
                let plain_kind = plain.encode_bgra(&picture, &mut plain_out).unwrap();
                let masked_kind = if mapless { masked.encode_bgra(&picture, &mut masked_out).unwrap() } else { masked.encode_bgra_changed(&picture, &map, &mut masked_out).unwrap() };
                assert_eq!(masked_kind, plain_kind, "{label}: step {step}");
                assert!(masked_out == plain_out, "{label}: step {step}: the frames differ ({} vs {} bytes)", masked_out.len(), plain_out.len());
                handed.clone_from(&picture);
                if step == 40 || step == 75 {
                    for encoder in [&mut plain, &mut masked] {
                        encoder.set_quality(48);
                    }
                    let kinds = (plain.encode_last_picture_as_reset(&mut plain_out), masked.encode_last_picture_as_reset(&mut masked_out));
                    assert_eq!(kinds.1, kinds.0, "{label}: step {step} re-encode");
                    assert!(masked_out == plain_out, "{label}: step {step}: the re-encoded frames differ");
                }
            }
            assert!(skipped_left >= 40, "{label}: the left column was skipped through the map only {skipped_left} times");
            assert!(left_changed_after >= 20, "{label}: the left column changed only {left_changed_after} times after the long skip");
        }
    }
}

/// 좁은 지도가 기둥을 통째로 비우지 않는 꼴(E1 이 아닌 길): 바뀐 블록 줄 둘 가운데 하나만 지도에 있다. 디버그 빌드는 store_bgra 의 단언으로 패닉해야 한다.
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "changed outside the changed-block map")]
fn review_a_map_missing_one_of_two_changed_block_rows_panics_in_a_debug_build() {
    let (width, height) = (120u32, 70u32);
    // 스레드 하나: 일이 부른 스레드에서 돌아 단언 메시지가 그대로 온다 — 여럿이면 풀 스레드에서 터진 패닉이 "a screen encoder thread panicked"
    // 로 바뀌어 올 수 있다(encoder_threads.rs, 원래 메시지는 그 스레드가 stderr 에 찍는다)
    let mut encoder = ScreenEncoder::new_with_columns(width, height, 1, 1).unwrap();
    let mut picture = text_like_bgra(width, height, 0);
    encoder.encode_bgra(&picture, &mut Vec::new()).unwrap();
    paint(&mut picture, width, (40, 10, 3, 3), [1, 2, 3]);
    paint(&mut picture, width, (40, 40, 3, 3), [1, 2, 3]);
    let mut map = vec![0u32; changed_block_words_per_row(120) * 9];
    map[1 * changed_block_words_per_row(120)] |= 1 << 5;
    encoder.encode_bgra_changed(&picture, &map, &mut Vec::new()).unwrap();
}

/// 좁은 지도가 바뀐 기둥 하나를 통째로 빠뜨린 꼴(그 기둥은 E1 로 건너뛴다 — 다른 기둥은 지도로 돈다). 디버그 빌드는 패닉해야 한다
/// (스레드 하나 — 위 시험과 같은 까닭).
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "changed outside the changed-block map")]
fn review_a_map_missing_a_whole_changed_column_panics_in_a_debug_build() {
    let (width, height) = (333u32, 190u32);
    let mut encoder = ScreenEncoder::new_with_columns(width, height, 1, 4).unwrap();
    let mut picture = text_like_bgra(width, height, 0);
    encoder.encode_bgra(&picture, &mut Vec::new()).unwrap();
    let before = picture.clone();
    paint(&mut picture, width, (300, 100, 3, 3), [1, 2, 3]);
    let map = changed_blocks_between(&before, &picture, width, height);
    paint(&mut picture, width, (5, 5, 3, 3), [1, 2, 3]);
    encoder.encode_bgra_changed(&picture, &map, &mut Vec::new()).unwrap();
}

/// 기둥 하나에 바뀐 블록 줄이 꼭 하나인 장(8x8 에 맞춘 블록 하나 · 화소 하나 · 블록 줄 하나를 가로지르는 줄) — E1 의 "바뀐 블록이 없다" 와
/// 한 칸 차이다. 위 장 열들의 변화는 거의 모두 블록 줄 둘 이상에 걸쳐, "하나면 건너뜀" 으로 넓힌 변이를 무작위 감사만 잡았다.
#[test]
fn review_a_column_with_exactly_one_changed_block_row_is_not_skipped() {
    let (width, height) = (333u32, 190u32);
    for columns in [1usize, 4] {
        let make = || ScreenEncoder::new_with_columns(width, height, 3, columns).unwrap();
        let (mut plain, mut masked) = (make(), make());
        let mut picture = text_like_bgra(width, height, 2);
        let (mut plain_out, mut masked_out) = (Vec::new(), Vec::new());
        plain.encode_bgra(&picture, &mut plain_out).unwrap();
        masked.encode_bgra(&picture, &mut masked_out).unwrap();
        let rects = [(8u32, 16u32, 8u32, 8u32), (70, 41, 1, 1), (0, 88, 333, 8), (325, 184, 8, 6), (130, 8, 2, 1)];
        for (index, &rect) in rects.iter().enumerate() {
            let before = picture.clone();
            paint(&mut picture, width, rect, [index as u8, 0x77, 0x13]);
            let map = changed_blocks_between(&before, &picture, width, height);
            let quality = [0u8, 24][index % 2];
            plain.set_quality(quality);
            masked.set_quality(quality);
            let plain_kind = plain.encode_bgra(&picture, &mut plain_out).unwrap();
            assert_eq!(plain_kind, EncodedScreenFrame::Difference, "{columns} columns {rect:?}: the change must be seen");
            assert_eq!(masked.encode_bgra_changed(&picture, &map, &mut masked_out).unwrap(), plain_kind, "{columns} columns {rect:?}");
            assert!(masked_out == plain_out, "{columns} columns {rect:?}: the frames differ ({} vs {} bytes)", masked_out.len(), plain_out.len());
        }
    }
}
