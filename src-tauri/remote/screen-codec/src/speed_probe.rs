//! 속도 탐침 — 장면 파일 없이 합성 장면 셋으로 인코드 · 디코드 시간과 비트열 해시를 잰다. 개발기에 없는 아키텍처(Apple Silicon ·
//! Linux ARM)를 CI 러너(`.github/workflows/screen-codec-arch.yml`)에서 재려고 둔다. 공개 저장소라 큰 장면 파일을 싣지 않는다.
//!
//! 돌리기: `cargo test -p gpv-screen-codec --lib --release screen_codec_speed_probe -- --ignored --nocapture`
//! 환경 변수(기본값): `GSC_PROBE_SIZE=1920x1080` · `GSC_PROBE_FRAMES=60` · `GSC_PROBE_THREADS=1,<코어 수>` · `GSC_PROBE_REPEAT=3` ·
//! `GSC_PROBE_QUALITY=40` · `GSC_PROBE_SCENES=video,text_scroll,typing` · `GSC_PROBE_PROFILE=screen`(`video` 면 동영상 프로필 — 줄에
//! `"profile":"video"` 가 붙는다. 반 해상도 색 잔차 커널은 그 프로필에서만 돈다) · `GSC_PROBE_COLUMNS=<크기로 고른 수>`(1 ~ 4 — 앱의
//! 동영상 단계는 1080p 를 기둥 넷으로 연다. 크기로 고르면 1080p 는 기둥 하나라 그 길의 스레드 나눔을 재지 못한다).
//! 기능 `thread-accounting` 을 켜고 빌드하면 줄에 `"accounting_ms"` 가 붙는다 — 남긴 장(회차 가운데 가장 짧은 것)들에 걸쳐 모든 스레드의
//! 갈래별 시간 합(일 · W1 ~ W4 · 잠, 기둥마다 몰이 스레드의 회차 밖 시간)과 그 장들의 인코드 벽시계 합(`wall`). 스레드 수 × `wall` 이 나눌 몫이다.
//! 스레드 기본값이 4 가 아니라 코어 수인 것은 macOS 러너가 3 vCPU 라서다 — 코어보다 많이 띄우면 스레드끼리 코어를 다투어 값이 흔들린다.
//!
//! 출력: 장면 × 스레드마다 `{` 로 시작하는 JSON 한 줄. 시간은 장마다 회차(`GSC_PROBE_REPEAT`) 가운데 가장 짧은 값을 남긴 뒤 장들에 걸쳐
//! min · p50 · p95 를 낸다(공유 러너의 잡음을 덜 탄다). `hash` 는 그 설정의 모든 장 비트열 해시다 — 같은 장면 · 크기 · 눈금이면
//! x86_64 · aarch64 에서 같아야 한다(러너들의 줄을 나란히 놓고 본다).
//! 스레드 수는 비트열을 바꾸지 않는다(`difference` 의 1 · 8 스레드 대조 시험, 고정 벡터 시험이 박아 둔 계약) — 그래서 한 장면의 스레드별 줄은
//! 해시가 같아야 하고, 다르면 여기서 패닉한다.

use crate::bitstream_fixed_vectors::fnv1a64;
use crate::tests::{text_like_bgra, Noise};
use crate::*;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeScene {
    /// 잡음 두 겹을 서로 반대로, 소수 화소 위상으로 민다 + 잡티 — 움직임 탐색 · 1/4 화소 · 변환층이 일한다.
    Video,
    /// 글자 화면을 장마다 3줄씩 굴린다.
    TextScroll,
    /// 글자 화면에서 장마다 8x16 칸 하나만 바뀐다.
    Typing,
}

impl ProbeScene {
    const ALL: [ProbeScene; 3] = [ProbeScene::Video, ProbeScene::TextScroll, ProbeScene::Typing];

    fn name(self) -> &'static str {
        match self {
            ProbeScene::Video => "video",
            ProbeScene::TextScroll => "text_scroll",
            ProbeScene::Typing => "typing",
        }
    }

    fn parse(name: &str) -> Self {
        Self::ALL.into_iter().find(|scene| scene.name() == name).unwrap_or_else(|| panic!("GSC_PROBE_SCENES: unknown scene {name:?}"))
    }
}

