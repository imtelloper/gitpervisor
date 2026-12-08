//! `--capture` 모드의 소프트웨어 H.264 인코더 — OpenH264(소스째 정적 링크, DOCS/remote-native-capture-design.md §3 · §6 D1).
//! 입력은 CPU 의 BGRA 프레임이다. 하드웨어 인코더(N2 의 `h264_mf_windows`)는 GPU 텍스처를 받아 모양이 달라 trait 로 묶지 않는다.

use openh264::encoder::{BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, MatrixCoefficients, RateControlMode, UsageType, VuiConfig};
use openh264::formats::{BgraSliceU8, YUVBuffer};
use openh264::{OpenH264API, Timestamp};

/// `codec_app_def.h` 의 ENCODER_OPTION_TRACE_LEVEL · WELS_LOG_QUIET. 크레이트가 다시 내보내지 않는 값이라 옮겨 적는다.
const OPENH264_ENCODER_OPTION_TRACE_LEVEL: i32 = 25;
const OPENH264_WELS_LOG_QUIET: i32 = 0;

pub(crate) struct OpenH264ScreenEncoder {
    encoder: Encoder,
    yuv: YUVBuffer,
    width: usize,
    height: usize,
    annexb: Vec<u8>,
}

impl OpenH264ScreenEncoder {
    /// `width` · `height` 는 짝수여야 한다(4:2:0). OpenH264 는 첫 `encode` 에서야 매개변수를 검사하므로 크기는 여기서 미리 거른다.
    pub(crate) fn open(width: u32, height: u32, fps: u32, max_kbps: u32) -> Result<Self, String> {
        // 3840x2160(세로 2160x3840)을 넘으면 크레이트가 첫 encode 에서 거절한다 — 레벨 5.2 가 상한이다.
        if width % 2 != 0 || height % 2 != 0 || width == 0 || height == 0 || width.max(height) > 3840 || width.min(height) > 2160 {
            return Err(format!("OpenH264 cannot encode a {width}x{height} picture"));
        }
        let config = EncoderConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .complexity(Complexity::Low)
            // 실행 머리의 IDR 하나뿐이다(§4 — 무한 GOP). 뷰어가 키프레임이 필요하면 net 이 캡쳐를 다시 띄운다.
            .intra_frame_period(IntraFramePeriod::from_num_frames(0))
            // 상한이 지켜지는 쪽: 1280x720 시험 무늬 + 잡음 · 상한 1500k · 5초(아래 rate_control_tests) — Bitrate + 건너뛰기 1511k(150장 중
            // 72장 건너뜀). 건너뛰기를 끄면 Quality · Bitrate 둘 다 2858k(1.9배), Bufferbased 17445k, Timestamp + 건너뛰기 1637k(2026-12-01 실측).
            .rate_control_mode(RateControlMode::Bitrate)
            .skip_frames(true)
            .bitrate(BitRate::from_bps(max_kbps.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .num_threads(0)
            // `read_bgra8` 는 BT.601 제한 범위 행렬로 바꾼다(크레이트 rgb2yuv.rs 의 0.257 · 0.504 · 0.098) — VUI 의 행렬도 그것으로 적는다.
            // BT.709 행렬이라 적으면 디코더가 채도 높은 색을 틀리게 되돌린다. 원색 · 전달 특성은 화면(sRGB)의 BT.709 그대로다.
            .vui(VuiConfig::bt709().matrix_coefficients(MatrixCoefficients::Smpte170M));
        let mut encoder = Encoder::with_api_config(OpenH264API::from_source(), config).map_err(|error| format!("OpenH264 did not start: {error}"))?;
        // 기본 로그 수준은 경고라 초기화 때마다 매개변수 보정 경고 몇 줄을 stderr(= 도우미 로그)에 쓴다. 초기화는 첫 encode 에서
        // 일어나므로 그 전에 끈다. 실패는 OpenH264 의 반환 코드로 오고 그것은 우리 로그에 남는다.
        let mut quiet = OPENH264_WELS_LOG_QUIET;
        // SAFETY: 초기화 전에도 받는 유일한 옵션이다(welsEncoderExt.cpp 의 SetOption). 포인터는 이 호출 동안만 쓰인다.
        let traced = unsafe { encoder.raw_api().set_option(OPENH264_ENCODER_OPTION_TRACE_LEVEL, std::ptr::addr_of_mut!(quiet).cast()) };
        if traced != 0 {
            agent_log!("OpenH264 kept its default log level (set_option returned {traced}); its warnings may appear in this log");
        }
        let (width, height) = (width as usize, height as usize);
        Ok(Self { encoder, yuv: YUVBuffer::new(width, height), width, height, annexb: Vec::new() })
    }

    /// 한 장을 인코딩해 Annex B 로 돌려준다. 비어 있으면 레이트 컨트롤이 이 장을 건너뛰었다. `ts_ms` 는 실행 시작부터의 캡쳐 시각이다 —
    /// 레이트 컨트롤이 프레임 간격을 이것으로 잰다.
    pub(crate) fn encode_bgra(&mut self, bgra: &[u8], ts_ms: u32) -> Result<&[u8], String> {
        if bgra.len() != self.width * self.height * 4 {
            return Err(format!("a {}x{} frame needs {} BGRA bytes, got {}", self.width, self.height, self.width * self.height * 4, bgra.len()));
        }
        self.yuv.read_bgra8(BgraSliceU8::new(bgra, (self.width, self.height)));
        let encoded = self.encoder.encode_at(&self.yuv, Timestamp::from_millis(u64::from(ts_ms))).map_err(|error| format!("OpenH264 did not encode a frame: {error}"))?;
        self.annexb.clear();
        encoded.write_vec(&mut self.annexb);
        Ok(&self.annexb)
    }
}

#[cfg(all(test, feature = "fake-agent"))]
mod rate_control_tests {
    use super::*;
    use crate::capture_test_pattern::TestPatternSource;

    const FPS: u32 = 30;
    const SECONDS: u32 = 5;

    /// 1280x720 · 30fps 로 5초 — (kbps, 건너뛴 장 수). `noisy` 면 아래 1/4 에 장마다 바뀌는 잡음을 얹는다: 시험 무늬만으로는
    /// 품질 모드도 상한 밑이라(실측 266k) 상한을 지키는지 가리지 못한다. 시계는 흉내만 낸다 — 타임스탬프를 33ms 씩 올린다.
    fn encode_five_seconds(max_kbps: u32, noisy: bool) -> (u64, u32) {
        let (width, height) = (1280, 720);
        let mut encoder = OpenH264ScreenEncoder::open(width, height, FPS, max_kbps).unwrap();
        let mut source = TestPatternSource::new(width, height);
        let (mut bytes, mut skipped) = (0usize, 0);
        for frame_index in 0..FPS * SECONDS {
            let mut frame = source.next_frame().to_vec();
            if noisy {
                let noise_from = frame.len() * 3 / 4;
                for (at, byte) in frame[noise_from..].iter_mut().enumerate() {
                    let mut x = (at as u32).wrapping_mul(0x9e37_79b9) ^ frame_index.wrapping_mul(0x85eb_ca6b);
                    x ^= x >> 15;
                    *byte ^= (x.wrapping_mul(0x2c1b_3c6d) >> 26) as u8;
                }
            }
            let annexb = encoder.encode_bgra(&frame, frame_index * 1000 / FPS).unwrap();
            bytes += annexb.len();
            skipped += u32::from(annexb.is_empty());
        }
        (bytes as u64 * 8 / u64::from(SECONDS) / 1000, skipped)
    }

    #[test]
    fn the_bitrate_cap_holds_on_moving_content() {
        const MAX_KBPS: u32 = 1_500;
        for noisy in [false, true] {
            let (kbps, skipped) = encode_five_seconds(MAX_KBPS, noisy);
            println!("1280x720 test pattern{}, cap {MAX_KBPS}k: {kbps} kbps, {skipped} of {} frames skipped", if noisy { " + noise" } else { "" }, FPS * SECONDS);
            assert!(kbps <= u64::from(MAX_KBPS) * 13 / 10, "noisy={noisy}: {kbps} kbps over a {MAX_KBPS}k cap");
            // 건너뛰기만으로 상한을 맞추면 화면이 멈춘다 — 잡음 화면에서도 초당 10장 넘게는 낸다
            assert!(skipped <= FPS * SECONDS * 2 / 3, "noisy={noisy}: {skipped} frames skipped");
        }
    }
}

/// 움직임이 멈춘 뒤 같은 그림을 인코더에 몇 장 더 넣으면 마지막 장의 흐림이 걷히는가(2026-12-08 — 화질 보정 장 측정). 하드웨어
/// (`h264_mf_windows`)와 이 인코더의 `#[ignore]` 측정이 같은 그림 · 같은 표를 쓴다. ffmpeg 이 PATH 에 있어야 한다(출력을 풀어 원본과 견준다).
#[cfg(test)]
pub(crate) mod still_picture_measure {
    pub(crate) const MEASURE_SIZE: (usize, usize) = (1920, 1080);
    /// 움직임 뒤에 넣는 같은 그림의 장 수.
    pub(crate) const STILL_FRAMES: usize = 12;

    /// 움직임 구간 `index` 번째 장의 Y 평면. 위 3/4 은 가는 글자 줄 비슷한 무늬를 장마다 아래로 37 · 옆으로 11 픽셀 밀고, 아래 1/4 은
    /// 장마다 바뀌는 약한 잡음(±8)이다 — 상한에 붙어 QP 가 오르게.
    pub(crate) fn moving_screen_luma(index: usize) -> Vec<u8> {
        let (width, height) = MEASURE_SIZE;
        let noise_from = height * 3 / 4;
        (0..width * height)
            .map(|at| {
                let (x, y) = (at % width, at / width);
                if y < noise_from {
                    let (tx, ty) = (x + index * 11, y + index * 37);
                    let mut h = ((tx / 6) as u32).wrapping_mul(0x9e37_79b9) ^ ((ty / 14) as u32).wrapping_mul(0x85eb_ca6b);
                    h ^= h >> 13;
                    if ty % 14 < 10 && tx % 6 < 4 && h % 3 != 0 { 220 } else { 30 }
                } else {
                    let mut h = (at as u32).wrapping_mul(0x9e37_79b9) ^ (index as u32).wrapping_mul(0x85eb_ca6b);
                    h ^= h >> 15;
                    120 + (h.wrapping_mul(0x2c1b_3c6d) >> 28) as u8
                }
            })
            .collect()
    }

    pub(crate) fn psnr_y(decoded: &[u8], reference: &[u8]) -> f64 {
        let squared: u64 = decoded.iter().zip(reference).map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2)).sum();
        let mse = squared as f64 / reference.len() as f64;
        if mse == 0.0 { 99.0 } else { 10.0 * (255.0 * 255.0 / mse).log10() }
    }

