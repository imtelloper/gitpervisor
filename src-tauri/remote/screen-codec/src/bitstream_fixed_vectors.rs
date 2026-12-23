//! 고정 벡터 — 작은 그림 몇 장의 비트열과 복원 화소를 해시로 박아 둔다. 비트열(또는 복원 화소)이 바뀌면 이 시험이 빨개진다.
//!
//! **값을 고치기 전에**: 비트열이 바뀌는 변경이면 그 프로필의 이름(`SCREEN_CODEC_NAME` · `SCREEN_CODEC_VIDEO_NAME`)을 새 이름으로 올려야 한다(gsc2 는 이미 동영상 프로필의 것이다). 배포된 뷰어는 이름으로 디코더를 고르므로,
//! 이름은 그대로 두고 값만 고치면 옛 뷰어가 새 스트림을 틀리게 푼다. 같은 벡터가 x86_64(AVX2 · 스칼라) · aarch64 · wasm32 에서
//! 같은 해시를 내야 한다 — 세 아키텍처가 같은 화소를 낸다는 근거가 이 표다.

use crate::*;

/// FNV-1a 64 — 아키텍처와 무관한 바이트 해시(시험 전용).
pub(crate) fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// 결정적 그림: 글자 무늬 + 부드러운 사진 조각(변환층이 고르게) + 장마다 움직이는 창.
fn fixed_vector_picture(width: u32, height: u32, frame: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let in_photo = x >= width / 2 && y >= height / 3;
            let in_window = (x + 160 - frame * 5) % 160 < 40 && y / 8 % 5 != 0 && y < height / 3;
            let pixel = if in_photo {
                let (u, v) = (x + frame * 3, y + frame);
                let wave = (u * 7 + v * 5 + (u * v) / 13) % 256;
                [wave as u8, ((u * 3 + wave) % 256) as u8, ((v * 11 + u) % 256) as u8]
            } else if in_window {
                [0x30, 0x80, 0xe0]
            } else {
                let ink = (x / 2).wrapping_mul(2654435761).rotate_left(y / 3 % 7) % 5 == 0 && y % 16 < 11;
                if ink { [0x20, 0x30, 0x40] } else { [0xfa, 0xf8, 0xf6] }
            };
            out.extend([pixel[0], pixel[1], pixel[2], 0xff]);
        }
    }
    out
}

/// (폭, 높이, 장마다 눈금, 기둥 수) → 장마다 (바이트 수, 비트열 해시, 복원 화소 해시)
fn fixed_vector_run(width: u32, height: u32, qualities: &[u8], threads: usize, profile: ScreenCodecProfile, columns: usize) -> Vec<(usize, u64, u64)> {
    let mut encoder = ScreenEncoder::new_with_profile(width, height, threads, columns, profile).unwrap();
    let mut decoder = ScreenDecoder::new(&encoder.stream_header()).unwrap();
    let mut frame = Vec::new();
    let mut results = Vec::new();
    for (index, &quality) in qualities.iter().enumerate() {
        encoder.set_quality(quality);
        let kind = encoder.encode_bgra(&fixed_vector_picture(width, height, index as u32), &mut frame).unwrap();
        if kind != EncodedScreenFrame::Unchanged {
            decoder.decode(&frame).unwrap();
        }
        let shown = decoder.picture().into_iter().flat_map(|p| p.to_le_bytes());
        results.push((frame.len(), fnv1a64(frame.iter().copied()), fnv1a64(shown)));
    }
    results
}

const FIXED_VECTOR_CASES: [(u32, u32, &[u8]); 3] = [(64, 48, &[0, 0, 0]), (200, 120, &[24, 24, 40, 8]), (333, 190, &[0, 20, 8, 63, 16])];

/// 아래 표는 `cargo test fixed_vector -- --nocapture` 가 찍는 값을 옮긴 것이다(위 머리 주석의 규칙을 먼저 읽을 것).
const FIXED_VECTOR_EXPECTED: [&[(usize, u64, u64)]; 3] = [
    &[(727, 0x2c758cb9bc11fad3, 0x3fb08d658e56fbf5), (253, 0x57d91ef24449aa9d, 0x02aebe0a68e68923), (131, 0x76ab1fc53c8d2050, 0x2d784b9160ecddff)],
    &[
        (5988, 0xfee6fac35ec0447d, 0x50bda6f9f056dedb),
        (781, 0xd67e029a405fc66c, 0x38e599ebd2ecb5cd),
        (548, 0xde23f55a3499a95b, 0xfe6b950ec9e97be0),
        (442, 0x5f8cdb55567e9e22, 0xe339029e4685b18a),
    ],
    &[
        (17240, 0x6656d81b26ef5598, 0x73042989788f578f),
        (1053, 0x68e9439823fc76ac, 0x0bf788bf0ba7cdf6),
        (749, 0xa723ad5f1ad27dd0, 0x3835186d054d1a19),
        (483, 0xb83292c352a9e06f, 0x13a5a12b13e68cd9),
        (1155, 0xab20c28c7dcc0340, 0x355d49e70aaf702a),
    ],
];

#[test]
fn fixed_vectors_keep_their_bitstream_and_pixels_on_every_architecture() {
    assert_fixed_vectors(ScreenCodecProfile::Screen, &FIXED_VECTOR_EXPECTED);
}

