//! 겉면의 계약 — 속(`difference`)을 무엇으로 갈아 끼워도 그대로 통과해야 한다.

use crate::*;

/// 결정적 의사 난수(xorshift) — 시험 그림용.
pub(crate) struct Noise(pub(crate) u64);
impl Noise {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// 단색 바탕 + 글자 비슷한 두 색 무늬. `shift` 만큼 위로 굴린 화면이다.
pub(crate) fn text_like_bgra(width: u32, height: u32, shift: u32) -> Vec<u8> {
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
    decoder.picture().iter().flat_map(|p| { let [b, g, r, _] = p.to_le_bytes(); [b, g, r, 0xff] }).collect()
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
    let video_header = ScreenEncoder::new_with_profile(128, 96, 2, 1, ScreenCodecProfile::Video).unwrap().stream_header();
    let large_header = ScreenEncoder::new_with_profile(128, 96, 2, 1, ScreenCodecProfile::LargeBlock).unwrap().stream_header();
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
        // 세 머리 모양(`GSC1` · 프로필 바이트가 붙은 `GSC2` · 크기에서 끝나는 `GSC3`)을 번갈아 망가뜨리고, 바이트를 더하거나 잘라 길이도 흔든다
        let mut broken_header = [&header, &video_header, &large_header][round as usize % 3].clone();
        let at = noise.next() as usize % broken_header.len();
        broken_header[at] ^= noise.next() as u8;
        match noise.next() % 3 {
            0 => broken_header.push(noise.next() as u8),
            1 => broken_header.truncate(noise.next() as usize % (broken_header.len() + 1)),
            _ => {}
        }
        // 한 변이 크게 바뀐 머리는 큰 할당을 부른다 — 크기 바이트는 여기서 건드리지 않는다
        if !(4..8).contains(&at) {
            let _ = ScreenDecoder::new(&broken_header);
        }
        let _ = screen_stream_codec_name(&broken_header);
        let _ = screen_stream_size(&broken_header);
    }
    for wrong in [&b""[..], b"GSC", b"GSC1", b"GSC1\0\0\x10\0", b"AVC1\x10\0\x10\0"] {
        assert!(screen_stream_size(wrong).is_err(), "{wrong:?}");
    }
}

/// 글자 바탕 + 왼쪽 위에서 움직이는 창 + 오른쪽 아래 사진 조각(손실 눈금이면 변환층이 고른다). `frame` 이 장 번호다.
fn column_test_bgra(width: u32, height: u32, frame: u32) -> Vec<u8> {
    let mut out = text_like_bgra(width, height, frame * 2);
    for y in 0..height {
        for x in 0..width {
            let at = ((y * width + x) * 4) as usize;
            if x > width / 2 && y > height / 3 {
                let (u, v) = (x + frame * 3, y + frame);
                let wave = (u * 7 + v * 5 + (u * v) / 13) % 256;
                out[at..at + 3].copy_from_slice(&[wave as u8, ((u * 3 + wave) % 256) as u8, ((v * 11 + u) % 256) as u8]);
            } else if (x + 200 - frame * 9 % 200) % 200 < 60 && y < height / 3 {
                out[at..at + 3].copy_from_slice(&[0x30, 0x80, 0xe0]);
            }
        }
    }
    out
}

/// 장마다 (종류, 바이트) — 손실 눈금 · 초기화 · 그대로인 장이 섞인다.
fn column_test_stream(encoder: &mut ScreenEncoder, width: u32, height: u32) -> Vec<(EncodedScreenFrame, Vec<u8>, Vec<u32>)> {
    test_stream(encoder, width, height, &[0, 24, 24, 40, 0, 8])
}

/// `column_test_stream` 의 그림을 주어진 눈금으로(3번째 장은 2번째와 같은 그림, 4번째 장은 초기화).
fn test_stream(encoder: &mut ScreenEncoder, width: u32, height: u32, qualities: &[u8]) -> Vec<(EncodedScreenFrame, Vec<u8>, Vec<u32>)> {
    let mut frames = Vec::new();
    let mut frame = Vec::new();
    for (index, &quality) in qualities.iter().enumerate() {
        encoder.set_quality(quality);
        // 3번째 장은 2번째와 같은 그림이다 — 바뀐 기둥이 없다
        let picture = column_test_bgra(width, height, if index == 3 { 2 } else { index as u32 });
        if index == 4 {
            encoder.request_reset();
        }
        let kind = encoder.encode_bgra(&picture, &mut frame).unwrap();
        frames.push((kind, frame.clone(), encoder.reconstructed_picture()));
    }
    frames
}