    /// `encoded`(FLV · Annex B)를 ffmpeg 로 풀어 장마다 Y 평면을 돌려준다. 장 수를 바꾸지 않게 passthrough.
    pub(crate) fn decode_y_planes(encoded: &std::path::Path) -> Vec<Vec<u8>> {
        let (width, height) = MEASURE_SIZE;
        let decoded = encoded.with_extension("yuv");
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(encoded)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv420p"])
            .arg(&decoded)
            .status()
            .expect("ffmpeg on PATH");
        assert!(status.success(), "ffmpeg could not decode {}", encoded.display());
        let raw = std::fs::read(&decoded).unwrap();
        std::fs::remove_file(&decoded).unwrap();
        raw.chunks_exact(width * height * 3 / 2).map(|frame| frame[..width * height].to_vec()).collect()
    }

    /// 움직임 마지막 세 장과 정지 장마다 (번호 · 바이트 · 그때 화면에 있는 그림의 PSNR(Y)). `outputs` = 나온 장의 (넣은 번호, 바이트) —
    /// 건너뛴 장은 없다. `reference_y(n)` = n 번째로 넣은 그림의 Y(인코더 입력 그대로).
    pub(crate) fn print_still_refinement_table(label: &str, moving: usize, outputs: &[(usize, usize)], decoded: &[Vec<u8>], reference_y: impl Fn(usize) -> Vec<u8>) {
        assert_eq!(outputs.len(), decoded.len(), "{label}: every encoded frame decodes");
        let text_rows = MEASURE_SIZE.0 * MEASURE_SIZE.1 * 3 / 4;
        println!("{label}: {} frames in, {} came out", moving + STILL_FRAMES, outputs.len());
        for index in moving - 3..moving + STILL_FRAMES {
            let Some(shown) = outputs.iter().rposition(|&(input, _)| input <= index) else { continue };
            let bytes = outputs.iter().find(|&&(input, _)| input == index).map_or(0, |&(_, bytes)| bytes);
            let reference = reference_y(index.min(moving - 1));
            let kind = if index < moving { "moving".to_string() } else { format!("still +{}", index - moving + 1) };
            println!(
                "  {index:>4} {kind:>9} {bytes:>7} B  PSNR(Y) {:.2} dB (text {:.2})",
                psnr_y(&decoded[shown], &reference),
                psnr_y(&decoded[shown][..text_rows], &reference[..text_rows])
            );
        }
    }

