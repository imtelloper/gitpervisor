//! `--capture` 모드의 소프트웨어 H.264 인코더 — Cisco 가 배포한 OpenH264 바이너리를 실행 중에 로드한다(DOCS/remote-native-capture-design.md
//! §3 · §6 D1). 소스에서 빌드해 싣지 않는 이유는 H.264 특허다 — Cisco 가 사용료를 내는 것은 Cisco 바이너리를 사용자 기기가 Cisco 서버에서
//! 직접 받을 때뿐이다(받는 일은 메인 앱의 remote_openh264_codec.rs). 입력은 CPU 의 BGRA 프레임이다(`BgraH264Encoder`).

use std::path::{Path, PathBuf};

use crate::native_capture::BgraH264Encoder;
use gpv_remote_core::cisco_openh264::{judge_cisco_openh264_library, CiscoOpenh264Unusable, GPV_OPENH264_LIB};
use openh264::encoder::{BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod, MatrixCoefficients, RateControlMode, UsageType, VuiConfig};
use openh264::formats::{BgraSliceU8, YUVBuffer};
use openh264::{OpenH264API, Timestamp};

/// 이 프로세스가 로드할 Cisco 라이브러리(`GPV_OPENH264_LIB`). 후보 목록을 만들 때(session_guard)와 캡쳐 자식이 인코더를 열기 전
/// (native_capture) 둘 다 본다. 권한 있는 프로세스(SYSTEM · 승격 · root — 로그온 화면 서비스 · 권한 입력 중계가 띄운 캡쳐)는 언제나 Err 다:
/// 사용자가 쓸 수 있는 폴더의 라이브러리를 그 권한으로 로드하면, 해시를 본 뒤 로드하기 전에 파일 · 정션을 바꿔치는 권한 상승 통로가 된다.
/// 토큰을 못 읽어도 권한 있는 것으로 본다(`agent_child_mode_refusal`).
pub(crate) fn cisco_openh264_library_for_this_process() -> Result<PathBuf, CiscoOpenh264Unusable> {
    let configured = std::env::var_os(GPV_OPENH264_LIB);
    judge_cisco_openh264_library(configured.as_deref(), crate::agent_child_mode_refusal().is_some(), Path::is_file)
}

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
    /// `library` 는 Cisco 바이너리다 — 크레이트에 든 허용 목록과 SHA-256 이 맞을 때만 로드된다(`from_blob_path`, 검사를 건너뛰는
    /// `_unchecked` 는 쓰지 않는다).
    pub(crate) fn open(library: &Path, width: u32, height: u32, fps: u32, max_kbps: u32) -> Result<Self, String> {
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
        let api = OpenH264API::from_blob_path(library).map_err(|error| format!("the Cisco OpenH264 library {} was not loaded: {error}", library.display()))?;
        let mut encoder = Encoder::with_api_config(api, config).map_err(|error| format!("OpenH264 did not start: {error}"))?;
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
}

impl BgraH264Encoder for OpenH264ScreenEncoder {
    /// 레이트 컨트롤이 프레임 간격을 `ts_ms` 로 잰다.
    fn encode_bgra(&mut self, bgra: &[u8], ts_ms: u32) -> Result<&[u8], String> {
        if bgra.len() != self.width * self.height * 4 {
            return Err(format!("a {}x{} frame needs {} BGRA bytes, got {}", self.width, self.height, self.width * self.height * 4, bgra.len()));
        }
        self.yuv.read_bgra8(BgraSliceU8::new(bgra, (self.width, self.height)));
        self.encode_last_picture(ts_ms)
    }