struct ProbeSettings {
    width: u32,
    height: u32,
    frames: usize,
    threads: Vec<usize>,
    repeat: usize,
    quality: u8,
    scenes: Vec<ProbeScene>,
    profile: ScreenCodecProfile,
    columns: usize,
}

fn probe_env(name: &str, default: &str) -> String {
    match std::env::var(name) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => default.to_string(),
        Err(why) => panic!("{name}: {why}"),
    }
}

fn probe_number<T: std::str::FromStr>(name: &str, text: &str) -> T
where
    T::Err: std::fmt::Display,
{
    text.trim().parse().unwrap_or_else(|why| panic!("{name}={text:?}: {why}"))
}

fn probe_cores() -> usize {
    std::thread::available_parallelism().expect("available_parallelism").get()
}

fn probe_settings_from_env() -> ProbeSettings {
    let size = probe_env("GSC_PROBE_SIZE", "1920x1080");
    let (width, height) = size.split_once('x').unwrap_or_else(|| panic!("GSC_PROBE_SIZE={size:?}: expected WIDTHxHEIGHT"));
    let cores = probe_cores();
    let default_threads = if cores > 1 { format!("1,{cores}") } else { "1".to_string() };
    let threads = probe_env("GSC_PROBE_THREADS", &default_threads);
    let scenes = probe_env("GSC_PROBE_SCENES", "video,text_scroll,typing");
    let (width, height) = (probe_number("GSC_PROBE_SIZE", width), probe_number("GSC_PROBE_SIZE", height));
    ProbeSettings {
        width,
        height,
        frames: probe_number("GSC_PROBE_FRAMES", &probe_env("GSC_PROBE_FRAMES", "60")),
        threads: threads.split(',').map(|count| probe_number("GSC_PROBE_THREADS", count)).collect(),
        repeat: probe_number("GSC_PROBE_REPEAT", &probe_env("GSC_PROBE_REPEAT", "3")),
        quality: probe_number("GSC_PROBE_QUALITY", &probe_env("GSC_PROBE_QUALITY", "40")),
        scenes: scenes.split(',').map(|name| ProbeScene::parse(name.trim())).collect(),
        profile: match probe_env("GSC_PROBE_PROFILE", "screen").as_str() {
            "screen" => ScreenCodecProfile::Screen,
            "video" => ScreenCodecProfile::Video,
            other => panic!("GSC_PROBE_PROFILE={other:?}: expected screen or video"),
        },
        columns: probe_number("GSC_PROBE_COLUMNS", &probe_env("GSC_PROBE_COLUMNS", &screen_codec_columns(width, height).to_string())),
    }
}