#[test]
fn columns_round_trip_to_the_encoder_canvas_and_split_decoders_add_up_to_the_whole() {
    let (width, height) = (520u32, 150u32);
    for columns in [1, 2, 4] {
        let mut encoder = ScreenEncoder::new_with_columns(width, height, 3, columns).unwrap();
        let header = encoder.stream_header();
        assert_eq!(header[8], columns as u8);
        let stream = column_test_stream(&mut encoder, width, height);
        let kinds: Vec<_> = stream.iter().map(|(kind, ..)| *kind).collect();
        use EncodedScreenFrame::*;
        assert_eq!(kinds, [Reset, Difference, Difference, Unchanged, Reset, Difference], "{columns} columns");
        let mut whole = ScreenDecoder::new(&header).unwrap();
        let mut parts: Vec<ScreenDecoder> = (0..columns).map(|column| ScreenDecoder::for_column(&header, column).unwrap()).collect();
        let (mut whole_rgba, mut part_rgba) = (Vec::new(), Vec::new());
        for (index, (kind, frame, canvas)) in stream.iter().enumerate() {
            if *kind == Unchanged {
                assert!(frame.is_empty());
                continue;
            }
            whole.decode(frame).unwrap_or_else(|e| panic!("{columns} columns frame {index}: {e}"));
            assert!(whole.picture() == *canvas, "{columns} columns frame {index}: decoder picture differs from the encoder canvas");
            whole.changed_rects_rgba(&mut whole_rgba);
            let (mut rects, mut rgba) = (Vec::new(), Vec::new());
            for part in &mut parts {
                part.decode(frame).unwrap_or_else(|e| panic!("{columns} columns frame {index}: {e}"));
                rects.extend_from_slice(part.changed_rects());
                part.changed_rects_rgba(&mut part_rgba);
                rgba.extend_from_slice(&part_rgba);
            }
            assert_eq!(rects, whole.changed_rects(), "{columns} columns frame {index}");
            assert!(rgba == whole_rgba, "{columns} columns frame {index}");
            // 뷰어 Worker 가 RGBA 대신 캔버스에서 바로 옮기는 화소(gsc_decode_rects) — 바이트 순서만 다르고 같은 화소다
            let mut from_canvas = Vec::new();
            for part in &parts {
                let (left, stride, pixels) = part.column_canvas().expect("one column");
                for rect in part.changed_rects() {
                    for row in rect.y as usize..(rect.y + rect.height) as usize {
                        let start = row * stride + rect.x as usize - left;
                        from_canvas.extend(pixels[start..start + rect.width as usize].iter().flat_map(|&pixel| (pixel.swap_bytes() >> 8 | 0xFF00_0000).to_le_bytes()));
                    }
                }
            }
            assert!(from_canvas == whole_rgba, "{columns} columns frame {index}: the column canvas does not hold the exported pixels");
            assert!(whole.column_canvas().is_none() || columns == 1);
            let pictures: Vec<Vec<u32>> = parts.iter().map(ScreenDecoder::picture).collect();
            let merged: Vec<u32> = (0..canvas.len()).map(|at| pictures.iter().map(|picture| picture[at]).fold(0, |a, b| a | b)).collect();
            assert!(merged == *canvas, "{columns} columns frame {index}: single-column decoders do not add up");
        }
    }
}

#[test]
fn column_bitstreams_do_not_depend_on_the_thread_count_and_one_column_keeps_the_old_frame_bytes() {
    let (width, height) = (520u32, 150u32);
    for columns in [2, 4] {
        let reference = column_test_stream(&mut ScreenEncoder::new_with_columns(width, height, 1, columns).unwrap(), width, height);
        for threads in [2, 5, 8] {
            let other = column_test_stream(&mut ScreenEncoder::new_with_columns(width, height, threads, columns).unwrap(), width, height);
            assert!(other.iter().map(|f| &f.1).eq(reference.iter().map(|f| &f.1)), "{columns} columns, {threads} threads");
        }
    }
    // 기둥 하나면 장은 기둥 장 그대로다(길이 머리가 없다)
    let mut encoder = ScreenEncoder::new_with_columns(width, height, 2, 1).unwrap();
    let mut frame = Vec::new();
    encoder.encode_bgra(&column_test_bgra(width, height, 0), &mut frame).unwrap();
    assert_eq!(frame[0], 1, "a one-column frame starts with the frame flags");
}

