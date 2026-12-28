//! 고정 벡터 — 작은 그림 몇 장의 비트열과 복원 화소를 해시로 박아 둔다. 비트열(또는 복원 화소)이 바뀌면 이 시험이 빨개진다.
//!
//! **값을 고치기 전에**: 비트열이 바뀌는 변경이면 그 프로필의 이름(`SCREEN_CODEC_NAME` · `SCREEN_CODEC_VIDEO_NAME` · `SCREEN_CODEC_LARGE_BLOCK_NAME`)을 새 이름으로 올려야 한다(stc2 · stc3 은 이미 다른 프로필의 것이다). 배포된 뷰어는 이름으로 디코더를 고르므로,
//! 이름은 그대로 두고 값만 고치면 옛 뷰어가 새 스트림을 틀리게 푼다. 같은 벡터가 x86_64(AVX2 · 스칼라) · aarch64 · wasm32 에서
//! 같은 해시를 내야 한다 — 세 아키텍처가 같은 화소를 낸다는 근거가 이 표다.
//!
//! 장면 열 · 요약의 비트열 해시는 스트림 머리부터 센다 — 머리의 이름(매직)만 바꿔도 달라진다. 2026-12-28 에 GSC → STC 로 바꿀 때는 새 스트림에 옛 매직을
//! 넣어 옛 값이 그대로 나오는 것을 본 뒤에 옮겨 적었다(바이트 합 · 화소 해시는 하나도 바뀌지 않았다).

use crate::*;

/// FNV-1a 64 — 아키텍처와 무관한 바이트 해시(시험 전용).
pub(crate) fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// 장마다 가로 5/4 · 세로 3/4 화소씩 흐르며 천천히 밝아지는 매끈한 그림의 화소. 큰 블록 프로필의 열은 이것을 쓴다 — 아래의 흐르는 무늬는 잡음에 가까워
/// 큰 블록 변환층이 거의 고르지 않는다.
fn drifting_pixel(x: u32, y: u32, frame: u32) -> [u8; 3] {
    // 1/4 화소 단위
    let (u, v) = (4 * x + 5 * frame, 4 * y + 3 * frame);
    let knot = |seed: u32, i: u32, j: u32| (i.wrapping_mul(0x9E37_79B1) ^ j.wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D)).wrapping_mul(0x27D4_EB2F) >> 24;
    let smooth = |seed: u32, cell: u32| {
        let (i, j, a, b) = (u / cell, v / cell, u % cell, v % cell);
        let row = |j: u32| knot(seed, i, j) * (cell - a) + knot(seed, i + 1, j) * a;
        (row(j) * (cell - b) + row(j + 1) * b) / (cell * cell)
    };
    let (light, base) = (64 + 2 * (frame % 20), smooth(1, 96) + smooth(2, 28) / 3);
    [3, 4, 5].map(|seed| ((base + smooth(seed, 160) / 2) * light / 208).min(255) as u8)
}