    /// 측정 파일을 둘 곳 — `GPV_MEASURE_DIR`, 없으면 임시 폴더. 측정이 끝나면 지운다.
    pub(crate) fn measure_file(name: &str) -> std::path::PathBuf {
        std::env::var_os("GPV_MEASURE_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from).join(name)
    }
}

#[cfg(test)]
mod still_picture_tests {
    use super::still_picture_measure::*;
    use super::*;
    use openh264::formats::YUVSource;

    /// 상한에 붙은 움직임 2초 뒤 같은 BGRA 를 `STILL_FRAMES` 장 더 넣는다 — 소프트웨어 경로의 화질 보정 장 근거(2026-12-08).
    /// `cargo test -p gpv-remote-agent --lib openh264_refines_a_still_picture -- --ignored --nocapture`
    #[test]
    #[ignore = "measures how OpenH264 treats a repeated picture — run by hand (needs ffmpeg)"]
    fn openh264_refines_a_still_picture() {
        let (width, height) = MEASURE_SIZE;
        for (fps, max_kbps) in [(30, 8_000), (30, 4_000)] {
            let bgra_of = |index: usize| -> Vec<u8> { moving_screen_luma(index).into_iter().flat_map(|v| [v, v, v, 255]).collect() };
            let mut encoder = OpenH264ScreenEncoder::open(width as u32, height as u32, fps, max_kbps).unwrap();
            let moving = 2 * fps as usize;
            let (mut stream, mut outputs) = (Vec::new(), Vec::new());
            let mut still = Vec::new();
            for index in 0..moving + STILL_FRAMES {
                if index < moving {
                    still = bgra_of(index);
                }
                let annexb = encoder.encode_bgra(&still, (index as u64 * 1000 / u64::from(fps)) as u32).unwrap();
                if !annexb.is_empty() {
                    outputs.push((index, annexb.len()));
                    stream.extend_from_slice(annexb);
                }
            }
            let path = measure_file(&format!("gpv-still-refine-openh264-{fps}-{max_kbps}.h264"));
            std::fs::write(&path, &stream).unwrap();
            let decoded = decode_y_planes(&path);
            std::fs::remove_file(&path).unwrap();
            let moving_kbps = outputs.iter().filter(|&&(input, _)| input < moving).map(|&(_, bytes)| bytes).sum::<usize>() as f64 * 8.0 / 2.0 / 1000.0;
            let label = format!("OpenH264 {width}x{height} {fps}fps cap {max_kbps}k (moving {moving_kbps:.0} kbps)");
            print_still_refinement_table(&label, moving, &outputs, &decoded, |index| {
                let mut yuv = YUVBuffer::new(width, height);
                yuv.read_bgra8(BgraSliceU8::new(&bgra_of(index), (width, height)));
                yuv.y().to_vec()
            });
        }
    }
}

#[cfg(test)]
mod build_speed_tests {
    use super::*;