#[test]
fn uneven_columns_keep_their_bytes_whoever_does_the_work() {
    // 1920 폭 넷 = 448 · 448 · 448 · 576 — 기둥들이 풀 하나를 나눠 써 누가 어느 기둥의 일을 하든, 스레드가 기둥보다 적어 넓은 기둥부터 띄우든 같은 장이다
    let (width, height) = (1920u32, 120u32);
    let reference = column_test_stream(&mut ScreenEncoder::new_with_columns(width, height, 1, 4).unwrap(), width, height);
    for threads in [2, 3, 5, 7, 10] {
        let other = column_test_stream(&mut ScreenEncoder::new_with_columns(width, height, threads, 4).unwrap(), width, height);
        assert!(other.iter().map(|f| &f.1).eq(reference.iter().map(|f| &f.1)), "{threads} threads");
    }
}

#[test]
fn four_tall_columns_band_their_exact_layer_alike_at_any_thread_count() {
    // 1080 줄이면 무손실 초기화 장에서 기둥마다 무손실 블록이 4,500 ~ 6,000개라 무손실 층이 띠(넷 · 다섯)로 나뉜다 — 띠 묶음 수(기둥의 스레드 몫,
    // 1 · 3스레드 1, 10스레드 3)가 달라도 같은 장이다
    let (width, height) = (1920u32, 1080u32);
    let stream = |threads: usize| -> Vec<Vec<u8>> {
        let mut encoder = ScreenEncoder::new_with_columns(width, height, threads, 4).unwrap();
        let mut frame = Vec::new();
        (0..2u32)
            .map(|shift| {
                encoder.set_quality(0);
                encoder.encode_bgra(&text_like_bgra(width, height, shift * 3), &mut frame).unwrap();
                frame.clone()
            })
            .collect()
    };
    let reference = stream(1);
    for threads in [3, 10] {
        assert!(stream(threads) == reference, "{threads} threads");
    }
}

#[test]
fn a_first_screen_sent_in_top_row_strips_ends_equal_to_the_whole_picture() {
    // 캡쳐 자식이 실행의 첫 화면을 띠로 낸다: 위쪽 줄만 채운 초기화 장 → 채운 줄을 늘린 차이 장들. 눈금 0 이면 끝에 원본 그대로다
    let (width, height) = (520u32, 301u32);
    let picture = column_test_bgra(width, height, 3);
    let wanted: Vec<u32> = picture.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 0])).collect();
    for columns in [1, 4] {
        let mut encoder = ScreenEncoder::new_with_columns(width, height, 3, columns).unwrap();
        encoder.set_quality(SCREEN_QUALITY_FINEST);
        let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
        let mut frame = Vec::new();
        for (index, rows) in [64u32, 128, 256, height].into_iter().enumerate() {
            let kind = encoder.encode_bgra_rows(&picture[..(width * rows * 4) as usize], rows, &mut frame).unwrap();
            assert_eq!(kind, if index == 0 { EncodedScreenFrame::Reset } else { EncodedScreenFrame::Difference }, "{columns} columns, {rows} rows");
            decoder.decode(&frame).unwrap_or_else(|e| panic!("{columns} columns, {rows} rows: {e}"));
            let shown = decoder.picture();
            assert!(shown == encoder.reconstructed_picture(), "{columns} columns, {rows} rows: decoder differs from the encoder");
            let filled = (width * rows) as usize;
            // 채운 줄은 원본, 그 아래는 아직 검정
            assert!(shown[..filled] == wanted[..filled] && shown[filled..].iter().all(|&pixel| pixel == 0), "{columns} columns, {rows} rows");
        }
        // 줄 수와 맞지 않는 버퍼 · 범위 밖 줄 수는 거절한다
        for (bytes, rows) in [((width * 10 * 4) as usize, 11), (0, 0), ((width * (height + 1) * 4) as usize, height + 1)] {
            assert!(matches!(encoder.encode_bgra_rows(&vec![0; bytes], rows, &mut frame), Err(ScreenCodecError::BadSize(_))), "{rows} rows in {bytes} bytes");
        }
    }
}