/// 동영상 프로필(색 잔차 반 해상도)의 같은 세 경우(첫 경우는 무손실 장뿐이라 화면 프로필과 같은 장이다) — gsc2 비트열의 닻이다(2026-12-23 얼림). 이 값이
/// 바뀌면 gsc2 비트열이 바뀐 것이다 — 값을 고치지 말고 DOCS/remote-screen-codec-design.md §4.6 대로 이름을 올린다. 커널 벌(AVX2 · wasm simd128)이 스칼라와 같은 화소를 내는지도 이것으로 본다.
const VIDEO_FIXED_VECTOR_EXPECTED: [&[(usize, u64, u64)]; 3] = [
    &[(727, 0x2c758cb9bc11fad3, 0x3fb08d658e56fbf5), (253, 0x57d91ef24449aa9d, 0x02aebe0a68e68923), (131, 0x76ab1fc53c8d2050, 0x2d784b9160ecddff)],
    &[
        (5988, 0xfee6fac35ec0447d, 0x50bda6f9f056dedb),
        (781, 0xd67e029a405fc66c, 0x38e599ebd2ecb5cd),
        (545, 0x87bb17d90eb17512, 0x16fd2e9d6e169ce4),
        (441, 0x8ab289a00677dbef, 0xfec1968edf413624),
    ],
    &[
        (17240, 0x6656d81b26ef5598, 0x73042989788f578f),
        (1021, 0x7d9f84c8ea4d05b0, 0xf90f1a0f231dc73c),
        (748, 0x50db0bff446c5b18, 0x3835186d054d1a19),
        (451, 0x380574767cf42f40, 0xb2c48a70deb15b4a),
        (1048, 0xd9ec4a453e35a27a, 0x88365b8e6182691a),
    ],
];

#[test]
fn video_profile_fixed_vectors_keep_their_bitstream_and_pixels_on_every_architecture() {
    assert_fixed_vectors(ScreenCodecProfile::Video, &VIDEO_FIXED_VECTOR_EXPECTED);
}

/// 동영상 프로필 · 기둥 넷 · 고르지 않은 폭 — 위 표는 모두 기둥 하나라 동영상 프로필의 기둥 경계 식을 보지 못한다. 720 폭이면 경계가
/// 128 · 192 · 192 · 208 이다(화면 프로필은 128 · 128 · 128 · 336). 경계 식을 바꾸면 값이 바뀐다 — gsc2 비트열의 일부라(2026-12-23 얼림) 값이 바뀌면 §4.6 대로 이름을 올린다.
const VIDEO_COLUMNS_FIXED_VECTOR_CASE: (u32, u32, usize, &[u8]) = (720, 64, 4, &[0, 20, 40, 8]);
const VIDEO_COLUMNS_FIXED_VECTOR_EXPECTED: &[(usize, u64, u64)] = &[
    (10245, 0x59f3a09e97bb7239, 0x4a87f5fdd513294f),
    (1346, 0x36adda3e04ed9f8d, 0xb005e7543cfef573),
    (843, 0xb9e32007c7f59c5a, 0xee7e2178a899c375),
    (791, 0x50cc2798e709359c, 0x99641a231a353dad),
];

#[test]
fn video_profile_uneven_columns_keep_their_bitstream_and_pixels() {
    let (width, height, columns, qualities) = VIDEO_COLUMNS_FIXED_VECTOR_CASE;
    let frames = fixed_vector_run(width, height, qualities, 1, ScreenCodecProfile::Video, columns);
    let line: Vec<String> = frames.iter().map(|(len, bits, pixels)| format!("({len}, {bits:#018x}, {pixels:#018x})")).collect();
    println!("Video {width}x{height} in {columns} columns: &[{}],", line.join(", "));
    assert_eq!(fixed_vector_run(width, height, qualities, 8, ScreenCodecProfile::Video, columns), frames, "thread count changed the bitstream");
    assert_eq!(frames.as_slice(), VIDEO_COLUMNS_FIXED_VECTOR_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}

fn assert_fixed_vectors(profile: ScreenCodecProfile, expected: &[&[(usize, u64, u64)]; 3]) {
    let run = |width: u32, height: u32, qualities: &[u8], threads: usize| fixed_vector_run(width, height, qualities, threads, profile, screen_codec_columns(width, height));
    let actual: Vec<Vec<(usize, u64, u64)>> = FIXED_VECTOR_CASES.iter().map(|&(width, height, qualities)| run(width, height, qualities, 1)).collect();
    for (case, frames) in actual.iter().enumerate() {
        let line: Vec<String> = frames.iter().map(|(len, bits, pixels)| format!("({len}, {bits:#018x}, {pixels:#018x})")).collect();
        println!("{profile:?} case {case}: &[{}],", line.join(", "));
    }
    for (&(width, height, qualities), (frames, expected)) in FIXED_VECTOR_CASES.iter().zip(actual.iter().zip(expected)) {
        assert_eq!(&run(width, height, qualities, 8), frames, "{profile:?} {width}x{height}: thread count changed the bitstream");
        assert_eq!(frames.as_slice(), *expected, "{profile:?} {width}x{height}: bitstream or pixels changed — see the module comment before updating");
    }
}
