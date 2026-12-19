//! 화면 코덱 고정 벡터의 비트열을 파일로 내보낸다 — tests/remote/check-screen-codec-native-wasm.mjs 가 그 장들을 뷰어의 WASM(SIMD ·
//! 스칼라)으로 풀어 복원 해시가 네이티브와 같은지 본다. 네이티브 쪽 값은 코덱 크레이트의 `bitstream_fixed_vectors.rs` 표 그대로다.
//!
//! 그 크레이트의 그림 · 돌리기 함수는 시험 모듈 안이라 밖에서 부를 수 없어 여기 옮겨 두었다. 옮긴 것이 어긋나면 검사 스크립트가 비트열
//! 해시로 잡는다(표의 비트열 해시와 다르다) — 그러면 크레이트 쪽을 보고 이 파일을 맞춘다.
//!
//! `GSC_VECTOR_EXPORT_FILE=<경로> cargo test -p gpv-remote-agent --lib export_screen_codec_fixed_vectors -- --ignored`

use gpv_screen_codec::{EncodedScreenFrame, ScreenEncoder};

/// `bitstream_fixed_vectors.rs` 의 `fixed_vector_picture` 와 같아야 한다.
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
#[ignore = "writes a file for tests/remote/check-screen-codec-native-wasm.mjs"]
fn export_screen_codec_fixed_vectors() {
    let path = std::env::var_os("GSC_VECTOR_EXPORT_FILE").expect("set GSC_VECTOR_EXPORT_FILE to the JSON file to write");
    let cases: Vec<serde_json::Value> = FIXED_VECTOR_CASES
        .iter()
        .map(|&(width, height, qualities)| {
            // `fixed_vector_run` 과 같은 순서 · 같은 스레드 수(1)
            let mut encoder = ScreenEncoder::new(width, height, 1).unwrap();
            let stream_header = hex(&encoder.stream_header());
            let mut frame = Vec::new();
            let frames: Vec<serde_json::Value> = qualities
                .iter()
                .enumerate()
                .map(|(index, &quality)| {
                    encoder.set_quality(quality);
                    let kind = encoder.encode_bgra(&fixed_vector_picture(width, height, index as u32), &mut frame).unwrap();
                    serde_json::json!({ "unchanged": kind == EncodedScreenFrame::Unchanged, "hex": hex(&frame) })
                })
                .collect();
            serde_json::json!({ "width": width, "height": height, "qualities": qualities, "streamHeader": stream_header, "frames": frames })
        })
        .collect();
    std::fs::write(&path, serde_json::to_string(&serde_json::json!({ "cases": cases })).unwrap()).unwrap_or_else(|error| panic!("{path:?}: {error}"));
}