    /// 변환한 YUV 를 그대로 쓴다 — BGRA 를 장마다 따로 보관하면 1440p 에서 14.7MB 를 매 장 복사해야 한다. 첫 `encode_bgra` 전에는 검은 그림이다.
    fn encode_last_picture(&mut self, ts_ms: u32) -> Result<&[u8], String> {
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
        let mut encoder = OpenH264ScreenEncoder::open(&crate::cisco_openh264_library_for_tests(), width, height, FPS, max_kbps).unwrap();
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
pub(crate) mod still_picture_tests {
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
            let mut encoder = OpenH264ScreenEncoder::open(&crate::cisco_openh264_library_for_tests(), width as u32, height as u32, fps, max_kbps).unwrap();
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

    pub(crate) const SCROLL_LINE_HEIGHT: usize = 18;
    const SCROLL_CELL_WIDTH: usize = 9;

    fn scroll_mix(mut x: u64) -> u64 {
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^ (x >> 33)
    }

    /// 하드웨어 측정(§8 표 1 · 7)과 같은 글자 문서 — 어두운 바탕(30)에 밝은(220) 글자 줄, 줄 높이 18 · 글자 칸 9 마다 무작위 5×9 점
    /// 무늬. `h264_mf_windows` 의 `ScrollDocument` 는 Windows 에서만 컴파일돼(X11 · macOS 가 이 인코더의 주 사용처다) 같은 해시로 옮겨 둔다.
    pub(crate) struct OpenH264ScrollDocument {
        size: (usize, usize),
        luma: Vec<u8>,
    }

    impl OpenH264ScrollDocument {
        pub(crate) fn new(size: (usize, usize), rows: usize) -> Self {
            let width = size.0;
            let luma = (0..width * rows)
                .map(|at| {
                    let (x, y) = (at % width, at / width);
                    let (line, row, cell, column) = (y / SCROLL_LINE_HEIGHT, y % SCROLL_LINE_HEIGHT, x / SCROLL_CELL_WIDTH, x % SCROLL_CELL_WIDTH);
                    if !(4..13).contains(&row) || !(2..7).contains(&column) {
                        return 30;
                    }
                    let line_hash = scroll_mix(line as u64 ^ 0x5eed);
                    if line_hash % 7 == 0 || cell as u64 >= 20 + line_hash % 194 {
                        return 30;
                    }
                    let glyph = scroll_mix(((line as u64) << 20) ^ cell as u64 ^ 0x9e37_79b9);
                    let bit = 8 + (row - 4) * 5 + (column - 2);
                    if glyph % 6 != 0 && (glyph >> bit) & 1 == 1 { 220 } else { 30 }
                })
                .collect();
            Self { size, luma }
        }

        /// 문서의 `top` 줄부터 한 화면.
        pub(crate) fn view(&self, top: usize) -> &[u8] {
            let (width, height) = self.size;
            &self.luma[top * width..(top + height) * width]
        }

        /// `top` 화면 가운데쯤 글자 사이에 커서(2×16 밝은 막대)를 그린 것 — 깜빡이는 커서 장.
        pub(crate) fn with_cursor(&self, top: usize) -> Self {
            let width = self.size.0;
            let mut luma = self.luma.clone();
            for row in top + 501..top + 517 {
                luma[row * width + 961..row * width + 963].fill(235);
            }
            Self { size: self.size, luma }
        }
    }

    /// 회색 BGRA(v, v, v) 가 `read_bgra8` 뒤 되는 Y — 측정 그림은 회색뿐이라 원본 Y 를 화면마다 변환하지 않고 표로 바꾼다.
    fn gray_to_luma_table() -> [u8; 256] {
        let mut table = [0u8; 256];
        for (value, luma) in table.iter_mut().enumerate() {
            let v = value as u8;
            let mut yuv = YUVBuffer::new(2, 2);
            yuv.read_bgra8(BgraSliceU8::new(&[v, v, v, 255].repeat(4), (2, 2)));
            *luma = yuv.y()[0];
        }
        table
    }

    #[derive(Debug, Clone, Copy)]
    pub(crate) struct OpenH264ScrollFrame {
        pub(crate) top: usize,
        /// 커서를 그린 문서에서 보여 준다.
        pub(crate) cursor: bool,
        /// 이 장 앞에 `force_intra_frame` — IDR 로 낸다.
        pub(crate) force_intra: bool,
        /// 캡쳐 루프의 보정 규칙이 넣은 장 — 표에 가르기만 한다.
        pub(crate) refine: bool,
    }

    impl OpenH264ScrollFrame {
        pub(crate) fn at(top: usize) -> Self {
            Self { top, cursor: false, force_intra: false, refine: false }
        }
    }

    pub(crate) struct OpenH264ScrollRun {
        pub(crate) frames: Vec<OpenH264ScrollFrame>,
        /// 넣은 장마다 출력 바이트(0 = 레이트 컨트롤이 건너뛰었다).
        pub(crate) bytes: Vec<usize>,
        /// 넣은 장마다 그때 화면에 있는 그림의 PSNR(Y) — 건너뛴 장이면 앞서 나온 장이 그대로 보인다.
        pub(crate) psnr: Vec<f64>,
        /// 장마다 encode_bgra 걸린 시간(ms).
        pub(crate) encode_ms: Vec<f64>,
    }

    /// 장을 하나씩 정해 넣는다 — `next_frame(지금까지의 출력 바이트)` 가 None 이면 끝. 캡쳐 루프처럼 앞 장의 크기를 보고 다음을 정할 수 있다.
    /// 타임스탬프는 장 번호 × 1/fps(루프의 눈금과 같다).
    pub(crate) fn run_openh264_scroll(
        size: (usize, usize),
        fps: u32,
        max_kbps: u32,
        documents: [&OpenH264ScrollDocument; 2],
        mut next_frame: impl FnMut(&[usize]) -> Option<OpenH264ScrollFrame>,
        name: &str,
    ) -> OpenH264ScrollRun {
        use std::io::Read;
        let (width, height) = size;
        let luma_of = gray_to_luma_table();
        let mut encoder = OpenH264ScreenEncoder::open(&crate::cisco_openh264_library_for_tests(), width as u32, height as u32, fps, max_kbps).unwrap();
        let (mut frames, mut bytes, mut encode_ms, mut stream) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut bgra, mut shown) = (Vec::new(), None);
        while let Some(frame) = next_frame(&bytes) {
            if shown != Some((frame.top, frame.cursor)) {
                bgra = documents[usize::from(frame.cursor)].view(frame.top).iter().flat_map(|&v| [v, v, v, 255]).collect();
                shown = Some((frame.top, frame.cursor));
            }
            if frame.force_intra {
                encoder.encoder.force_intra_frame();
            }
            let started = std::time::Instant::now();
            let annexb = encoder.encode_bgra(&bgra, (frames.len() as u64 * 1000 / u64::from(fps)) as u32).unwrap();
            encode_ms.push(started.elapsed().as_secs_f64() * 1000.0);
            bytes.push(annexb.len());
            stream.extend_from_slice(annexb);
            frames.push(frame);
        }
        let path = measure_file(&format!("gpv-scroll-openh264-{name}.h264"));
        std::fs::write(&path, &stream).unwrap();
        let mut child = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv420p", "-"])
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("ffmpeg on PATH");
        let mut stdout = child.stdout.take().unwrap();
        // 나온 장만 풀린다 — n 번째로 풀린 장은 n 번째로 바이트가 있었던 입력이다.
        let produced: Vec<usize> = bytes.iter().enumerate().filter(|&(_, &b)| b > 0).map(|(index, _)| index).collect();
        let (mut decoded, mut psnr_of_output) = (vec![0u8; width * height * 3 / 2], Vec::new());
        loop {
            match stdout.read_exact(&mut decoded) {
                Ok(()) => {
                    let frame = frames[produced[psnr_of_output.len()]];
                    let reference: Vec<u8> = documents[usize::from(frame.cursor)].view(frame.top).iter().map(|&v| luma_of[usize::from(v)]).collect();
                    psnr_of_output.push(psnr_y(&decoded[..width * height], &reference));
                }
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(error) => panic!("reading ffmpeg's output: {error}"),
            }
        }
        assert!(child.wait().unwrap().success(), "ffmpeg could not decode {}", path.display());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(psnr_of_output.len(), produced.len(), "{name}: every encoded frame decodes");
        // 건너뛴 장의 화면 = 앞서 나온 장. 그 장이 보여 줘야 할 그림(이 장의 그림)과 견준다.
        let mut psnr = Vec::with_capacity(frames.len());
        let mut last_output = None;
        for (index, frame) in frames.iter().enumerate() {
            if bytes[index] > 0 {
                last_output = Some(produced.iter().position(|&p| p == index).unwrap());
            }
            let output = last_output.expect("the first frame is an IDR");
            // 나온 장의 PSNR 은 그 장의 그림 기준이다 — 건너뛴 장이 다른 그림이면 다시 잰다.
            let same_picture = |other: &OpenH264ScrollFrame| other.top == frame.top && other.cursor == frame.cursor;
            if same_picture(&frames[produced[output]]) {
                psnr.push(psnr_of_output[output]);
            } else {
                psnr.push(f64::NAN);
            }
        }
        OpenH264ScrollRun { frames, bytes, psnr, encode_ms }
    }

    /// 1초(fps 장) 창의 최대 출력 kbps — 보정 장이 상한을 넘겨 쓰는지 본다. 첫 장(IDR)은 뺀다.
    pub(crate) fn peak_one_second_kbps(bytes: &[usize], fps: usize) -> f64 {
        bytes[1..].windows(fps.min(bytes.len() - 1)).map(|window| window.iter().sum::<usize>()).max().unwrap_or(0) as f64 * 8.0 / 1000.0
    }

    fn print_openh264_scroll_table(label: &str, moving: usize, fps: usize, run: &OpenH264ScrollRun) {
        let moving_bytes = &run.bytes[1..moving];
        let moving_psnr: Vec<f64> = run.psnr[1..moving].iter().copied().filter(|p| !p.is_nan()).collect();
        let mut sorted: Vec<usize> = moving_bytes.iter().copied().filter(|&b| b > 0).collect();
        sorted.sort_unstable();
        let last = moving - 1;
        println!(
            "  {label}: moving {:.0} kbps, {} of {} skipped, frame bytes median {} max {}, PSNR(Y) avg {:.2} (of shown frames); IDR {} B; last moving {} B {:.2} dB; encode avg {:.1} ms; peak 1s window {:.0} kbps (moving) / {:.0} kbps (whole run)",
            moving_bytes.iter().sum::<usize>() as f64 * 8.0 / ((moving - 1) as f64 / fps as f64) / 1000.0,
            moving_bytes.iter().filter(|&&b| b == 0).count(),
            moving - 1,
            sorted.get(sorted.len() / 2).copied().unwrap_or(0),
            sorted.last().copied().unwrap_or(0),
            moving_psnr.iter().sum::<f64>() / moving_psnr.len().max(1) as f64,
            run.bytes[0],
            run.bytes[last],
            run.psnr[last],
            run.encode_ms[1..].iter().sum::<f64>() / (run.encode_ms.len() - 1) as f64,
            peak_one_second_kbps(&run.bytes[..moving], fps),
            peak_one_second_kbps(&run.bytes, fps),
        );
        // 움직임 마지막 장이 건너뛰어졌으면 그 화면은 앞 그림이다 — 정지 장의 기준은 "정지 그림을 처음 제대로 보인 장".
        let base = run.psnr[last..].iter().copied().find(|p| !p.is_nan()).unwrap_or(f64::NAN);
        let (mut cumulative, mut empty) = (0, 0);
        for offset in 1..=run.bytes.len() - moving {
            let index = moving + offset - 1;
            cumulative += run.bytes[index];
            empty += usize::from(run.bytes[index] == 0);
            if [1, 2, 4, 8, 16, 30, 45, 60, 90].contains(&offset) {
                println!("    still +{offset:<3} {:>6} B  cumulative {:>7} B  empty so far {empty:>3}  PSNR(Y) {:.2} dB ({:+.2})", run.bytes[index], cumulative, run.psnr[index], run.psnr[index] - base);
            }
        }
        println!("    still frame bytes: {:?}", &run.bytes[moving..]);
    }

    /// 소프트웨어 경로의 정지 직후 화질 보정 근거(video-13, 2026-12-09): 하드웨어 표 1 과 같은 글자 문서를 2초 스크롤한 뒤 같은 그림을
    /// 3초 더 넣는다. 사다리 단의 소프트웨어 값(단 0 30fps 8000k · 직결 boost 16000k, 단 1 30fps 4000k, 단 2 15fps 1500k) × 1080p · 1440p
    /// × 장마다 54 · 18px. 마지막에 다른 후보(정지 첫 장을 IDR 로)도 한 줄.
    /// `cargo test -p gpv-remote-agent --lib openh264_refines_a_scrolled_page -- --ignored --nocapture` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures how OpenH264 treats a repeated picture after a scroll — run by hand (needs ffmpeg)"]
    fn openh264_refines_a_scrolled_page() {
        for size in [(1920, 1080), (2560, 1440)] {
            let document = OpenH264ScrollDocument::new(size, size.1 + 2 * 30 * 3 * SCROLL_LINE_HEIGHT);
            for step in [3 * SCROLL_LINE_HEIGHT, SCROLL_LINE_HEIGHT] {
                println!("OpenH264 {}x{} · scroll {step} px per frame", size.0, size.1);
                for (fps, max_kbps) in [(30u32, 8_000u32), (30, 16_000), (30, 4_000), (15, 1_500)] {
                    let moving = 2 * fps as usize;
                    let total = moving + 3 * fps as usize;
                    let run = run_openh264_scroll(size, fps, max_kbps, [&document; 2], |done| (done.len() < total).then(|| OpenH264ScrollFrame::at(done.len().min(moving - 1) * step)), &format!("{fps}-{max_kbps}"));
                    print_openh264_scroll_table(&format!("{fps}fps cap {max_kbps}k"), moving, fps as usize, &run);
                }
                // 다른 후보: 정지 첫 장을 IDR 로 — 상한 안의 IDR 이 움직임 마지막 장보다 선명한가.
                let (fps, max_kbps) = (30u32, 8_000u32);
                let moving = 2 * fps as usize;
                let total = moving + 3 * fps as usize;
                let run = run_openh264_scroll(
                    size,
                    fps,
                    max_kbps,
                    [&document; 2],
                    |done| (done.len() < total).then(|| OpenH264ScrollFrame { force_intra: done.len() == moving, ..OpenH264ScrollFrame::at(done.len().min(moving - 1) * step) }),
                    "intra",
                );
                print_openh264_scroll_table(&format!("{fps}fps cap {max_kbps}k, still +1 forced IDR"), moving, fps as usize, &run);
            }
        }
    }

    /// 캡쳐 루프의 보정 규칙(`native_capture::OpenH264StillRefine`)을 이 인코더에 그대로 걸어 본다(하드웨어 §8 표 4 와 같은 순서): 스크롤
    /// 2초 → 규칙이 정한 보정 장 → 커서 켬 → 끔 → 켬, 사이마다 규칙대로. 루프는 원본(X11 · DXGI)에 묶여 통째로 돌리지 못해 규칙만 뗐다.
    /// `cargo test -p gpv-remote-agent --lib openh264_loop_refine_rule_on_a_scrolled_page -- --ignored --nocapture` (ffmpeg 이 PATH 에)
    #[test]
    #[ignore = "measures the software loop's refine rule on OpenH264 — run by hand (needs ffmpeg)"]
    fn openh264_loop_refine_rule_on_a_scrolled_page() {
        use crate::native_capture::OpenH264StillRefine;
        for size in [(1920, 1080), (2560, 1440)] {
            let document = OpenH264ScrollDocument::new(size, size.1 + 2 * 30 * 3 * SCROLL_LINE_HEIGHT);
            for step in [3 * SCROLL_LINE_HEIGHT, SCROLL_LINE_HEIGHT] {
                println!("OpenH264 {}x{} · scroll {step} px per frame · loop refine rule", size.0, size.1);
                for (fps, max_kbps) in [(30u32, 8_000u32), (30, 4_000), (15, 1_500)] {
                    let moving = 2 * fps as usize;
                    let still_top = (moving - 1) * step;
                    let cursor_document = document.with_cursor(still_top);
                    let mut refine = OpenH264StillRefine::new(fps, max_kbps);
                    // 커서 켬 → 끔 → 켬. 앞 장의 출력 크기를 규칙에 먹인 뒤 다음 장을 정한다.
                    let (mut blinks, mut last_kind) = (0usize, None::<OpenH264ScrollFrame>);
                    let run = run_openh264_scroll(
                        size,
                        fps,
                        max_kbps,
                        [&document, &cursor_document],
                        |done| {
                            if let (Some(kind), Some(&bytes)) = (last_kind, done.last()) {
                                if kind.refine {
                                    refine.on_refine_frame();
                                } else {
                                    refine.on_real_frame(bytes);
                                }
                            }
                            let frame = if done.len() < moving {
                                OpenH264ScrollFrame::at(done.len() * step)
                            } else if refine.wants_refine() {
                                OpenH264ScrollFrame { refine: true, ..last_kind.unwrap() }
                            } else if blinks < 3 {
                                blinks += 1;
                                OpenH264ScrollFrame { cursor: blinks % 2 == 1, ..OpenH264ScrollFrame::at(still_top) }
                            } else {
                                return None;
                            };
                            last_kind = Some(frame);
                            Some(frame)
                        },
                        &format!("rule-{fps}-{max_kbps}"),
                    );
                    print_openh264_rule_run(&format!("{fps}fps cap {max_kbps}k"), moving, fps as usize, &run);
                }
            }
        }
    }

    fn print_openh264_rule_run(label: &str, moving: usize, fps: usize, run: &OpenH264ScrollRun) {
        fn average(values: impl Iterator<Item = f64>) -> f64 {
            let (sum, count) = values.fold((0.0, 0usize), |(sum, count), value| (sum + value, count + 1));
            sum / count.max(1) as f64
        }
        let refine_ms = average(run.frames.iter().zip(&run.encode_ms).filter(|(frame, _)| frame.refine).map(|(_, &ms)| ms));
        let real_ms = average(run.frames.iter().zip(&run.encode_ms).skip(1).filter(|(frame, _)| !frame.refine).map(|(_, &ms)| ms));
        let after = &run.bytes[moving..];
        let window = fps.min(after.len()).max(1);
        let peak_after = after.windows(window).map(|w| w.iter().sum::<usize>()).max().unwrap_or(0) as f64 * 8.0 / 1000.0 * fps as f64 / window as f64;
        println!("  {label}: encode avg real {real_ms:.1} ms · refine {refine_ms:.1} ms; peak 1s window after the scroll {peak_after:.0} kbps");
        // 마디 = 실제 장 하나 + 그 뒤를 따른 보정 장. 스크롤 마디는 움직임 마지막 장부터.
        let reals: Vec<usize> = (moving - 1..run.frames.len()).filter(|&index| !run.frames[index].refine).collect();
        for (at, &real) in reals.iter().enumerate() {
            let end = reals.get(at + 1).copied().unwrap_or(run.frames.len());
            let what = if real == moving - 1 { "last scroll" } else if run.frames[real].cursor { "cursor on" } else { "cursor off" };
            let refines = end - real - 1;
            let cumulative: usize = run.bytes[real + 1..end].iter().sum();
            println!(
                "    {what:<11} {:>6} B {:>6.2} dB -> {refines} refine frames, {cumulative} B, then {:.2} dB",
                run.bytes[real],
                run.psnr[real],
                run.psnr[end - 1]
            );
        }
    }
}

#[cfg(test)]
mod build_speed_tests {
    use super::*;

    /// 1080p 전체 스크롤 한 장의 인코딩 시간(DOCS/remote-native-capture-design.md §8 — C 판 약 70ms, 어셈블리 판 약 15ms). 소스 빌드 시절에는
    /// NASM 이 실패하면 조용히 C 판이 됐다 — 지금은 Cisco 바이너리(어셈블리 판)를 로드하므로 이 PC 의 속도만 잰다:
    /// `cargo test -p gpv-remote-agent openh264_is_the_assembly_build -- --ignored --nocapture`. 다른 일로 바쁜 PC 에서는 느리게 나올 수 있다.
    #[test]
    #[ignore = "measures this machine's build of OpenH264 — run by hand"]
    fn openh264_is_the_assembly_build() {
        let (width, height) = (1920usize, 1080usize);
        let mut encoder = OpenH264ScreenEncoder::open(&crate::cisco_openh264_library_for_tests(), width as u32, height as u32, 30, 8_000).unwrap();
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
        assert!(p50 < std::time::Duration::from_millis(30), "p50 {p50:?} — OpenH264 encodes like a build without assembly");
    }
}