/// 값 잡음 한 옥타브(0 ~ 255) — 격자점마다 해시 값, 사이는 쌍선형. 좌표는 1/4 화소 단위다. 정수만 써서 어느 아키텍처에서도 같은 그림이다.
fn probe_value_noise(quarter_x: i64, quarter_y: i64, period: i64, seed: u32) -> i64 {
    let scale = period * 4;
    let (cell_x, cell_y) = (quarter_x.div_euclid(scale), quarter_y.div_euclid(scale));
    let (fraction_x, fraction_y) = (quarter_x.rem_euclid(scale), quarter_y.rem_euclid(scale));
    let lattice = |x: i64, y: i64| i64::from(((x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed).wrapping_mul(0xC2B2_AE3D) >> 24);
    let top = lattice(cell_x, cell_y) * (scale - fraction_x) + lattice(cell_x + 1, cell_y) * fraction_x;
    let bottom = lattice(cell_x, cell_y + 1) * (scale - fraction_x) + lattice(cell_x + 1, cell_y + 1) * fraction_x;
    (top * (scale - fraction_y) + bottom * fraction_y) / (scale * scale)
}

fn probe_noise_layer(quarter_x: i64, quarter_y: i64, seed: u32) -> i64 {
    (4 * probe_value_noise(quarter_x, quarter_y, 96, seed) + 2 * probe_value_noise(quarter_x, quarter_y, 24, seed + 1) + probe_value_noise(quarter_x, quarter_y, 6, seed + 2)) / 7
}

/// 한 겹은 장마다 (3.25, 1.5), 다른 겹은 (-2.75, 0.5) 화소 — 1/4 화소 단위로 (13, 6) · (-11, 2).
fn probe_video_frame(width: u32, height: u32, frame: u32) -> Vec<u8> {
    let step = i64::from(frame);
    let mut grain = Noise(0x9E37_79B9_7F4A_7C15 ^ u64::from(frame + 1));
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..i64::from(height) {
        for x in 0..i64::from(width) {
            let a = probe_noise_layer(4 * x + 13 * step, 4 * y + 6 * step, 1);
            let b = probe_noise_layer(4 * x - 11 * step, 4 * y + 2 * step, 11);
            let channel = |value: i64, grain: &mut Noise| (value + (grain.next() % 13) as i64 - 6).clamp(0, 255) as u8;
            let (blue, green, red) = (channel((a + 3 * b) / 4, &mut grain), channel((a + b) / 2, &mut grain), channel((3 * a + b) / 4, &mut grain));
            out.extend([blue, green, red, 0xff]);
        }
    }
    out
}

/// 장 `frame` 의 글자 하나를 8x16 칸에 그린다 — 칸은 왼쪽 위부터 차례로(타자처럼) 채워 간다.
fn probe_type_one_cell(picture: &mut [u8], width: u32, height: u32, frame: u32) {
    let (columns, rows) = ((width / 8).max(1), (height / 16).max(1));
    let (left, top) = (frame % columns * 8, frame / columns % rows * 16);
    for y in top..(top + 16).min(height) {
        for x in left..(left + 8).min(width) {
            let (dx, dy) = (x - left, y - top);
            let ink = (1..7).contains(&dx) && (3..13).contains(&dy) && (frame.wrapping_mul(2654435761) ^ (dx * 3 + dy * 5)).rotate_left(dy) % 3 == 0;
            let at = ((y * width + x) * 4) as usize;
            picture[at..at + 4].copy_from_slice(if ink { &[0x20, 0x30, 0x40, 0xff] } else { &[0xfa, 0xf8, 0xf6, 0xff] });
        }
    }
}

fn probe_scene_pictures(scene: ProbeScene, width: u32, height: u32, frames: usize) -> Vec<Vec<u8>> {
    match scene {
        ProbeScene::Video => (0..frames as u32).map(|frame| probe_video_frame(width, height, frame)).collect(),
        ProbeScene::TextScroll => (0..frames as u32).map(|frame| text_like_bgra(width, height, 3 * frame)).collect(),
        ProbeScene::Typing => {
            let mut picture = text_like_bgra(width, height, 0);
            (0..frames as u32)
                .map(|frame| {
                    probe_type_one_cell(&mut picture, width, height, frame);
                    picture.clone()
                })
                .collect()
        }
    }
}

/// 가장 가까운 순위 백분위(`sorted` 는 오름차순, 비어 있으면 0).
fn probe_percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() as f64 * fraction).ceil() as usize).clamp(1, sorted.len()) - 1]
}

