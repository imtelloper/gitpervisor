//! 화면 코덱 고정 벡터의 비트열을 파일로 내보낸다 — tests/remote/check-screen-codec-native-wasm.mjs 가 그 장들을 뷰어의 WASM(SIMD ·
//! 스칼라)으로 풀어 복원 해시가 네이티브와 같은지 본다. 네이티브 쪽 값은 코덱 크레이트의 `bitstream_fixed_vectors.rs` 표 그대로다.
//!
//! 그 크레이트의 그림 · 돌리기 함수는 시험 모듈 안이라 밖에서 부를 수 없어 여기 옮겨 두었다. 옮긴 것이 어긋나면 검사 스크립트가 비트열
//! 해시로 잡는다(표의 비트열 해시와 다르다) — 그러면 크레이트 쪽을 보고 이 파일을 맞춘다.
//!
//! `STC_VECTOR_EXPORT_FILE=<경로> cargo test -p gpv-remote-agent --lib export_screen_codec_fixed_vectors -- --ignored`

use gpv_screen_codec::{EncodedScreenFrame, ScreenCodecProfile, ScreenDecoder, ScreenEncoder};

/// `bitstream_fixed_vectors.rs` 의 `drifting_pixel` 과 같아야 한다.
fn drifting_pixel(x: u32, y: u32, frame: u32) -> [u8; 3] {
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

/// `bitstream_fixed_vectors.rs` 의 `fixed_vector_picture` 와 같아야 한다.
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
                if ink {
                    [0x20, 0x30, 0x40]
                } else {
                    [0xfa, 0xf8, 0xf6]
                }
            };
            out.extend([pixel[0], pixel[1], pixel[2], 0xff]);
        }
    }
    out
}

/// `FIXED_VECTOR_CASES` 와 같아야 한다 — 검사 스크립트는 크레이트 소스의 표를 읽어 이 목록과 견준다.
const FIXED_VECTOR_CASES: [(u32, u32, &[u8]); 3] = [(64, 48, &[0, 0, 0]), (200, 120, &[24, 24, 40, 8]), (333, 190, &[0, 20, 8, 63, 16])];

/// 기둥이 여럿인 경우(폭, 높이, 기둥 수, 장마다 눈금) — 크레이트 표에 없어 복원 화소 해시를 여기서 네이티브 디코더로 낸다. 검사 스크립트가
/// 뷰어 Worker 의 두 바이트 순서("rgba" · "bgrx")로 풀어 이 해시와 맞춘다 — 기둥 왼쪽이 0 이 아닌 캔버스에서 옮기는 길을 본다.
/// 기둥 넷이면 가운데 두 기둥(왼쪽 64 · 128)이 화면 오른쪽 끝에 닿지 않아 기둥 폭 전체 사각형이 나온다.
const COLUMN_VECTOR_CASES: [(u32, u32, usize, &[u8]); 1] = [(333, 190, 4, &[0, 20, 8, 63, 16])];

/// 동영상 프로필(stc2 — 머리 `STC2`, 변환층 색 잔차 반 해상도)의 경우 — 뷰어의 WASM · Worker 가 그 머리를 열고 반 해상도 색 잔차를 네이티브와
/// 같은 화소로 푸는지 본다. 첫 경우는 위의 기둥 경우와 같은 그림 · 기둥 · 눈금이라 검사 스크립트가 두 경우의 화소가 다른지(반 해상도 길을 지났는지)도 본다.
/// 둘째는 동영상 프로필의 기둥 경계가 화면 프로필과 다른 폭이다(720 → 128 · 192 · 192 · 208 — 크레이트 `VIDEO_COLUMNS_FIXED_VECTOR_CASE` 와 같아야 한다 — 검사 스크립트가 크레이트 표와 견준다).
const VIDEO_PROFILE_VECTOR_CASES: [(u32, u32, usize, &[u8]); 2] = [(333, 190, 4, &[0, 20, 8, 63, 16]), (720, 64, 4, &[0, 20, 40, 8])];

