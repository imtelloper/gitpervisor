//! 큰 화면을 세로 기둥으로 나눈다 — 기둥마다 독립된 부호기 · 복호기가 돈다(H.263+ 부속 K 사각 슬라이스 · 부속 R 독립 구간 복호, 1998).
//!
//! 뷰어 WASM 은 한 스레드라 4K 한 장을 한 복호기로 풀면 30fps 가 안 된다. 기둥끼리는 아무것도 나누지 않으므로(예측 · 복사 · 확률 · 순번 · 해시)
//! 뷰어가 기둥마다 Worker 하나로 동시에 푼다. 대가는 기둥 경계를 넘는 복사 · 움직임을 못 쓰는 것이다 — 4K 네 기둥에서 크기 ±1%.
//!
//! 스트림 머리 인자 첫 바이트가 기둥 수 K(1 ~ 4). 경계는 (채운 폭, K, 프로필)만으로 정한다(`screen_column_edges`).
//! 장: K = 1 이면 기둥 장 그대로. K > 1 이면 [앞 K-1 개 기둥의 바이트 길이 u32 LE …][기둥 장들, 왼쪽부터 — 마지막 기둥은 장 끝까지].
//! 바뀌지 않은 기둥은 길이 0(그 기둥의 순번은 나가지 않는다). 초기화 장은 모든 기둥이 함께다 — 일부만 초기화면 거절한다.

use crate::ScreenCodecProfile;

pub(crate) const SCREEN_COLUMNS_MAX: usize = 4;
/// 기둥 경계의 배수 — 64x64 "통째로 그대로" · 타일 기억 격자가 기둥 안에서도 화면 격자와 맞게.
const SCREEN_COLUMN_ALIGN: usize = 64;
/// 채운 화소 수가 이 이하면 기둥 하나(1920x1200 까지), 다음 이하면 둘(2560x1600 근처까지), 그 위는 넷.
const ONE_COLUMN_PIXELS_MAX: usize = 2_400_000;
const TWO_COLUMNS_PIXELS_MAX: usize = 4_500_000;
const COLUMN_LENGTH_BYTES: usize = 4;

/// 부호기가 고르는 기둥 수 — 채운 크기에서만 나온다.
pub(crate) fn screen_column_count(padded_width: usize, padded_height: usize) -> usize {
    let pixels = padded_width * padded_height;
    let wanted = if pixels <= ONE_COLUMN_PIXELS_MAX {
        1
    } else if pixels <= TWO_COLUMNS_PIXELS_MAX {
        2
    } else {
        4
    };
    // 두 프로필은 쓸 수 있는 (폭, K)가 같다(`screen_column_edges`) — 기둥 수는 프로필과 무관하다
    (1..=wanted).rev().find(|&columns| screen_column_edges(padded_width, columns, ScreenCodecProfile::Screen).is_some()).unwrap_or(1)
}

/// 기둥 경계 x(K + 1 개, 0 과 채운 폭 포함). 큰 블록 프로필은 K = 1 뿐이다. 안쪽 경계는 64의 배수다. 채운 폭이 64·K 보다 좁으면 None — 그 위에서는 어느 기둥도 64 이상이고
/// 채운 폭이 8의 배수라 8의 배수다.
/// - 화면 프로필(gsc1): 앞 기둥들은 같은 폭 ⌊W/K/64⌋·64, 마지막이 나머지(그래서 가장 넓다 — 1080p 넷이면 448 · 448 · 448 · 576).
/// - 동영상 프로필: 경계 k = ⌊k·W/(K·64)⌋·64 — 가장 넓은 기둥과 가장 좁은 기둥의 차가 128 미만으로 고르다(448 · 512 · 448 · 512). 뷰어는 기둥마다 Worker 하나로 푸니 가장 넓은 기둥이
///   장의 디코드 시간을 정한다(1080p 넷 전체 화면 동영상 WASM −10 ~ −12%, 크기 +0.1% — 2026-12-22 실측). W ≥ 64·K 면 ⌊(k+1)x⌋ − ⌊kx⌋ ≥ ⌊x⌋ ≥ 1
///   (x = W/(64K))이고 마지막 기둥은 W/K 이상이라, 쓸 수 있는 (W, K)와 최소 폭이 화면 프로필과 같다.
pub(crate) fn screen_column_edges(padded_width: usize, columns: usize, profile: ScreenCodecProfile) -> Option<Vec<usize>> {
    let most = if profile == ScreenCodecProfile::LargeBlock { 1 } else { SCREEN_COLUMNS_MAX };
    if !(1..=most).contains(&columns) {
        return None;
    }
    let step = padded_width / columns / SCREEN_COLUMN_ALIGN * SCREEN_COLUMN_ALIGN;
    if columns > 1 && step == 0 {
        return None;
    }
    let edge = |column: usize| match profile {
        ScreenCodecProfile::Screen | ScreenCodecProfile::LargeBlock => column * step,
        ScreenCodecProfile::Video => column * padded_width / (columns * SCREEN_COLUMN_ALIGN) * SCREEN_COLUMN_ALIGN,
    };
    Some((0..columns).map(edge).chain([padded_width]).collect())
}