/// 설정대로 재고 JSON 줄들을 돌려준다(줄마다 바로 찍기도 한다 — CI 로그에서 진행이 보이게).
fn run_speed_probe(settings: &ProbeSettings) -> Vec<String> {
    let (width, height) = (settings.width, settings.height);
    let mut lines = Vec::new();
    for &scene in &settings.scenes {
        let pictures = probe_scene_pictures(scene, width, height, settings.frames);
        let mut first_hash: Option<(usize, u64)> = None;
        for &threads in &settings.threads {
            let mut encode_ms = vec![f64::INFINITY; pictures.len()];
            let mut decode_ms = vec![f64::INFINITY; pictures.len()];
            let mut stages_ms = vec![[0.0; 5]; pictures.len()];
            #[cfg(feature = "thread-accounting")]
            let mut accounting_ns = vec![([0u64; 6], [0u64; 8]); pictures.len()];
            let mut stream_hash: Option<(usize, u64)> = None;
            for round in 0..settings.repeat.max(1) {
                let mut encoder = ScreenEncoder::new_with_profile(width, height, threads, settings.columns, settings.profile).unwrap();
                encoder.set_quality(settings.quality);
                let header = encoder.stream_header();
                let mut decoder = ScreenDecoder::new(&header).unwrap();
                let (mut frame, mut stream, mut frame_bytes) = (Vec::new(), header, 0);
                for (index, picture) in pictures.iter().enumerate() {
                    #[cfg(feature = "thread-accounting")]
                    let accounting_before = screen_encoder_thread_accounting();
                    let start = Instant::now();
                    let kind = encoder.encode_bgra(picture, &mut frame).unwrap();
                    let elapsed = start.elapsed().as_secs_f64() * 1e3;
                    #[cfg(feature = "thread-accounting")]
                    let accounting_after = screen_encoder_thread_accounting();
                    if elapsed < encode_ms[index] {
                        encode_ms[index] = elapsed;
                        stages_ms[index] = screen_encoder_last_stages(&encoder).milliseconds;
                        #[cfg(feature = "thread-accounting")]
                        {
                            let spent = |after: &[u64], before: &[u64], out: &mut [u64]| out.iter_mut().zip(after.iter().zip(before)).for_each(|(o, (a, b))| *o = a.saturating_sub(*b));
                            spent(&accounting_after.0, &accounting_before.0, &mut accounting_ns[index].0);
                            spent(&accounting_after.1, &accounting_before.1, &mut accounting_ns[index].1);
                        }
                    }
                    stream.extend((frame.len() as u32).to_le_bytes());
                    stream.extend_from_slice(&frame);
                    frame_bytes += frame.len();
                    if kind != EncodedScreenFrame::Unchanged {
                        let start = Instant::now();
                        decoder.decode(&frame).unwrap_or_else(|why| panic!("{} {threads} threads frame {index}: {why}", scene.name()));
                        decode_ms[index] = decode_ms[index].min(start.elapsed().as_secs_f64() * 1e3);
                    }
                    // 견주기는 시간 밖에서, 첫 회차만 — 1080p 두 장을 베껴 견주는 값이 회차마다 들 까닭이 없다
                    if round == 0 {
                        assert!(decoder.picture() == encoder.reconstructed_picture(), "{} {threads} threads frame {index}: decoder differs from the encoder", scene.name());
                    }
                }
                let hash = (frame_bytes, fnv1a64(stream.iter().copied()));
                assert!(stream_hash.is_none_or(|earlier| earlier == hash), "{} {threads} threads: round {round} produced a different bitstream", scene.name());
                stream_hash = Some(hash);
            }
            let (frame_bytes, hash) = stream_hash.expect("at least one round");
            assert!(first_hash.is_none_or(|earlier| earlier == (frame_bytes, hash)), "{}: {threads} threads changed the bitstream", scene.name());
            first_hash = Some((frame_bytes, hash));

            let mut sorted = encode_ms.clone();
            sorted.sort_by(f64::total_cmp);
            let mut decoded: Vec<f64> = decode_ms.into_iter().filter(|ms| ms.is_finite()).collect();
            decoded.sort_by(f64::total_cmp);
            let stage_sums: Vec<String> = ScreenEncoderStages::NAMES
                .iter()
                .enumerate()
                .map(|(stage, name)| format!("\"{name}\":{:.2}", stages_ms.iter().map(|frame| frame[stage]).sum::<f64>()))
                .collect();
            #[cfg(not(feature = "thread-accounting"))]
            let accounting = "";
            #[cfg(feature = "thread-accounting")]
            let accounting = {
                let ms = |ns: u64| ns as f64 / 1e6;
                let named: Vec<String> = SCREEN_ENCODER_THREAD_ACCOUNTING_NAMES
                    .iter()
                    .enumerate()
                    .map(|(category, name)| format!("\"{name}\":{:.2}", ms(accounting_ns.iter().map(|frame| frame.0[category]).sum())))
                    .collect();
                let serial: Vec<String> = (0..settings.columns).map(|column| format!("{:.2}", ms(accounting_ns.iter().map(|frame| frame.1[column]).sum()))).collect();
                format!(",\"accounting_ms\":{{\"wall\":{:.2},{},\"serial\":[{}]}}", encode_ms.iter().sum::<f64>(), named.join(","), serial.join(","))
            };
            let line = format!(
                "{{\"arch\":\"{}\",\"cores\":{},\"scene\":\"{}\"{},\"size\":\"{width}x{height}\",\"columns\":{},\"threads\":{threads},\"frames\":{},\"repeat\":{},\"quality\":{},\
                 \"encode_ms\":{{\"min\":{:.2},\"p50\":{:.2},\"p95\":{:.2}}},\"stages_ms\":{{{}}},\"decode_ms_p50\":{:.2},\"bytes\":{frame_bytes},\"hash\":\"{hash:016x}\"{accounting}}}",
                std::env::consts::ARCH,
                probe_cores(),
                scene.name(),
                // 화면 프로필 줄은 이 칸이 생기기 전과 글자까지 같게 둔다(앞 실행들의 줄과 나란히 본다)
                if settings.profile == ScreenCodecProfile::Video { ",\"profile\":\"video\"" } else { "" },
                settings.columns,
                pictures.len(),
                settings.repeat.max(1),
                settings.quality,
                probe_percentile(&sorted, 0.0),
                probe_percentile(&sorted, 0.5),
                probe_percentile(&sorted, 0.95),
                stage_sums.join(","),
                probe_percentile(&decoded, 0.5),
            );
            println!("{line}");
            lines.push(line);
        }
    }
    lines
}

