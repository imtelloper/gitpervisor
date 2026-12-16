//! 겉면의 계약 — 속(`difference`)을 무엇으로 갈아 끼워도 그대로 통과해야 한다.

use crate::*;

/// 결정적 의사 난수(xorshift) — 시험 그림용.
struct Noise(u64);
impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// 단색 바탕 + 글자 비슷한 두 색 무늬. `shift` 만큼 위로 굴린 화면이다.
fn text_like_bgra(width: u32, height: u32, shift: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (cell_x, cell_y) = (x / 2, (y + shift) / 3);
            let ink = (cell_x.wrapping_mul(2654435761) ^ cell_y.wrapping_mul(40503)).rotate_left(7) % 5 == 0 && (y + shift) % 16 < 11;
            out.extend(if ink { [0x20, 0x30, 0x40, 0xff] } else { [0xfa, 0xf8, 0xf6, 0xff] });
        }
    }
    out
}

fn displayed_bgra(decoder: &ScreenDecoder) -> Vec<u8> {
    let (size, (pixels, stride)) = (decoder.size(), decoder.pixels());
    (0..size.height as usize).flat_map(|y| pixels[y * stride..y * stride + size.width as usize].iter().flat_map(|p| { let [b, g, r, _] = p.to_le_bytes(); [b, g, r, 0xff] })).collect()
}

#[test]
fn text_pictures_round_trip_exactly_at_any_size_and_unchanged_ones_cost_nothing() {
    for (width, height) in [(1, 1), (7, 9), (16, 16), (641, 363), (800, 600)] {
        let mut encoder = ScreenEncoder::new(width, height, 2).unwrap();
        let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
        assert_eq!(decoder.size(), ScreenStreamSize { width, height });
        let mut frame = Vec::new();
        for (index, shift) in [0, 3, 3, 40].into_iter().enumerate() {
            let picture = text_like_bgra(width, height, shift);
            let kind = encoder.encode_bgra(&picture, &mut frame).unwrap();
            match index {
                0 => assert_eq!(kind, EncodedScreenFrame::Reset),
                2 => assert_eq!((kind, frame.len()), (EncodedScreenFrame::Unchanged, 0)),
                _ => {}
            }
            if kind != EncodedScreenFrame::Unchanged {
                decoder.decode(&frame).unwrap();
            }
            assert!(displayed_bgra(&decoder) == picture, "{width}x{height} shift {shift}");
        }
    }
}

#[test]
fn a_picture_that_only_changes_color_at_the_same_luma_is_sent_at_every_quality() {
    // 사진 같은 결(변환층이 고른다) 위에 밝기는 그대로 두고 색차만 뒤집는다
    let (width, height) = (256u32, 256u32);
    let picture = |sign: f32| -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| {
                let (x, y) = ((i % width) as f32, (i / width) as f32);
                let luma = 128.0 + 40.0 * (x * 0.09).sin() * (y * 0.07).cos() + 12.0 * (x * 0.41 + y * 0.33).sin();
                let (blue, red) = (30.0 * sign, -30.0 * sign);
                [luma + 1.772 * blue, luma - 0.344 * blue - 0.714 * red, luma + 1.402 * red, 255.0].map(|v| v.round() as u8)
            })
            .collect()
    };
    for quality in [24, 36, 44, 56, SCREEN_QUALITY_COARSEST] {
        let mut encoder = ScreenEncoder::new(width, height, 2).unwrap();
        encoder.set_quality(quality);
        let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
        let mut frame = Vec::new();
        for sign in [1.0, -1.0] {
            let wanted = picture(sign);
            assert_ne!(encoder.encode_bgra(&wanted, &mut frame).unwrap(), EncodedScreenFrame::Unchanged);
            decoder.decode(&frame).unwrap();
            let error: u64 = displayed_bgra(&decoder).iter().zip(&wanted).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            let average = error as f64 / f64::from(width * height * 3);
            assert!(average < 15.0, "quality {quality}, color sign {sign}: average error {average:.1}");
        }
    }
}