#[test]
fn a_change_inside_one_column_sends_only_that_column() {
    let (width, height) = (520u32, 96u32);
    let mut encoder = ScreenEncoder::new_with_columns(width, height, 2, 4).unwrap();
    let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
    let mut picture = text_like_bgra(width, height, 0);
    let mut frame = Vec::new();
    encoder.encode_bgra(&picture, &mut frame).unwrap();
    decoder.decode(&frame).unwrap();
    // 세 번째 기둥(256 ~ 384) 안의 화소 하나
    let at = ((40 * width + 300) * 4) as usize;
    picture[at] ^= 0x55;
    assert_eq!(encoder.encode_bgra(&picture, &mut frame).unwrap(), EncodedScreenFrame::Difference);
    let lengths: Vec<u32> = frame[..12].chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    assert_eq!(&lengths[..2], [0, 0]);
    assert_eq!(frame.len(), 12 + lengths[2] as usize, "the last column did not change either");
    decoder.decode(&frame).unwrap();
    assert!(decoder.changed_rects().iter().all(|rect| rect.x >= 256 && rect.x + rect.width <= 384), "{:?}", decoder.changed_rects());
    assert!(displayed_bgra(&decoder) == picture);
    let mut untouched = ScreenDecoder::for_column(&encoder.stream_header(), 0).unwrap();
    assert_eq!(untouched.decode(&frame), Err(ScreenCodecError::NeedsReset));
    assert_eq!(encoder.encode_bgra(&picture, &mut frame).unwrap(), EncodedScreenFrame::Unchanged);
    assert!(frame.is_empty());
    // 멈춘 화면의 초기화는 모든 기둥이 함께다
    assert_eq!(encoder.encode_last_picture_as_reset(&mut frame), EncodedScreenFrame::Reset);
    untouched.decode(&frame).unwrap();
    decoder.decode(&frame).unwrap();
    assert!(displayed_bgra(&decoder) == picture);
}