#[test]
#[ignore = "speed probe, takes minutes — run by CI (screen-codec-arch.yml) or by hand with --ignored"]
fn screen_codec_speed_probe() {
    // 시험이 한 줄로 돌면(`--test-threads=1` 등) libtest 가 "test … " 를 줄바꿈 없이 먼저 찍는다 — 빈 줄로 끊어야 첫 JSON 줄이 `{` 로
    // 시작한다(CI 가 `grep '^{'` 로 거른다)
    println!();
    run_speed_probe(&probe_settings_from_env());
}

#[test]
fn speed_probe_runs_on_a_tiny_picture_and_prints_one_line_per_scene_and_thread_count() {
    let settings = ProbeSettings { width: 72, height: 40, frames: 4, threads: vec![1, 2], repeat: 2, quality: 40, scenes: ProbeScene::ALL.to_vec(), profile: ScreenCodecProfile::Screen, columns: 1 };
    let lines = run_speed_probe(&settings);
    assert_eq!(lines.len(), 6);
    for (line, scene) in lines.iter().zip(ProbeScene::ALL.into_iter().flat_map(|scene| [scene, scene])) {
        assert!(line.starts_with('{') && line.ends_with('}') && !line.contains('\n'), "{line}");
        assert!(line.contains(&format!("\"scene\":\"{}\"", scene.name())), "{line}");
    }
    // 프로필 · 기둥 옵션이 줄의 글자만이 아니라 인코더에 닿는지 — 해시는 스트림 머리(이름 · 기둥 수)부터 덮으므로 달라야 한다
    let hash_of = |profile, columns| {
        let settings = ProbeSettings { width: 520, height: 48, frames: 2, threads: vec![1], repeat: 1, quality: 40, scenes: vec![ProbeScene::Video], profile, columns };
        let line = run_speed_probe(&settings).remove(0);
        line.split("\"hash\":\"").nth(1).expect("hash")[..16].to_string()
    };
    let screen_one_column = hash_of(ScreenCodecProfile::Screen, 1);
    assert_ne!(hash_of(ScreenCodecProfile::Video, 1), screen_one_column);
    assert_ne!(hash_of(ScreenCodecProfile::Screen, 2), screen_one_column);
}

// ---- 장마다 고정 비용 탐침 — 화면이 조금만 바뀐 장에서 인코더가 화면 넓이에 비례해 하는 일을 앞뒤로 견주려고 ----
//
// 돌리기: `cargo test -p gpv-screen-codec --lib --release --offline encoder_fixed_cost_stage_probe -- --ignored --nocapture --test-threads=1`
// `EFC_CELLS=4k_c4_t8_block,typing_1080p_c1_t8` 처럼 칸 이름을 주면 그 칸만 돈다.
// 칸마다 `EFC cell=… frames=… total_p50=… total_p90=… store_p50=… stages_p50=<structure,decision,exact,transform,finish> bytes=… hash=…` 한 줄.
// 재는 구간은 `encode_bgra` 한 번(BGRA 를 넘겨받아 바이트를 낼 때까지)이고, 그림 고치기 · 해시는 구간 밖이다. `store` = 전체 − 단계 합 —
// 단계 시계가 덮지 않는 store_bgra · 기둥 띄우기 · 잇기 몫이다. 기둥이 여럿이면 단계 값은 기둥 가운데 가장 긴 것이라(`screen_encoder_last_stages`)
// 이 뺄셈은 어림이다. `hash` 는 잰 장들의 비트열 해시 — 앞뒤 실행 파일이 같은 바이트를 냈는지 이것으로 본다.

