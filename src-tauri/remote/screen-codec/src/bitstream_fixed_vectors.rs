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
        SequenceStep::Scroll(rows) => {
            *shift += rows;
            *picture = sequence_text_picture(width, height, *shift);
        }
    }
}

/// 열 하나를 끝까지 부호화하고 풀어 (바이트 합, 장마다 [길이 u32 LE][바이트] 를 이은 것의 해시, 장마다 디코더 화면 해시를 이은 것의 해시).
fn sequence_run(case: &SequenceCase, threads: usize) -> (usize, u64, u64) {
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
    use ScreenCodecProfile::{Screen, Video};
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
    ]
}

/// 아래 표는 `cargo test fixed_sequences -- --nocapture` 가 찍는 값을 옮긴 것이다(머리 주석의 규칙을 먼저 읽을 것). (바이트 합, 비트열 해시, 화면 해시)
const SEQUENCE_EXPECTED: [(usize, u64, u64); 8] = [
    (30817, 0x3210559924f28052, 0x081ec901b3c84ff4),
    (109010, 0xc8c0ee904faa7d5e, 0x75fd702e013f6c23),
    (965546, 0xb5f754504524b2f9, 0xb0317eaec4d8ea6c),
    (37235, 0xca983e690441e2f8, 0x850a5335660b5dd2),
    (183467, 0xd940590f4380555b, 0xbc182499a767d928),
    (1365997, 0xc02673ed7669376e, 0x03aac9b27ce6e114),
    (1793269, 0xd34bc02356d31d52, 0xd6a21a1616cc2b65),
    (80350, 0x6eba9489998dcb82, 0xccd9d240458dc7e8),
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

const RANDOM_SEQUENCES_SHORT_EXPECTED: (usize, u64) = (750575, 0x4fac4b22a4a71b7c);
const RANDOM_SEQUENCES_LONG_EXPECTED: (usize, u64) = (266887447, 0xd0065fc2ecb939dd);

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