#[test]
fn broken_column_lengths_counts_and_partial_resets_are_refused_without_panicking() {
    let (width, height) = (520u32, 96u32);
    let mut encoder = ScreenEncoder::new_with_columns(width, height, 2, 4).unwrap();
    let header = encoder.stream_header();
    let mut reset = Vec::new();
    encoder.encode_bgra(&column_test_bgra(width, height, 0), &mut reset).unwrap();
    let mut difference = Vec::new();
    encoder.encode_bgra(&column_test_bgra(width, height, 1), &mut difference).unwrap();
    let length = |frame: &[u8], column: usize| u32::from_le_bytes(frame[column * 4..column * 4 + 4].try_into().unwrap()) as usize;
    let mut cases: Vec<(&str, Vec<u8>)> = vec![("empty", Vec::new()), ("lengths only", difference[..12].to_vec()), ("cut inside the lengths", difference[..7].to_vec())];
    let mut past_end = difference.clone();
    past_end[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    cases.push(("a length past the end", past_end));
    cases.push(("all lengths zero and nothing after", vec![0; 12]));
    // 첫 기둥만 초기화 장, 나머지는 차이 장
    let mut mixed = Vec::new();
    let first_reset = &reset[12..12 + length(&reset, 0)];
    let mut rest = 12 + length(&difference, 0);
    let mut parts: Vec<&[u8]> = vec![first_reset];
    for column in 1..3 {
        parts.push(&difference[rest..rest + length(&difference, column)]);
        rest += length(&difference, column);
    }
    parts.push(&difference[rest..]);
    crate::screen_columns::join_column_frames(&parts, &mut mixed);
    cases.push(("a reset in one column only", mixed));
    let mut shifted = difference.clone();
    shifted[0] = shifted[0].wrapping_add(1);
    cases.push(("one byte moved between columns", shifted));
    for (what, frame) in cases {
        let mut decoder = ScreenDecoder::new(&header).unwrap();
        decoder.decode(&reset).unwrap();
        assert!(decoder.decode(&frame).is_err(), "{what}");
        assert_eq!(decoder.decode(&difference), Err(ScreenCodecError::NeedsReset), "{what}: the decoder waits for a reset");
    }
    let mut bad_headers: Vec<Vec<u8>> = [0u8, 5, 9].iter().map(|&count| [&header[..8], &[count]].concat()).collect();
    bad_headers.push(header[..8].to_vec());
    bad_headers.push([&header[..], &[0]].concat());
    // 폭 16 은 기둥 넷으로 못 나눈다
    bad_headers.push([&b"GSC1\x10\0\x10\0"[..], &[4]].concat());
    for bad in &bad_headers {
        assert!(ScreenDecoder::new(bad).is_err(), "{bad:?}");
    }
    assert!(ScreenDecoder::for_column(&header, 4).is_err());
    assert!(ScreenDecoder::for_column(&header, 3).is_ok());
    assert!(ScreenEncoder::new_with_columns(16, 16, 1, 2).is_err());
}

/// 프로필은 스트림 머리 하나에만 있다 — 화면 프로필은 gsc1 머리 그대로(`GSC1`, 코덱 인자 0바이트), 동영상 프로필은 `GSC2` + 프로필 바이트 1.
/// 동영상 프로필은 변환층의 색 잔차가 반 해상도라 변환 MB 가 있는 장의 바이트 · 화소가 화면 프로필과 다르다 — 그 장들이 홀수 크기 · 기둥
/// 하나 · 넷에서 인코더가 쥔 화면 그대로 풀리고, 스레드 수(1 · 3 · 8 · 16)와 무관하게 같은 바이트다. 720 폭 넷은 동영상 프로필의 경계가 화면 프로필과
/// 다른 폭이다(128 · 192 · 192 · 208 — `screen_column_edges`).
#[test]
fn the_profile_lives_in_the_stream_header_and_video_frames_decode_to_the_encoder_picture() {
    let (width, height) = (520u32, 150u32);
    let screen = ScreenEncoder::new_with_columns(width, height, 2, 4).unwrap();
    let video = ScreenEncoder::new_with_profile(width, height, 2, 4, ScreenCodecProfile::Video).unwrap();
    let (screen_header, video_header) = (screen.stream_header(), video.stream_header());
    assert_eq!(screen_header, [&b"GSC1"[..], &(width as u16).to_le_bytes(), &(height as u16).to_le_bytes(), &[4]].concat());
    assert_eq!(ScreenEncoder::new_with_profile(width, height, 2, 4, ScreenCodecProfile::Screen).unwrap().stream_header(), screen_header);
    assert_eq!(video_header, [&b"GSC2"[..], &screen_header[4..], &[1]].concat());
    assert_eq!((screen_stream_codec_name(&screen_header), screen_stream_codec_name(&video_header)), (Ok(SCREEN_CODEC_NAME), Ok(SCREEN_CODEC_VIDEO_NAME)));
    assert_eq!(screen_stream_size(&video_header), screen_stream_size(&screen_header));
    // 눈금 40 · 48 · 36 의 장에는 변환 MB 가 있다(눈금 24 · 8 인 `column_test_stream` 에는 없어 두 프로필이 같은 바이트다)
    let qualities = [0u8, 40, 48, 40, 0, 36];
    let mut differs = false;
    for (width, height, columns) in [(520u32, 150u32, 4usize), (333, 190, 1), (333, 190, 4), (97, 61, 1), (720, 70, 4)] {
        let screen = test_stream(&mut ScreenEncoder::new_with_columns(width, height, 1, columns).unwrap(), width, height, &qualities);
        let streams: Vec<_> = [1, 3, 8, 16]
            .iter()
            .map(|&threads| test_stream(&mut ScreenEncoder::new_with_profile(width, height, threads, columns, ScreenCodecProfile::Video).unwrap(), width, height, &qualities))
            .collect();
        for (threads, stream) in [3, 8, 16].iter().zip(&streams[1..]) {
            assert!(stream.iter().map(|f| &f.1).eq(streams[0].iter().map(|f| &f.1)), "{width}x{height} {columns} columns: {threads} threads");
        }
        differs |= screen.iter().zip(&streams[0]).any(|(s, v)| s.1 != v.1);
        let header = ScreenEncoder::new_with_profile(width, height, 1, columns, ScreenCodecProfile::Video).unwrap().stream_header();
        let mut decoders: Vec<ScreenDecoder> = std::iter::once(ScreenDecoder::new(&header).unwrap()).chain((0..columns).map(|c| ScreenDecoder::for_column(&header, c).unwrap())).collect();
        for (index, (kind, frame, picture)) in streams[0].iter().enumerate() {
            if *kind != EncodedScreenFrame::Unchanged {
                for decoder in decoders.iter_mut() {
                    decoder.decode(frame).unwrap_or_else(|e| panic!("{width}x{height} {columns} columns frame {index}: {e}"));
                }
            }
            assert_eq!(&decoders[0].picture(), picture, "{width}x{height} {columns} columns frame {index}");
        }
    }
    assert!(differs, "the video profile codes some transform frame differently");

    // 프로필 바이트는 정확히 하나 · 값 1 만. GSC1 머리에 붙은 바이트 · 다른 매직도 거절한다
    let fixed = &screen_header[4..];
    let mut refused: Vec<Vec<u8>> = [0u8, 2, 255].iter().map(|&profile| [&b"GSC2"[..], fixed, &[profile]].concat()).collect();
    refused.push([&b"GSC2"[..], fixed].concat());
    refused.push([&b"GSC2"[..], fixed, &[1, 1]].concat());
    refused.push([&b"GSC1"[..], fixed, &[1]].concat());
    refused.push([&b"GSC4"[..], fixed, &[1]].concat());
    for header in &refused {
        assert!(ScreenDecoder::new(header).is_err(), "{header:?}");
        assert!(screen_stream_codec_name(header).is_err(), "{header:?}");
    }
}

/// 큰 블록 프로필의 머리는 `GSC3` · 폭 · 높이뿐이고 기둥은 하나다. 홀수 크기 · 아주 작은 크기에서 부호기가 쥔 화면 그대로 풀리고 스레드 수와
/// 무관하게 같은 바이트다. 너무 큰 화면은 부호기 · 복호기 모두 거절한다.
#[test]
fn the_large_block_profile_has_a_bare_header_one_column_and_decodes_to_the_encoder_picture() {
    let large = |width, height, threads, columns| ScreenEncoder::new_with_profile(width, height, threads, columns, ScreenCodecProfile::LargeBlock);
    let header = large(520, 150, 2, 1).unwrap().stream_header();
    assert_eq!(header, [&b"GSC3"[..], &520u16.to_le_bytes(), &150u16.to_le_bytes()].concat());
    assert_eq!(screen_stream_codec_name(&header), Ok(SCREEN_CODEC_LARGE_BLOCK_NAME));
    assert_eq!(screen_stream_size(&header), Ok(ScreenStreamSize { width: 520, height: 150 }));
    for refused in [[&header[..], &[1]].concat(), header[..7].to_vec()] {
        assert!(ScreenDecoder::new(&refused).is_err() && screen_stream_codec_name(&refused).is_err(), "{refused:?}");
    }
    assert!(large(520, 150, 2, 2).is_err(), "one column only");
    assert!(ScreenDecoder::for_column(&header, 1).is_err());
    assert!(large(8192, 8192, 1, 1).is_err() && ScreenDecoder::new(&[&b"GSC3"[..], &8192u16.to_le_bytes(), &8192u16.to_le_bytes()].concat()).is_err(), "too large");
    for (width, height) in [(1, 1), (9, 7), (17, 33), (97, 61), (333, 190), (720, 70)] {
        let streams = [1, 3, 8].map(|threads| test_stream(&mut large(width, height, threads, 1).unwrap(), width, height, &[0, 40, 48, 40, 32, 36]));
        assert!(streams[1..].iter().all(|stream| stream.iter().map(|f| &f.1).eq(streams[0].iter().map(|f| &f.1))), "{width}x{height}: thread count");
        let mut decoder = ScreenDecoder::new(&large(width, height, 1, 1).unwrap().stream_header()).unwrap();
        for (index, (kind, frame, picture)) in streams[0].iter().enumerate() {
            if *kind != EncodedScreenFrame::Unchanged {
                decoder.decode(frame).unwrap_or_else(|e| panic!("{width}x{height} frame {index}: {e}"));
            }
            assert!(&decoder.picture() == picture, "{width}x{height} frame {index}");
        }
    }
}

#[test]
fn the_codec_depends_on_nothing() {
    let manifest = include_str!("../Cargo.toml");
    assert!(!manifest.contains("dependencies]"), "gpv-screen-codec must stay free of dependencies");
}