#[derive(Clone, Copy, PartialEq, Eq)]
enum FixedCostScene {
    /// (800, 600) 의 8x8 하나가 장마다 바탕 ↔ 단색
    OneBlock,
    /// 64x64 타일 1%(자리는 씨앗 고정)가 장마다 바탕 ↔ 단색
    Tiles1Percent,
    Typing,
    Video,
}

struct FixedCostCell {
    name: &'static str,
    width: u32,
    height: u32,
    columns: usize,
    threads: usize,
    scene: FixedCostScene,
    frames: usize,
}

const fn fixed_cost_cell(name: &'static str, (width, height): (u32, u32), columns: usize, threads: usize, scene: FixedCostScene) -> FixedCostCell {
    let frames = if matches!(scene, FixedCostScene::Video) { 120 } else { 200 };
    FixedCostCell { name, width, height, columns, threads, scene, frames }
}

const FIXED_COST_CELLS: [FixedCostCell; 11] = [
    fixed_cost_cell("4k_c4_t8_block", (3840, 2160), 4, 8, FixedCostScene::OneBlock),
    fixed_cost_cell("4k_c4_t16_block", (3840, 2160), 4, 16, FixedCostScene::OneBlock),
    fixed_cost_cell("4k_c4_t8_tiles1", (3840, 2160), 4, 8, FixedCostScene::Tiles1Percent),
    fixed_cost_cell("4k_c4_t16_tiles1", (3840, 2160), 4, 16, FixedCostScene::Tiles1Percent),
    fixed_cost_cell("4k_c4_t8_typing", (3840, 2160), 4, 8, FixedCostScene::Typing),
    fixed_cost_cell("4k_c4_t16_typing", (3840, 2160), 4, 16, FixedCostScene::Typing),
    fixed_cost_cell("video_1080p_c1_t8", (1920, 1080), 1, 8, FixedCostScene::Video),
    fixed_cost_cell("video_1080p_c4_t8", (1920, 1080), 4, 8, FixedCostScene::Video),
    fixed_cost_cell("video_4k_c4_t8", (3840, 2160), 4, 8, FixedCostScene::Video),
    fixed_cost_cell("typing_1080p_c1_t8", (1920, 1080), 1, 8, FixedCostScene::Typing),
    fixed_cost_cell("typing_1080p_c4_t3", (1920, 1080), 4, 3, FixedCostScene::Typing),
];

/// 실제 캡쳐 루프는 장 사이가 16ms 이상이라 돕는 스레드가 잠든 채(`HELPER_SPIN` 300µs 를 넘김) 장을 받는다 — 탐침도 장 사이를 그만큼 띄운다.
const FIXED_COST_GAP: std::time::Duration = std::time::Duration::from_millis(2);

/// 그림의 사각형들과 그 자리의 다른 내용 — 부를 때마다 맞바꿔 두 그림을 번갈아 낸다(4K 그림 둘을 들지 않으려고). 사각형은 겹치지 않는다.
struct ProbeSwap {
    width: usize,
    rects: Vec<(usize, usize, usize, usize)>,
    other: Vec<u8>,
}

impl ProbeSwap {
    fn new(width: usize, rects: Vec<(usize, usize, usize, usize)>, mut color: impl FnMut() -> [u8; 4]) -> Self {
        let other = rects.iter().flat_map(|&(_, _, w, h)| color().repeat(w * h)).collect();
        Self { width, rects, other }
    }

    fn swap(&mut self, picture: &mut [u8]) {
        let mut at = 0;
        for &(x, y, w, h) in &self.rects {
            for row in y..y + h {
                let start = (row * self.width + x) * 4;
                picture[start..start + w * 4].swap_with_slice(&mut self.other[at..at + w * 4]);
                at += w * 4;
            }
        }
    }
}