/// 결정적 그림: 글자 무늬 + 부드러운 사진 조각(변환층이 고르게) + 장마다 움직이는 창.
fn fixed_vector_picture(width: u32, height: u32, frame: u32, profile: ScreenCodecProfile) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let in_photo = x >= width / 2 && y >= height / 3;
            let in_window = (x + 160 - frame * 5) % 160 < 40 && y / 8 % 5 != 0 && y < height / 3;
            let pixel = if in_photo && profile == ScreenCodecProfile::LargeBlock {
                drifting_pixel(x, y, frame)
            } else if in_photo {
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
        let kind = encoder.encode_bgra(&fixed_vector_picture(width, height, index as u32, profile), &mut frame).unwrap();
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

/// 동영상 프로필(색 잔차 반 해상도)의 같은 세 경우(첫 경우는 무손실 장뿐이라 화면 프로필과 같은 장이다) — stc2 비트열의 닻이다(2026-12-23 얼림). 이 값이
/// 바뀌면 stc2 비트열이 바뀐 것이다 — 값을 고치지 말고 DOCS/remote-screen-codec-design.md §4.6 대로 이름을 올린다. 커널 벌(AVX2 · wasm simd128)이 스칼라와 같은 화소를 내는지도 이것으로 본다.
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

/// 큰 블록 프로필(stc3)의 같은 세 경우 — stc3 비트열의 닻이다. 값이 바뀌면 stc3 비트열이 바뀐 것이다(위와 같은 규칙).
const LARGE_BLOCK_FIXED_VECTOR_EXPECTED: [&[(usize, u64, u64)]; 3] = [
    &[
        (783, 0xd61c0ea56f0ee51d, 0x2124d4eddb816087),
        (729, 0xb607e629e0a60b1d, 0xe1a5aa5b8e6c7390),
        (715, 0x713c66eef04d6ca2, 0xbd8ac699c48f8efb),
    ],
    &[
        (1383, 0x78bdafe5292c1022, 0x3da9549d4e6f262b),
        (331, 0x5c3dfd9574afa6d0, 0x554b15ebe4a70a78),
        (170, 0xbd7c4f53ff9683ff, 0xdff02cb4031bf51a),
        (1567, 0x4c2bbd2981224655, 0x0fec7ebfc53692d6),
    ],
    &[
        (14298, 0xde4706a3e056ebfe, 0xc934de5f3094d1aa),
        (564, 0xdc61baeb56ec0d1f, 0x6da8892f7c5fb9b7),
        (1710, 0xd350aa66e50f8b4e, 0x06900de02dbdac1a),
        (89, 0x5a76ef122e272371, 0xe839e152e6dad55c),
        (1537, 0x1d6b77d5c4e794d9, 0x8d61d52564f652ee),
    ],
];

#[test]
fn large_block_profile_fixed_vectors_keep_their_bitstream_and_pixels_on_every_architecture() {
    assert_fixed_vectors(ScreenCodecProfile::LargeBlock, &LARGE_BLOCK_FIXED_VECTOR_EXPECTED);
}

/// 동영상 프로필 · 기둥 넷 · 고르지 않은 폭 — 위 표는 모두 기둥 하나라 동영상 프로필의 기둥 경계 식을 보지 못한다. 720 폭이면 경계가
/// 128 · 192 · 192 · 208 이다(화면 프로필은 128 · 128 · 128 · 336). 경계 식을 바꾸면 값이 바뀐다 — stc2 비트열의 일부라(2026-12-23 얼림) 값이 바뀌면 §4.6 대로 이름을 올린다.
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

// ---- 장면 열 — 위 표가 못 덮는 갈래(장이 여럿 이어질 때의 상태 넘김)를 박아 둔다 ----
//
// 인코더 속을 바꿀 때(같은 바이트를 덜 일해서 내기) 바이트가 그대로인지 보는 근거는 이 해시뿐이다. 같은 빌드 안에서 두 길을 견주는
// 시험(지도 있는 길 · 없는 길, 스레드 1 · 8)은 함께 쓰는 단계가 바뀌면 두 쪽이 같이 바뀌어 잡지 못한다. 그림은 이 파일 안에서만 만든다 —
// 다른 시험의 그림 도우미를 고쳐도 기준 값이 움직이지 않게.

/// 열 한 장의 할 일 — 그림을 고친 뒤(또는 그대로) 인코더에 넘긴다. 좌표 · 크기는 화소이고 그림 밖으로 넘친 몫은 자른다.
#[derive(Clone, Copy, Debug)]
enum SequenceStep {
    Still,
    /// 8x8 하나를 장마다 다른 단색으로
    Block(u32, u32),
    /// 사각형을 장마다 다른 단색으로
    Fill(u32, u32, u32, u32),
    /// 사각형 안에 장마다 글자 한 칸(8x16)씩, 왼쪽 위부터
    Typing(u32, u32, u32, u32),
    /// (x, y) 의 한 변 `edge` 정사각형을 (x2, y2) 로 베낀다 — 같은 화면 복사, 벡터 목록이 바뀌는 갈래
    Paste(u32, u32, u32, u32, u32),
    /// 사각형에 장마다 흐르는 무늬(모든 화소가 바뀐다 — 변환층)
    Flow(u32, u32, u32, u32),
    /// 사각형에 장마다 흐르는 매끈한 그림(`drifting_pixel`)
    Drift(u32, u32, u32, u32),
    /// 글자 바탕 전체를 n 줄 더 굴린다(사각형으로 그린 것은 지워진다)
    Scroll(u32),
    /// 초기화를 청한 뒤 그대로 넘긴다
    Reset,
    /// `encode_last_picture_as_reset`
    LastAsReset,
    /// 위 n 줄만 넘긴다(첫 화면 띠)
    Rows(u32),
}

struct SequenceCase {
    name: &'static str,
    width: u32,
    height: u32,
    profile: ScreenCodecProfile,
    columns: usize,
    /// 장 i 의 눈금 = qualities[i % len]
    qualities: Vec<u8>,
    steps: Vec<SequenceStep>,
}

fn sequence_text_pixel(x: u32, y: u32, shift: u32) -> [u8; 4] {
    let row = y + shift;
    let ink = ((x / 2).wrapping_mul(0x9E37_79B1) ^ (row / 3).wrapping_mul(0x85EB_CA77)).rotate_left(11) % 5 == 0 && row % 14 < 10;
    if ink { [0x24, 0x34, 0x48, 0xff] } else { [0xf6, 0xf4, 0xf2, 0xff] }
}

fn sequence_text_picture(width: u32, height: u32, shift: u32) -> Vec<u8> {
    (0..height).flat_map(|y| (0..width).flat_map(move |x| sequence_text_pixel(x, y, shift))).collect()
}

fn sequence_paint(picture: &mut [u8], width: u32, height: u32, (x, y, w, h): (u32, u32, u32, u32), mut pixel: impl FnMut(u32, u32) -> [u8; 4]) {
    for py in y.min(height)..(y + h).min(height) {
        for px in x.min(width)..(x + w).min(width) {
            let at = ((py * width + px) * 4) as usize;
            picture[at..at + 4].copy_from_slice(&pixel(px, py));
        }
    }
}

fn sequence_apply(step: SequenceStep, picture: &mut Vec<u8>, width: u32, height: u32, frame: u32, shift: &mut u32) {
    let color = [(frame * 37 % 256) as u8, ((frame * 91 + 40) % 256) as u8, ((frame * 13 + 200) % 256) as u8, 0xff];
    match step {
        SequenceStep::Still | SequenceStep::Reset | SequenceStep::LastAsReset | SequenceStep::Rows(_) => {}
        SequenceStep::Block(x, y) => sequence_paint(picture, width, height, (x, y, 8, 8), |_, _| color),
        SequenceStep::Fill(x, y, w, h) => sequence_paint(picture, width, height, (x, y, w, h), |_, _| color),
        SequenceStep::Typing(x, y, w, h) => {
            let (cells_wide, cells_high) = ((w / 8).max(1), (h / 16).max(1));
            let cell = frame % (cells_wide * cells_high);
            let (left, top) = (x + cell % cells_wide * 8, y + cell / cells_wide * 16);
            sequence_paint(picture, width, height, (left, top, 8, 16), |px, py| {
                let (dx, dy) = (px - left, py - top);
                let ink = (1..7).contains(&dx) && (3..13).contains(&dy) && (frame.wrapping_mul(0x2545_F491) ^ (dx * 7 + dy * 3)).rotate_left(dy) % 3 == 0;
                if ink { [0x24, 0x34, 0x48, 0xff] } else { [0xf6, 0xf4, 0xf2, 0xff] }
            });
        }
        SequenceStep::Paste(from_x, from_y, to_x, to_y, edge) => {
            if from_x >= width || to_x >= width {
                return;
            }
            let length = (edge.min(width - from_x).min(width - to_x) * 4) as usize;
            for row in 0..edge {
                let (source_y, target_y) = (from_y + row, to_y + row);
                if source_y < height && target_y < height {
                    let source = ((source_y * width + from_x) * 4) as usize;
                    picture.copy_within(source..source + length, ((target_y * width + to_x) * 4) as usize);
                }
            }
        }
        SequenceStep::Flow(x, y, w, h) => sequence_paint(picture, width, height, (x, y, w, h), |px, py| {
            let (u, v) = (px + frame * 3, py + frame);
            let wave = (u * 7 + v * 5 + u * v / 13) % 256;
            [wave as u8, ((u * 3 + wave) % 256) as u8, ((v * 11 + u) % 256) as u8, 0xff]
        }),
        SequenceStep::Drift(x, y, w, h) => sequence_paint(picture, width, height, (x, y, w, h), |px, py| {
            let [b, g, r] = drifting_pixel(px, py, frame);
            [b, g, r, 0xff]
        }),
        SequenceStep::Scroll(rows) => {
            *shift += rows;
            *picture = sequence_text_picture(width, height, *shift);
        }
    }
}

/// 열 하나를 끝까지 부호화하고 풀어 (바이트 합, 장마다 [길이 u32 LE][바이트] 를 이은 것의 해시, 장마다 디코더 화면 해시를 이은 것의 해시).
fn sequence_run(case: &SequenceCase, threads: usize) -> (usize, u64, u64) {
    sequence_run_watched(case, threads, &mut |_| {})
}

/// `watch` 는 장을 하나 풀 때마다 디코더를 본다.
fn sequence_run_watched(case: &SequenceCase, threads: usize, watch: &mut dyn FnMut(&mut ScreenDecoder)) -> (usize, u64, u64) {
    let (width, height) = (case.width, case.height);
    let mut encoder = ScreenEncoder::new_with_profile(width, height, threads, case.columns, case.profile).unwrap();
    let mut stream = encoder.stream_header();
    let mut decoder = ScreenDecoder::new(&stream).unwrap();
    let mut picture = sequence_text_picture(width, height, 0);
    let (mut shift, mut total, mut frame, mut shown) = (0, 0, Vec::new(), Vec::new());
    for (index, &step) in case.steps.iter().enumerate() {
        encoder.set_quality(case.qualities[index % case.qualities.len()]);
        sequence_apply(step, &mut picture, width, height, index as u32, &mut shift);
        let kind = match step {
            SequenceStep::Reset => {
                encoder.request_reset();
                encoder.encode_bgra(&picture, &mut frame).unwrap()
            }
            SequenceStep::LastAsReset => encoder.encode_last_picture_as_reset(&mut frame),
            SequenceStep::Rows(rows) => {
                let rows = rows.clamp(1, height);
                encoder.encode_bgra_rows(&picture[..(width * rows * 4) as usize], rows, &mut frame).unwrap()
            }
            _ => encoder.encode_bgra(&picture, &mut frame).unwrap(),
        };
        if kind != EncodedScreenFrame::Unchanged {
            decoder.decode(&frame).unwrap_or_else(|why| panic!("{} {threads} threads frame {index} ({step:?}): {why}", case.name));
            watch(&mut decoder);
        }
        total += frame.len();
        stream.extend((frame.len() as u32).to_le_bytes());
        stream.extend_from_slice(&frame);
        shown.extend(fnv1a64(decoder.picture().into_iter().flat_map(|p| p.to_le_bytes())).to_le_bytes());
    }
    (total, fnv1a64(stream), fnv1a64(shown))
}

fn sequence_case(name: &'static str, (width, height): (u32, u32), profile: ScreenCodecProfile, columns: usize, qualities: &[u8], pattern: &[SequenceStep]) -> SequenceCase {
    SequenceCase { name, width, height, profile, columns, qualities: qualities.to_vec(), steps: pattern.iter().copied().cycle().take(SEQUENCE_FRAMES).collect() }
}

const SEQUENCE_FRAMES: usize = 40;

/// 기둥 경계 — 화면 프로필: 1366x768 넷 0 · 320 · 640 · 960 · 1368, 1000x600 넷 0 · 192 · 384 · 576 · 1000, 263x71 넷 0 · 64 · 128 · 192 · 264.
/// 동영상 프로필: 720x400 넷 0 · 128 · 320 · 512 · 720, 640x360 둘 0 · 320 · 640.
fn fixed_sequence_cases() -> Vec<SequenceCase> {
    use ScreenCodecProfile::{LargeBlock, Screen, Video};
    use SequenceStep::*;
    vec![
        // 블록 하나만 바뀌는 장이 이어진다. (64,16) · (16,64) · (64,64) 는 그대로인 64x64 묶음 바로 오른쪽 · 아래 · 대각의 MB 다
        sequence_case(
            "one_block",
            (1366, 768),
            Screen,
            4,
            &[40],
            &[Block(800, 600), Block(800, 600), Block(800, 600), Still, Block(64, 16), Block(16, 64), Block(64, 64), Block(1360, 760), Paste(100, 100, 700, 500, 16)],
        ),
        // 기둥 넷 가운데 기둥 2(640 ~ 960)만 바뀐다 — 나머지 기둥은 통째로 그대로
        sequence_case(
            "one_column_of_four",
            (1366, 768),
            Screen,
            4,
            &[40, 40, 24],
            &[Typing(660, 40, 280, 64), Flow(680, 200, 240, 160), Paste(650, 400, 900, 600, 24), Still, Fill(700, 500, 64, 64), Block(648, 8)],
        ),
        sequence_case(
            "screen_mixed_four_columns",
            (1000, 600),
            Screen,
            4,
            &[40, 0, 63, 40, 24],
            &[
                Rows(150),
                Rows(300),
                Rows(600),
                Typing(20, 20, 900, 100),
                Scroll(3),
                Scroll(16),
                Flow(500, 300, 400, 250),
                Still,
                Reset,
                Block(600, 400),
                LastAsReset,
                Fill(100, 100, 300, 200),
                Paste(10, 10, 420, 300, 32),
            ],
        ),
        sequence_case(
            "screen_small_four_columns",
            (263, 71),
            Screen,
            4,
            &[40, 8, 40, 63],
            &[Rows(24), Rows(71), Typing(0, 0, 263, 71), Block(64, 16), Scroll(5), Still, LastAsReset, Flow(100, 10, 120, 50), Reset, Paste(10, 10, 200, 40, 16)],
        ),
        sequence_case(
            "screen_one_column",
            (1000, 600),
            Screen,
            1,
            &[40, 44, 36],
            &[Typing(40, 300, 600, 48), Flow(0, 0, 400, 240), Scroll(1), Block(512, 64), Still, Paste(300, 300, 64, 64, 8), Block(520, 64)],
        ),
        sequence_case(
            "video_two_columns",
            (640, 360),
            Video,
            2,
            &[40, 44, 36],
            &[Flow(0, 0, 640, 360), Typing(20, 300, 600, 48), Still, Flow(100, 50, 300, 200), Scroll(8), Reset, Block(400, 200)],
        ),
        sequence_case(
            "video_four_columns",
            (720, 400),
            Video,
            4,
            &[40, 28, 44],
            &[Flow(0, 0, 720, 400), Flow(200, 100, 300, 200), Block(600, 300), Typing(0, 0, 720, 64), LastAsReset, Still, Scroll(3), Rows(200)],
        ),
        sequence_case("video_small_four_columns", (263, 71), Video, 4, &[40, 63, 0], &[Rows(40), Flow(0, 0, 263, 71), Typing(0, 0, 263, 71), Block(192, 0), Still, Reset, Scroll(2)]),
        sequence_case(
            "large_block",
            (640, 360),
            LargeBlock,
            1,
            &[40, 44, 36],
            &[Drift(0, 0, 640, 360), Drift(0, 0, 640, 360), Typing(20, 300, 600, 48), Drift(0, 0, 640, 360), Still, Drift(100, 50, 300, 200), Flow(300, 90, 200, 100), Scroll(8), Drift(40, 0, 500, 330), Reset, Block(400, 200)],
        ),
        sequence_case("large_block_small", (263, 71), LargeBlock, 1, &[40, 63, 30, 0], &[Rows(40), Drift(0, 0, 263, 71), Drift(0, 0, 263, 71), Typing(0, 0, 263, 71), Block(192, 0), Still, LastAsReset, Drift(16, 0, 200, 71), Scroll(2)]),
    ]
}

/// 아래 표는 `cargo test fixed_sequences -- --nocapture` 가 찍는 값을 옮긴 것이다(머리 주석의 규칙을 먼저 읽을 것). (바이트 합, 비트열 해시, 화면 해시)
const SEQUENCE_EXPECTED: [(usize, u64, u64); 10] = [
    (30817, 0xca10d6a8e55fdf3b, 0x081ec901b3c84ff4),
    (108994, 0xdb067772871c0f31, 0xff19b6a6236d7547),
    (966115, 0xb35e8647de6a143a, 0x22af46a1f659eb90),
    (37235, 0xef108a0d26716ba1, 0x850a5335660b5dd2),
    (183109, 0x61d717d275dd8b0b, 0x080cfab861e5af65),
    (1366263, 0x5deadba9c6ab3ddd, 0x03aac9b27ce6e114),
    (1793269, 0xb231882964d88291, 0xd6a21a1616cc2b65),
    (80345, 0xef11431132dca989, 0x6c1b72307973401d),
    (184344, 0xb8e54ac36b082bda, 0xa404f6f0f8ecfc64),
    (62254, 0x0fa79f98189f1af3, 0x742212c35f10ea4f),
];

#[test]
fn fixed_sequences_keep_their_bitstream_and_pixels_at_any_thread_count() {
    let cases = fixed_sequence_cases();
    let actual: Vec<(usize, u64, u64)> = cases
        .iter()
        .enumerate()
        .map(|(index, case)| {
            let one = sequence_run(case, 1);
            // 셋 · 여덟을 열마다 번갈아 — 둘 다 돌리면 시험이 배로 길다
            let threads = [3, 8][index % 2];
            assert_eq!(sequence_run(case, threads), one, "{}: {threads} threads changed the bitstream", case.name);
            println!("{}: ({}, {:#018x}, {:#018x}),", case.name, one.0, one.1, one.2);
            one
        })
        .collect();
    for ((case, actual), expected) in cases.iter().zip(&actual).zip(&SEQUENCE_EXPECTED) {
        assert_eq!(actual, expected, "{}: bitstream or pixels changed — see the module comment before updating", case.name);
    }
}

/// 위의 stc3 열들이 큰 블록 문법의 표를 모두 지나는가 — 지나지 않는 표는 어느 아키텍처에서 어긋나도 위 시험이 모른다.
#[test]
fn large_block_sequences_reach_every_table_of_the_grammar() {
    use crate::large_block_syntax::LargeBlockModel;
    let mut start = LargeBlockModel::initial();
    let mut learned: Vec<Vec<bool>> = start.tables_mut().iter().map(|table| vec![false; table.len()]).collect();
    for case in fixed_sequence_cases().iter().filter(|case| case.profile == ScreenCodecProfile::LargeBlock) {
        sequence_run_watched(case, 3, &mut |decoder| {
            let model = decoder.columns[0].codec.large_block_model();
            for ((learned, now), start) in learned.iter_mut().zip(model.tables_mut()).zip(start.tables_mut()) {
                learned.iter_mut().zip(now.iter().zip(start.iter())).for_each(|(learned, (now, start))| *learned |= now.probability_of_one() != start.probability_of_one());
            }
        });
    }
    let counts: Vec<String> = learned.iter().map(|table| format!("{}/{}", table.iter().filter(|&&learned| learned).count(), table.len())).collect();
    println!("learned bits of each table: {}", counts.join(" "));
    assert!(learned.iter().all(|table| table.contains(&true)), "a table of the grammar is never used: {}", counts.join(" "));
}

// ---- 무작위 열 요약값 — 크기 · 기둥 수 · 프로필 · 스레드 수 · 장면 꼴 · 초기화 · 눈금 · 띠를 씨앗 하나로 섞는다 ----

fn random_sequence_case(noise: &mut crate::tests::Noise, max_width: u32, max_height: u32, frames: usize) -> (SequenceCase, usize) {
    let mut below = |limit: u32| (noise.next() % u64::from(limit.max(1))) as u32;
    let (width, height) = (1 + below(max_width), 1 + below(max_height));
    let profile = if below(2) == 0 { ScreenCodecProfile::Screen } else { ScreenCodecProfile::Video };
    let wanted = 1 + below(4) as usize;
    let columns = (1..=wanted).rev().find(|&columns| crate::screen_columns::screen_column_edges(crate::padded(width), columns, profile).is_some()).unwrap_or(1);
    let threads = [1, 2, 3, 8][below(4) as usize];
    let qualities: Vec<u8> = (0..1 + below(4)).map(|_| [0, 8, 24, 28, 36, 40, 44, 63][below(8) as usize]).collect();
    let steps = (0..frames)
        .map(|_| {
            let (x, y) = (below(width), below(height));
            let (w, h) = (1 + below(128), 1 + below(96));
            match below(13) {
                0 | 1 => SequenceStep::Block(x, y),
                2 => SequenceStep::Fill(x, y, w, h),
                3 | 4 => SequenceStep::Typing(x, y, w.max(8), h.max(16)),
                5 => SequenceStep::Paste(x, y, below(width), below(height), 4 + below(29)),
                6 => SequenceStep::Flow(x, y, w, h),
                7 => SequenceStep::Flow(0, 0, width, height),
                8 => SequenceStep::Scroll(1 + below(20)),
                9 => SequenceStep::Still,
                10 => SequenceStep::Reset,
                11 => SequenceStep::LastAsReset,
                _ => SequenceStep::Rows(1 + below(height)),
            }
        })
        .collect();
    (SequenceCase { name: "random", width, height, profile, columns, qualities, steps }, threads)
}

/// (바이트 합, 열마다의 (비트열 해시, 화면 해시) 를 이은 것의 해시)
fn random_sequences_summary(seed: u64, streams: usize, max_width: u32, max_height: u32, frames: usize) -> (usize, u64) {
    let mut noise = crate::tests::Noise(seed);
    let (mut total, mut hashes) = (0, Vec::new());
    for stream in 0..streams {
        let (case, threads) = random_sequence_case(&mut noise, max_width, max_height, frames);
        let (bytes, bits, pixels) = sequence_run(&case, threads);
        println!("random stream {stream}: {}x{} {:?} {} columns {threads} threads -> {bytes} bytes {bits:#018x} {pixels:#018x}", case.width, case.height, case.profile, case.columns);
        total += bytes;
        hashes.extend(bits.to_le_bytes());
        hashes.extend(pixels.to_le_bytes());
    }
    (total, fnv1a64(hashes))
}

const RANDOM_SEQUENCES_SHORT_EXPECTED: (usize, u64) = (750232, 0xf5610668fc3d47ad);
const RANDOM_SEQUENCES_LONG_EXPECTED: (usize, u64) = (266868447, 0x74fae8afb3be3eff);

#[test]
fn random_sequences_keep_their_summary() {
    let summary = random_sequences_summary(0x6566_6331, 14, 480, 270, 30);
    println!("random short: ({}, {:#018x})", summary.0, summary.1);
    assert_eq!(summary, RANDOM_SEQUENCES_SHORT_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}

#[test]
#[ignore = "minutes — run with --release --ignored before and after reworking encoder internals"]
fn random_sequences_keep_their_long_summary() {
    let summary = random_sequences_summary(0x6566_6332, 160, 1400, 800, 60);
    println!("random long: ({}, {:#018x})", summary.0, summary.1);
    assert_eq!(summary, RANDOM_SEQUENCES_LONG_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}

// ---- 인코더가 바뀐 블록 · 줄만 보고 건너뛰는 일이 닿는 갈래(띠 건너 벡터, 8 의 배수 아닌 가장자리, 초기화 직후, 한 변이 8 이하인 화면)를 겨눈 열 ----
//
// 위의 고정 벡터 · 요약값이 못 잡은 변이(작은 화면에서 그림 견주기)가 있어서 따로 둔다. 실행마다 해시를 찍으니(`--nocapture`) 달라지면 어느 열인지 줄 diff 로 찾는다.
// 장마다 디코더 화면이 인코더 복원과 같은지도 단언한다 — 다만 그 대조는 같은 빌드 안이라 바이트가 바뀐 것은 못 본다. 그것은 기대값이 본다.

#[derive(Clone, Copy, Debug)]
enum ReviewOp {
    Step(SequenceStep),
    /// 사각형을 검정(0)으로 — 초기화 장의 "직전 원본 0" 과 같은 블록
    Black(u32, u32, u32, u32),
    /// 사각형의 알파만 바꾼다(그림은 그대로여야 한다)
    Alpha(u32, u32, u32, u32),
}

fn review_apply(op: ReviewOp, picture: &mut Vec<u8>, width: u32, height: u32, frame: u32, shift: &mut u32) {
    match op {
        ReviewOp::Step(step) => sequence_apply(step, picture, width, height, frame, shift),
        ReviewOp::Black(x, y, w, h) => sequence_paint(picture, width, height, (x, y, w, h), |_, _| [0, 0, 0, 0xff]),
        ReviewOp::Alpha(x, y, w, h) => {
            for py in y.min(height)..(y + h).min(height) {
                for px in x.min(width)..(x + w).min(width) {
                    picture[((py * width + px) * 4 + 3) as usize] = (frame * 53 % 256) as u8;
                }
            }
        }
    }
}

/// 장마다 여러 일을 한 뒤 넘긴다. (바이트 합, 비트열 해시, 화면 해시)
fn review_run(width: u32, height: u32, profile: ScreenCodecProfile, columns: usize, threads: usize, qualities: &[u8], frames: &[Vec<ReviewOp>], label: &str) -> (usize, u64, u64) {
    let mut encoder = ScreenEncoder::new_with_profile(width, height, threads, columns, profile).unwrap();
    let mut stream = encoder.stream_header();
    let mut decoder = ScreenDecoder::new(&stream).unwrap();
    let mut picture = sequence_text_picture(width, height, 0);
    let (mut shift, mut total, mut frame, mut shown) = (0, 0, Vec::new(), Vec::new());
    for (index, ops) in frames.iter().enumerate() {
        encoder.set_quality(qualities[index % qualities.len()]);
        for &op in ops {
            review_apply(op, &mut picture, width, height, index as u32, &mut shift);
        }
        let has = |want: fn(&SequenceStep) -> bool| ops.iter().any(|op| matches!(op, ReviewOp::Step(step) if want(step)));
        let rows = ops.iter().find_map(|op| if let ReviewOp::Step(SequenceStep::Rows(rows)) = op { Some(*rows) } else { None });
        if has(|s| matches!(s, SequenceStep::Reset)) {
            encoder.request_reset();
        }
        let kind = if has(|s| matches!(s, SequenceStep::LastAsReset)) {
            encoder.encode_last_picture_as_reset(&mut frame)
        } else if let Some(rows) = rows {
            let rows = rows.clamp(1, height);
            encoder.encode_bgra_rows(&picture[..(width * rows * 4) as usize], rows, &mut frame).unwrap()
        } else {
            encoder.encode_bgra(&picture, &mut frame).unwrap()
        };
        if kind != EncodedScreenFrame::Unchanged {
            decoder.decode(&frame).unwrap_or_else(|why| panic!("{label} frame {index}: {why}"));
        }
        assert!(decoder.picture() == encoder.reconstructed_picture(), "{label} frame {index}: decoder differs from the encoder");
        total += frame.len();
        stream.extend((frame.len() as u32).to_le_bytes());
        stream.extend_from_slice(&frame);
        shown.extend(fnv1a64(decoder.picture().into_iter().flat_map(|p| p.to_le_bytes())).to_le_bytes());
    }
    (total, fnv1a64(stream), fnv1a64(shown))
}

fn review_columns(width: u32, profile: ScreenCodecProfile, wanted: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = wanted.iter().copied().filter(|&c| crate::screen_columns::screen_column_edges(crate::padded(width), c, profile).is_some()).collect();
    out.dedup();
    out
}

struct ReviewCase {
    name: &'static str,
    width: u32,
    height: u32,
    qualities: Vec<u8>,
    frames: Vec<Vec<ReviewOp>>,
}

fn review_targeted_cases() -> Vec<ReviewCase> {
    use ReviewOp::*;
    use SequenceStep::*;
    let s = Step;
    let cycle = |pattern: Vec<Vec<ReviewOp>>, frames: usize| -> Vec<Vec<ReviewOp>> { pattern.iter().cycle().take(frames).cloned().collect() };
    vec![
        // 띠를 건너 같은 벡터로 베낀다 — 띠 사이 직전 벡터 상태가 짐작과 어긋나 뒤 띠를 다시 정하는 갈래(바뀐 블록 없는 띠는 건너뛴다)
        ReviewCase {
            name: "bands_vectors",
            width: 1920,
            height: 1080,
            qualities: vec![40, 40, 0, 44],
            frames: cycle(
                vec![
                    vec![s(Paste(100, 100, 300, 108, 32)), s(Paste(500, 400, 700, 408, 32)), s(Paste(900, 800, 1100, 808, 24)), s(Block(40, 600)), s(Block(1800, 1000))],
                    vec![s(Paste(50, 200, 60, 180, 40)), s(Paste(1000, 500, 1010, 480, 40)), s(Block(8, 8))],
                    vec![s(Typing(100, 1000, 400, 32)), s(Block(0, 0))],
                    vec![s(Still)],
                    vec![s(Paste(300, 108, 100, 100, 32)), s(Paste(700, 408, 500, 400, 32)), s(Fill(1600, 40, 64, 64)), s(Fill(1600, 900, 16, 8))],
                    vec![s(Block(1912, 1072)), s(Block(1912, 0)), s(Block(0, 1072))],
                    vec![s(Scroll(1))],
                    vec![s(Block(960, 540)), s(Paste(960, 540, 968, 540, 8)), s(Paste(960, 540, 976, 548, 8))],
                    vec![s(Fill(0, 520, 1920, 16))],
                    vec![s(Typing(1700, 100, 200, 32)), s(Typing(20, 700, 200, 32))],
                ],
                40,
            ),
        },
        // 높이 · 폭이 8 의 배수가 아니다 — 마지막 줄 · 마지막 열만, 알파만, 검정, 초기화 · 첫 화면 띠
        ReviewCase {
            name: "edges",
            width: 1366,
            height: 1083,
            qualities: vec![40, 24, 0],
            frames: cycle(
                vec![
                    vec![s(Fill(0, 1082, 1366, 1))],
                    vec![s(Fill(1365, 0, 1, 1083))],
                    vec![s(Fill(1365, 1082, 1, 1))],
                    vec![Alpha(0, 0, 1366, 1083)],
                    vec![s(Still)],
                    vec![Black(0, 0, 400, 300), Black(1000, 1000, 366, 83)],
                    vec![s(Reset)],
                    vec![s(Block(200, 200))],
                    vec![s(Block(1360, 1080)), s(Fill(1364, 1076, 2, 7))],
                    vec![s(LastAsReset)],
                    vec![s(Fill(0, 1079, 1366, 1))],
                    vec![s(Rows(500))],
                    vec![s(Block(600, 1078)), s(Rows(1083))],
                    vec![s(Fill(0, 1080, 1366, 3))],
                    vec![s(Fill(0, 1075, 8, 1))],
                    vec![Black(0, 1076, 1366, 7)],
                    vec![s(Reset), Black(800, 0, 566, 1083)],
                    vec![s(Fill(900, 1082, 20, 1)), s(Fill(1365, 500, 1, 1))],
                ],
                45,
            ),
        },
        // 변환 후보가 붙은 MB 줄 · 떨어진 MB 줄 · 맨 아래 줄
        ReviewCase {
            name: "transform_rows",
            width: 1280,
            height: 720,
            qualities: vec![40, 44, 36],
            frames: cycle(
                vec![
                    vec![s(Flow(64, 0, 48, 16)), s(Flow(64, 16, 48, 16)), s(Flow(500, 64, 32, 16)), s(Flow(900, 700, 64, 20))],
                    vec![s(Flow(64, 0, 48, 32)), s(Block(500, 64))],
                    vec![s(Flow(0, 100, 1280, 16)), s(Flow(600, 132, 48, 16))],
                    vec![s(Still)],
                    vec![s(Flow(1232, 0, 48, 720))],
                    vec![s(Flow(300, 300, 200, 100)), s(Typing(10, 10, 100, 16))],
                    vec![s(Block(640, 352))],
                ],
                35,
            ),
        },
        ReviewCase {
            name: "after_reset_small",
            width: 1920,
            height: 1088,
            qualities: vec![40],
            frames: cycle(
                vec![
                    vec![s(Reset), s(Block(100, 100))],
                    vec![s(Block(100, 100))],
                    vec![s(Block(1000, 900))],
                    vec![s(LastAsReset)],
                    vec![s(Block(1000, 900))],
                    vec![s(Rows(300))],
                    vec![s(Rows(1088))],
                    vec![s(Block(1500, 1080))],
                    vec![s(Still)],
                    vec![Black(0, 0, 1920, 1088)],
                    vec![s(Reset)],
                    vec![s(Block(64, 64))],
                ],
                36,
            ),
        },
    ]
}

/// 한 변이 8 이하이거나 조금 넘는 작은 화면
fn review_tiny_cases() -> Vec<ReviewCase> {
    use ReviewOp::*;
    use SequenceStep::*;
    let s = Step;
    let pattern = vec![
        vec![s(Fill(0, 0, 3, 2))],
        vec![s(Fill(1, 4, 2, 4))],
        vec![s(Still)],
        vec![s(Fill(0, 15, 20, 1))],
        vec![s(Rows(3))],
        vec![s(Fill(0, 0, 1, 1)), s(Rows(400))],
        vec![Alpha(0, 0, 400, 400)],
        vec![s(Reset)],
        vec![s(Fill(4, 4, 1, 1))],
        vec![s(LastAsReset)],
        vec![Black(0, 0, 4, 400)],
        vec![s(Fill(0, 8, 400, 1))],
        vec![s(Fill(8, 0, 1, 400))],
        vec![s(Scroll(1))],
    ];
    [(5, 5), (300, 5), (7, 200), (9, 9), (16, 16), (17, 9), (8, 300), (9, 300), (300, 8), (300, 15)]
        .into_iter()
        .map(|(width, height)| ReviewCase { name: "tiny", width, height, qualities: vec![40, 0, 24], frames: pattern.iter().cycle().take(28).cloned().collect() })
        .collect()
}

fn review_random_case(noise: &mut crate::tests::Noise, max_width: u32, max_height: u32, frames: usize) -> (ReviewCase, ScreenCodecProfile, usize, usize) {
    use ReviewOp::*;
    use SequenceStep::*;
    let mut below = |limit: u32| (noise.next() % u64::from(limit.max(1))) as u32;
    let (width, height) = (1 + below(max_width), 1 + below(max_height));
    let profile = if below(2) == 0 { ScreenCodecProfile::Screen } else { ScreenCodecProfile::Video };
    let wanted = 1 + below(4) as usize;
    let columns = (1..=wanted).rev().find(|&columns| crate::screen_columns::screen_column_edges(crate::padded(width), columns, profile).is_some()).unwrap_or(1);
    let threads = [1, 3, 8, 16][below(4) as usize];
    let qualities: Vec<u8> = (0..1 + below(4)).map(|_| [0, 8, 24, 28, 36, 40, 44, 63][below(8) as usize]).collect();
    let frames = (0..frames)
        .map(|_| {
            let mut ops = Vec::new();
            for _ in 0..1 + below(4) {
                let (x, y) = (below(width), below(height));
                let (w, h) = (1 + below(64), 1 + below(48));
                ops.push(match below(40) {
                    0..=9 => Step(Block(x / 8 * 8, y / 8 * 8)),
                    10..=13 => Step(Block(x, y)),
                    14..=18 => Step(Typing(x, y, w.max(8), h.max(16))),
                    19..=22 => Step(Paste(x, y, below(width), below(height), 4 + below(29))),
                    23..=24 => Step(Fill(x, y, w, h)),
                    25 => Step(Fill(0, height - 1, width, 1)),
                    26 => Step(Fill(width - 1, y, 1, h)),
                    27..=29 => Step(Still),
                    30..=31 => Step(Flow(x, y, w, h)),
                    32 => Step(Flow(0, 0, width, height)),
                    33 => Step(Scroll(1 + below(9))),
                    34 => Step(Reset),
                    35 => Step(LastAsReset),
                    36 => Step(Rows(1 + below(height))),
                    37 => Black(x, y, w * 2, h * 2),
                    38 => Alpha(0, 0, width, height),
                    _ => Step(Fill(x, y, 1, 1)),
                });
            }
            ops
        })
        .collect();
    (ReviewCase { name: "random", width, height, qualities, frames }, profile, columns, threads)
}

/// 열마다 프로필 둘 × 기둥 1 · 2 · 4(되는 것만) × 스레드 1 · 3 · 8 · 16 을 돌려 (비트열 해시, 화면 해시) 를 이은 것의 해시
fn review_cases_summary(cases: Vec<ReviewCase>) -> u64 {
    use ScreenCodecProfile::{Screen, Video};
    let mut all = Vec::new();
    for case in cases {
        for profile in [Screen, Video] {
            for columns in review_columns(case.width, profile, &[1, 2, 4]) {
                for threads in [1, 3, 8, 16] {
                    let label = format!("{} {}x{} {profile:?} c{columns} t{threads}", case.name, case.width, case.height);
                    let result = review_run(case.width, case.height, profile, columns, threads, &case.qualities, &case.frames, &label);
                    println!("RV {label} -> ({}, {:#018x}, {:#018x})", result.0, result.1, result.2);
                    all.extend(result.1.to_le_bytes());
                    all.extend(result.2.to_le_bytes());
                }
            }
        }
    }
    fnv1a64(all)
}

// 겨눈 열 · 무작위 열의 값은 61ab1ba(화소 아래 다듬기)에서 이미 달라졌는데 `#[ignore]` 라 그때 지나쳤다(2026-12-28 에 찾아 고쳤다) —
// 부호기의 판단을 바꾸면 `--ignored` 까지 돌리고 여기도 옮겨 적는다.
// 한 변이 8 이하인 화면에서 그림 견주기를 켜면(아래 채움 줄이 다음 블록 줄에 있다) 이 짧은 시험만 빨개진다 — 위의 고정 벡터 · 요약값은 못 잡았다.
const REVIEW_TINY_EXPECTED: u64 = 0xcecf_40d1_43e1_1555;
const REVIEW_TARGETED_EXPECTED: u64 = 0xa762_2465_1a03_40a5;
const REVIEW_RANDOM_EXPECTED: u64 = 0xe1fc_9732_1587_2605;

#[test]
fn small_screens_keep_their_review_summary() {
    let summary = review_cases_summary(review_tiny_cases());
    println!("RV tiny summary {summary:#018x}");
    assert_eq!(summary, REVIEW_TINY_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}

#[test]
#[ignore = "minutes — run with --release --ignored before and after reworking encoder internals"]
fn targeted_sequences_keep_their_review_summary() {
    let summary = review_cases_summary(review_targeted_cases().into_iter().chain(review_tiny_cases()).collect());
    println!("RV targeted summary {summary:#018x}");
    assert_eq!(summary, REVIEW_TARGETED_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}

#[test]
#[ignore = "minutes — run with --release --ignored before and after reworking encoder internals"]
fn random_small_change_sequences_keep_their_review_summary() {
    let mut all = Vec::new();
    for seed in [0x5256_0001u64, 0x5256_0002, 0x5256_0003] {
        let mut noise = crate::tests::Noise(seed);
        for stream in 0..12 {
            let (case, profile, columns, threads) = review_random_case(&mut noise, 1920, 1200, 40);
            let label = format!("random {seed:#x}/{stream} {}x{} {profile:?} c{columns} t{threads}", case.width, case.height);
            let result = review_run(case.width, case.height, profile, columns, threads, &case.qualities, &case.frames, &label);
            println!("RV {label} -> ({}, {:#018x}, {:#018x})", result.0, result.1, result.2);
            all.extend(result.1.to_le_bytes());
            all.extend(result.2.to_le_bytes());
        }
    }
    let summary = fnv1a64(all);
    println!("RV random summary {summary:#018x}");
    assert_eq!(summary, REVIEW_RANDOM_EXPECTED, "bitstream or pixels changed — see the module comment before updating");
}