#[test]
fn changed_rects_cover_every_changed_pixel_and_stay_inside_the_picture() {
    let (width, height) = (203u32, 117u32);
    let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
    let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
    let mut picture = text_like_bgra(width, height, 0);
    let (mut frame, mut noise) = (Vec::new(), Noise(7));
    encoder.encode_bgra(&picture, &mut frame).unwrap();
    decoder.decode(&frame).unwrap();
    assert_eq!(decoder.changed_rects(), [ScreenRect { x: 0, y: 0, width, height }], "a reset repaints everything");
    let mut shown = displayed_bgra(&decoder);
    for _ in 0..30 {
        for _ in 0..1 + noise.next() % 6 {
            let at = (noise.next() % u64::from(width * height)) as usize * 4;
            picture[at] ^= 0x55;
        }
        encoder.encode_bgra(&picture, &mut frame).unwrap();
        decoder.decode(&frame).unwrap();
        for rect in decoder.changed_rects() {
            assert!(rect.width > 0 && rect.height > 0 && rect.x + rect.width <= width && rect.y + rect.height <= height, "{rect:?}");
            for y in rect.y..rect.y + rect.height {
                let row = ((y * width + rect.x) * 4) as usize..((y * width + rect.x + rect.width) * 4) as usize;
                shown[row.clone()].copy_from_slice(&displayed_bgra(&decoder)[row]);
            }
        }
        assert!(shown == displayed_bgra(&decoder), "painting only the changed rects left a stale pixel");
    }
}

#[test]
fn a_decoder_that_lost_a_frame_refuses_until_the_next_reset() {
    let mut encoder = ScreenEncoder::new(64, 48, 1).unwrap();
    let mut frame = Vec::new();
    encoder.encode_bgra(&text_like_bgra(64, 48, 0), &mut frame).unwrap();
    let first = frame.clone();
    encoder.encode_bgra(&text_like_bgra(64, 48, 5), &mut frame).unwrap();
    let mut late = ScreenDecoder::new(&encoder.stream_header()).unwrap();
    assert_eq!(late.decode(&frame), Err(ScreenCodecError::NeedsReset));
    late.decode(&first).unwrap();
    assert!(matches!(late.decode(&frame[..frame.len() - 1]), Err(ScreenCodecError::BadFrame(_))));
    assert_eq!(late.decode(&frame), Err(ScreenCodecError::NeedsReset));
    assert_eq!(encoder.encode_last_picture_as_reset(&mut frame), EncodedScreenFrame::Reset);
    late.decode(&frame).unwrap();
    assert!(displayed_bgra(&late) == text_like_bgra(64, 48, 5));
}

#[test]
fn garbage_never_panics_the_decoder() {
    let mut encoder = ScreenEncoder::new(128, 96, 2).unwrap();
    let header = encoder.stream_header();
    let (mut frame, mut noise) = (Vec::new(), Noise(99));
    encoder.encode_bgra(&text_like_bgra(128, 96, 0), &mut frame).unwrap();
    let reset = frame.clone();
    encoder.encode_bgra(&text_like_bgra(128, 96, 9), &mut frame).unwrap();
    for round in 0..4_000u32 {
        let mut decoder = ScreenDecoder::new(&header).unwrap();
        let mut broken = if round % 2 == 0 { reset.clone() } else { decoder.decode(&reset).unwrap(); frame.clone() };
        match round % 3 {
            0 => broken.truncate(noise.next() as usize % broken.len()),
            1 => (0..1 + noise.next() % 4).for_each(|_| { let at = noise.next() as usize % broken.len(); broken[at] ^= 1 << (noise.next() % 8) }),
            _ => broken.iter_mut().skip(1).for_each(|byte| *byte = noise.next() as u8),
        }
        // 풀리든 거절하든 좋다 — 패닉만 아니면 된다
        let _ = decoder.decode(&broken);
        let mut broken_header = header.clone();
        let at = noise.next() as usize % broken_header.len();
        broken_header[at] ^= noise.next() as u8;
        // 한 변이 크게 바뀐 머리는 큰 할당을 부른다 — 크기 바이트는 여기서 건드리지 않는다
        if !(4..8).contains(&at) {
            let _ = ScreenDecoder::new(&broken_header);
        }
    }
    for wrong in [&b""[..], b"GSC", b"GSC1", b"GSC1\0\0\x10\0", b"AVC1\x10\0\x10\0"] {
        assert!(screen_stream_size(wrong).is_err(), "{wrong:?}");
    }
}

#[test]
fn the_codec_depends_on_nothing() {
    let manifest = include_str!("../Cargo.toml");
    assert!(!manifest.contains("dependencies]"), "gpv-screen-codec must stay free of dependencies");
}