    /// x86 에서 NASM 이 실패하면 OpenH264 가 경고 없이 C 판으로 굽힌다(DOCS/remote-native-capture-design.md §7 N4 · §8 — 1080p 전체
    /// 스크롤이 C 판 약 70ms, 어셈블리 판 약 15ms). 이 target 폴더의 빌드가 어느 쪽인지 한 줄로 잰다:
    /// `cargo test -p gpv-remote-agent openh264_is_the_assembly_build -- --ignored --nocapture`. 다른 일로 바쁜 PC 에서는 느리게 나올 수 있다.
    #[test]
    #[ignore = "measures this machine's build of OpenH264 — run by hand"]
    fn openh264_is_the_assembly_build() {
        let (width, height) = (1920usize, 1080usize);
        let mut encoder = OpenH264ScreenEncoder::open(width as u32, height as u32, 30, 8_000).unwrap();
        // 글자 줄 비슷한 무늬를 장마다 8줄씩 올린다 — 화면 전체가 바뀐다.
        let texture_rows = height * 2;
        let texture: Vec<u8> = (0..width * texture_rows)
            .flat_map(|at| {
                let (x, y) = (at % width, at / width);
                let mut h = ((x / 6) as u32).wrapping_mul(0x9e37_79b9) ^ ((y / 14) as u32).wrapping_mul(0x85eb_ca6b);
                h ^= h >> 13;
                let ink = y % 14 < 10 && x % 6 < 4 && h % 3 != 0;
                let v = if ink { 220 } else { 30 };
                [v, v, v, 255]
            })
            .collect();
        let mut times = Vec::new();
        for frame_index in 0..31usize {
            let from = (frame_index * 8 % height) * width * 4;
            let frame = &texture[from..from + width * height * 4];
            let started = std::time::Instant::now();
            encoder.encode_bgra(frame, frame_index as u32 * 33).unwrap();
            // 첫 장은 초기화 · IDR 이라 빼고 30장을 센다
            if frame_index > 0 {
                times.push(started.elapsed());
            }
        }
        times.sort();
        let p50 = times[times.len() / 2];
        println!("OpenH264 1920x1080 full-screen scroll: p50 {:.1}ms (assembly build ~15ms, C build ~70ms)", p50.as_secs_f64() * 1000.0);
        assert!(p50 < std::time::Duration::from_millis(30), "p50 {p50:?} — OpenH264 looks like the C build (check openh264-sys2's build output for \"Failed to compile NASM\")");
    }
}