fn run_fixed_cost_cell(cell: &FixedCostCell) -> String {
    let (width, height) = (cell.width, cell.height);
    let (w, h) = (width as usize, height as usize);
    let mut swap = match cell.scene {
        FixedCostScene::OneBlock => Some(ProbeSwap::new(w, vec![(800, 600, 8, 8)], || [0x56, 0x34, 0x12, 0xff])),
        FixedCostScene::Tiles1Percent => {
            let mut random = Noise(u64::from(width) ^ 0xe0);
            let (tiles_wide, tiles_high) = (w.div_ceil(64), h.div_ceil(64));
            let mut picked = vec![false; tiles_wide * tiles_high];
            let mut rects = Vec::new();
            while rects.len() < picked.len().div_ceil(100) {
                let tile = (random.next() % picked.len() as u64) as usize;
                if !std::mem::replace(&mut picked[tile], true) {
                    let (x, y) = (tile % tiles_wide * 64, tile / tiles_wide * 64);
                    rects.push((x, y, 64.min(w - x), 64.min(h - y)));
                }
            }
            Some(ProbeSwap::new(w, rects, || {
                let [b, g, r, _] = (random.next() as u32).to_le_bytes();
                [b, g, r, 0xff]
            }))
        }
        FixedCostScene::Typing | FixedCostScene::Video => None,
    };
    let mut picture = if cell.scene == FixedCostScene::Video { probe_video_frame(width, height, 0) } else { text_like_bgra(width, height, 0) };
    let mut advance = |picture: &mut Vec<u8>, frame: u32| match (&mut swap, cell.scene) {
        (Some(swap), _) => swap.swap(picture),
        (None, FixedCostScene::Typing) => probe_type_one_cell(picture, width, height, frame),
        (None, _) => *picture = probe_video_frame(width, height, frame),
    };
    let mut encoder = ScreenEncoder::new_with_profile(width, height, cell.threads, cell.columns, ScreenCodecProfile::Screen).unwrap();
    encoder.set_quality(40);
    let mut out = Vec::new();
    // 초기화 장과 첫 차이 장은 재지 않는다 — 앞 장 · 기록이 장면에 맞춰진 뒤부터
    encoder.encode_bgra(&picture, &mut out).unwrap();
    advance(&mut picture, 1);
    encoder.encode_bgra(&picture, &mut out).unwrap();
    let (mut totals, mut stores, mut stages) = (Vec::new(), Vec::new(), vec![Vec::new(); 5]);
    let (mut bytes, mut hashes) = (0, Vec::new());
    for frame in 0..cell.frames {
        advance(&mut picture, frame as u32 + 2);
        std::thread::sleep(FIXED_COST_GAP);
        let start = Instant::now();
        encoder.encode_bgra(&picture, &mut out).unwrap();
        let total = start.elapsed().as_secs_f64() * 1e3;
        let spent = screen_encoder_last_stages(&encoder).milliseconds;
        totals.push(total);
        stores.push(total - spent.iter().sum::<f64>());
        stages.iter_mut().zip(spent).for_each(|(stage, ms)| stage.push(ms));
        bytes += out.len();
        hashes.extend(fnv1a64(out.iter().copied()).to_le_bytes());
    }
    let p50 = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        probe_percentile(values, 0.5)
    };
    let total_p50 = p50(&mut totals);
    let stage_p50: Vec<String> = stages.iter_mut().map(|stage| format!("{:.3}", p50(stage))).collect();
    format!(
        "EFC cell={} frames={} total_p50={total_p50:.3} total_p90={:.3} store_p50={:.3} stages_p50={} bytes={bytes} hash={:016x}",
        cell.name,
        cell.frames,
        probe_percentile(&totals, 0.9),
        p50(&mut stores),
        stage_p50.join(","),
        fnv1a64(hashes),
    )
}

#[test]
#[ignore = "timing probe, takes a few minutes — run by hand with --release --ignored"]
fn encoder_fixed_cost_stage_probe() {
    let wanted = probe_env("EFC_CELLS", "");
    let names: Vec<&str> = wanted.split(',').map(str::trim).filter(|name| !name.is_empty()).collect();
    for name in &names {
        assert!(FIXED_COST_CELLS.iter().any(|cell| cell.name == *name), "EFC_CELLS: unknown cell {name:?}");
    }
    println!();
    for cell in FIXED_COST_CELLS.iter().filter(|cell| names.is_empty() || names.contains(&cell.name)) {
        println!("{}", run_fixed_cost_cell(cell));
    }
}