/// 기둥을 띄우는 차례 — 넓은 기둥부터(같으면 왼쪽). 스레드가 기둥보다 적으면 기둥들이 그 수만큼만 동시에 도는데, 번호 순이면 가장 넓은
/// 마지막 기둥(`screen_column_edges`)이 맨 나중에 혼자 돈다.
pub(crate) fn screen_column_order(widths: &[usize]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|&column| std::cmp::Reverse(widths[column]));
    order
}

/// 기둥 장들을 한 장으로 잇는다. 길이 0 = 그 기둥은 바뀌지 않았다.
pub(crate) fn join_column_frames(parts: &[&[u8]], out: &mut Vec<u8>) {
    out.clear();
    if let [only] = parts {
        out.extend_from_slice(only);
        return;
    }
    for part in &parts[..parts.len() - 1] {
        out.extend((part.len() as u32).to_le_bytes());
    }
    for part in parts {
        out.extend_from_slice(part);
    }
}

/// 장 → 기둥마다의 구간(길이 0 = 그대로)과 "초기화 장인가". 길이가 장을 넘거나, 바뀐 기둥이 없거나, 초기화가 일부 기둥에만 있으면 `Err`.
pub(crate) fn split_column_frame(frame: &[u8], columns: usize) -> Result<(Vec<&[u8]>, bool), String> {
    let parts = if columns == 1 {
        vec![frame]
    } else {
        let lengths_end = (columns - 1) * COLUMN_LENGTH_BYTES;
        let lengths = frame.get(..lengths_end).ok_or_else(|| format!("{} bytes cannot hold {columns} column lengths", frame.len()))?;
        let mut position = lengths_end;
        let mut parts = Vec::with_capacity(columns);
        for length in lengths.chunks_exact(COLUMN_LENGTH_BYTES) {
            let length = u32::from_le_bytes([length[0], length[1], length[2], length[3]]) as usize;
            let end = position.checked_add(length).filter(|&end| end <= frame.len()).ok_or_else(|| format!("column {} length {length} past the end", parts.len()))?;
            parts.push(&frame[position..end]);
            position = end;
        }
        parts.push(&frame[position..]);
        parts
    };
    if parts.iter().all(|part| part.is_empty()) {
        return Err("no column changed".into());
    }
    let resets = parts.iter().filter(|part| crate::difference::frame_is_reset(part)).count();
    if resets != 0 && resets != columns {
        return Err(format!("{resets} of {columns} columns are reset frames — a reset must reset every column"));
    }
    Ok((parts, resets != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    use ScreenCodecProfile::{Screen, Video};

    #[test]
    fn column_counts_follow_the_padded_area_and_edges_stay_aligned() {
        assert_eq!(screen_column_count(1920, 1080), 1);
        assert_eq!(screen_column_count(1920, 1200), 1);
        assert_eq!(screen_column_count(2560, 1440), 2);
        assert_eq!(screen_column_count(2560, 1600), 2);
        assert_eq!(screen_column_count(3840, 2160), 4);
        assert_eq!(screen_column_edges(3840, 4, Screen).unwrap(), [0, 960, 1920, 2880, 3840]);
        assert_eq!(screen_column_edges(3440, 4, Screen).unwrap(), [0, 832, 1664, 2496, 3440]);
        // 아주 좁고 긴 화면은 기둥을 줄인다
        assert_eq!(screen_column_count(304, 8192), 2);
        assert_eq!(screen_column_edges(304, 2, Screen).unwrap(), [0, 128, 304]);
        for profile in [Screen, Video] {
            assert_eq!(screen_column_edges(120, 2, profile), None);
            assert_eq!(screen_column_edges(16, 1, profile).unwrap(), [0, 16]);
            for columns in [0, 5] {
                assert_eq!(screen_column_edges(3840, columns, profile), None);
            }
        }
        // 동영상 단계의 채운 폭(선명 1080p · 세로 · 21:9 축소, 부드럽게 720p, 4K) — 화면 프로필은 마지막 기둥이 나머지를 다 갖는다
        for (width, screen, video) in [
            (1920, [0, 448, 896, 1344, 1920], [0, 448, 960, 1408, 1920]),
            (1080, [0, 256, 512, 768, 1080], [0, 256, 512, 768, 1080]),
            (720, [0, 128, 256, 384, 720], [0, 128, 320, 512, 720]),
            (2224, [0, 512, 1024, 1536, 2224], [0, 512, 1088, 1664, 2224]),
            (1488, [0, 320, 640, 960, 1488], [0, 320, 704, 1088, 1488]),
            (1280, [0, 320, 640, 960, 1280], [0, 320, 640, 960, 1280]),
            (3840, [0, 960, 1920, 2880, 3840], [0, 960, 1920, 2880, 3840]),
        ] {
            assert_eq!(screen_column_edges(width, 4, Screen).unwrap(), screen, "{width} screen");
            assert_eq!(screen_column_edges(width, 4, Video).unwrap(), video, "{width} video");
        }
        for width in (16..=8192).step_by(8) {
            for columns in 1..=SCREEN_COLUMNS_MAX {
                let screen = screen_column_edges(width, columns, Screen);
                let video = screen_column_edges(width, columns, Video);
                // 기둥 수는 프로필과 무관하게 고른다(`screen_column_count`) — 쓸 수 있는 (폭, K)가 같아야 한다
                assert_eq!(screen.is_some(), video.is_some(), "{width} / {columns}");
                // 화면 프로필은 gsc1 의 식 그대로다
                let step = width / columns / SCREEN_COLUMN_ALIGN * SCREEN_COLUMN_ALIGN;
                let gsc1 = (columns == 1 || step > 0).then(|| (0..columns).map(|column| column * step).chain([width]).collect::<Vec<_>>());
                assert_eq!(screen, gsc1, "{width} / {columns}");
                for edges in [screen, video].into_iter().flatten() {
                    assert_eq!((edges.len(), edges[0], edges[columns]), (columns + 1, 0, width), "{width} / {columns}: {edges:?}");
                    assert!(edges[1..columns].iter().all(|&edge| edge % SCREEN_COLUMN_ALIGN == 0), "{width} / {columns}: {edges:?}");
                    let least = if columns == 1 { 16 } else { SCREEN_COLUMN_ALIGN };
                    assert!(edges.windows(2).all(|pair| pair[1] >= pair[0] + least && (pair[1] - pair[0]) % 8 == 0), "{width} / {columns}: {edges:?}");
                }
                // 동영상 프로필의 뜻 — 가장 넓은 기둥이 가장 좁은 기둥보다 128 미만 넓다(안쪽은 ⌊x⌋·64 또는 그 + 64, 마지막은 [x·64, x·64 + 64))
                if let Some(edges) = screen_column_edges(width, columns, Video) {
                    let widths: Vec<usize> = edges.windows(2).map(|pair| pair[1] - pair[0]).collect();
                    let spread = widths.iter().max().unwrap() - widths.iter().min().unwrap();
                    assert!(spread < 2 * SCREEN_COLUMN_ALIGN, "{width} / {columns}: {widths:?}");
                }
            }
        }
    }

    #[test]
    fn the_widest_column_starts_first() {
        let widths = |padded_width: usize, columns: usize, profile: ScreenCodecProfile| -> Vec<usize> {
            screen_column_edges(padded_width, columns, profile).unwrap().windows(2).map(|pair| pair[1] - pair[0]).collect()
        };
        assert_eq!(widths(1920, 4, Screen), [448, 448, 448, 576]);
        assert_eq!(screen_column_order(&widths(1920, 4, Screen)), [3, 0, 1, 2]);
        assert_eq!(widths(1920, 4, Video), [448, 512, 448, 512]);
        assert_eq!(screen_column_order(&widths(1920, 4, Video)), [1, 3, 0, 2]);
        assert_eq!(widths(720, 4, Video), [128, 192, 192, 208]);
        assert_eq!(screen_column_order(&widths(720, 4, Video)), [3, 1, 2, 0]);
        assert_eq!(screen_column_order(&widths(3840, 4, Screen)), [0, 1, 2, 3]);
        assert_eq!(screen_column_order(&widths(1920, 1, Screen)), [0]);
    }

    #[test]
    fn frames_split_back_into_their_columns_and_bad_lengths_are_refused() {
        let mut joined = Vec::new();
        join_column_frames(&[&[2, 9], &[], &[2, 7, 7]], &mut joined);
        assert_eq!(joined, [2, 0, 0, 0, 0, 0, 0, 0, 2, 9, 2, 7, 7]);
        let (split, reset) = split_column_frame(&joined, 3).unwrap();
        assert_eq!((split, reset), (vec![&[2u8, 9][..], &[], &[2, 7, 7]], false));
        join_column_frames(&[&[1, 0], &[1, 0]], &mut joined);
        assert!(split_column_frame(&joined, 2).unwrap().1);
        join_column_frames(&[&[5]], &mut joined);
        assert_eq!(joined, [5]);

        assert!(split_column_frame(&[], 1).is_err(), "an empty frame");
        assert!(split_column_frame(&[], 2).is_err(), "no lengths");
        assert!(split_column_frame(&[9, 0, 0, 0, 1], 2).is_err(), "length past the end");
        assert!(split_column_frame(&[0xff, 0xff, 0xff, 0xff, 1], 2).is_err(), "huge length");
        assert!(split_column_frame(&[0, 0, 0, 0, 0, 0, 0, 0], 3).is_err(), "nothing changed");
        assert!(split_column_frame(&[1, 0, 0, 0, 1, 2], 2).is_err(), "one column reset, the other not");
        assert!(split_column_frame(&[0, 0, 0, 0, 1], 2).is_err(), "a reset frame with a column left out");
    }
}