/// 크레이트 시험의 `fnv1a64` 와 같다.
fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> u64 {
    bytes.into_iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
#[ignore = "writes a file for tests/remote/check-screen-codec-native-wasm.mjs"]
fn export_screen_codec_fixed_vectors() {
    let path = std::env::var_os("STC_VECTOR_EXPORT_FILE").expect("set STC_VECTOR_EXPORT_FILE to the JSON file to write");
    // `fixed_vector_run` 과 같은 순서 · 같은 스레드 수(1) · 크기로 고른 기둥 수
    let fixed_cases = |profile: ScreenCodecProfile| -> Vec<serde_json::Value> {
        FIXED_VECTOR_CASES
            .iter()
            .map(|&(width, height, qualities)| {
                let mut encoder = ScreenEncoder::new_with_profile(width, height, 1, gpv_screen_codec::screen_codec_columns(width, height), profile).unwrap();
                let stream_header = hex(&encoder.stream_header());
                let mut frame = Vec::new();
                let frames: Vec<serde_json::Value> = qualities
                    .iter()
                    .enumerate()
                    .map(|(index, &quality)| {
                        encoder.set_quality(quality);
                        let kind = encoder.encode_bgra(&fixed_vector_picture(width, height, index as u32, profile), &mut frame).unwrap();
                        serde_json::json!({ "unchanged": kind == EncodedScreenFrame::Unchanged, "hex": hex(&frame) })
                    })
                    .collect();
                serde_json::json!({ "width": width, "height": height, "qualities": qualities, "streamHeader": stream_header, "frames": frames })
            })
            .collect()
    };
    let decoded_cases = |table: &[(u32, u32, usize, &[u8])], profile: ScreenCodecProfile| -> Vec<serde_json::Value> {
        table
            .iter()
            .map(|&(width, height, columns, qualities)| {
                let mut encoder = ScreenEncoder::new_with_profile(width, height, 1, columns, profile).unwrap();
                let stream_header = encoder.stream_header();
                let mut decoder = ScreenDecoder::new(&stream_header).unwrap();
                let mut frame = Vec::new();
                let frames: Vec<serde_json::Value> = qualities
                    .iter()
                    .enumerate()
                    .map(|(index, &quality)| {
                        encoder.set_quality(quality);
                        let kind = encoder.encode_bgra(&fixed_vector_picture(width, height, index as u32, profile), &mut frame).unwrap();
                        if kind != EncodedScreenFrame::Unchanged {
                            decoder.decode(&frame).unwrap();
                        }
                        let pixels = fnv1a64(decoder.picture().into_iter().flat_map(|pixel| pixel.to_le_bytes()));
                        serde_json::json!({ "unchanged": kind == EncodedScreenFrame::Unchanged, "hex": hex(&frame), "pixels": format!("{pixels:#018x}") })
                    })
                    .collect();
                serde_json::json!({ "width": width, "height": height, "columns": columns, "streamHeader": hex(&stream_header), "frames": frames })
            })
            .collect()
    };
    let column_cases = decoded_cases(&COLUMN_VECTOR_CASES, ScreenCodecProfile::Screen);
    let video_profile_cases = decoded_cases(&VIDEO_PROFILE_VECTOR_CASES, ScreenCodecProfile::Video);
    let exported = serde_json::json!({
        "cases": fixed_cases(ScreenCodecProfile::Screen),
        "videoCases": fixed_cases(ScreenCodecProfile::Video),
        "largeBlockCases": fixed_cases(ScreenCodecProfile::LargeBlock),
        "columnCases": column_cases,
        "videoProfileCases": video_profile_cases
    });
    std::fs::write(&path, serde_json::to_string(&exported).unwrap()).unwrap_or_else(|error| panic!("{path:?}: {error}"));
}
