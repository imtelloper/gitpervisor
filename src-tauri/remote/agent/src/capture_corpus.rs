//! 가짜 모드의 두 번째 캡쳐 원본 — 시험 무늬 대신 **장면 묶음의 장들**(무손실 BGR24 원시 파일)을 정해진 속도로 "화면"에 띄운다.
//! 원격 초당 장 수 벤치(`tests/bench/remote-fps.mjs`)가 실제 파이프라인(캡쳐 자식 → 도우미 → net → 뷰어 창의 디코드 → 그리기)을
//! 사용자 화면 없이 재려고 쓴다. 화면 · 입력을 건드리지 않는 것은 시험 무늬와 같다 — 파일을 읽을 뿐이다.
//!
//! 환경 변수(가짜 도우미에 앱 → net → 도우미 → 캡쳐 자식으로 그대로 물려간다):
//!   GPV_REMOTE_FAKE_CORPUS       장면 파일(BGR24, 머리 없음, 장이 이어 붙어 있다). 없으면 시험 무늬다.
//!   GPV_REMOTE_FAKE_CORPUS_SIZE  파일 한 장의 크기(기본 1920x1080).
//!   GPV_REMOTE_FAKE_CORPUS_FPS   장면의 장 속도(기본 30) — 화면이 1초에 몇 번 바뀌는가. 캡쳐가 더 자주 보면 그 사이는 "안 바뀜"이다.
//!   GPV_REMOTE_FAKE_CORPUS_TILE  2 면 2×2 로 붙여 네 배 크기(1080p → 4K). 칸마다 장 번호를 1/4 바퀴씩 어긋내 네 칸이 서로 다르다.
//!
//!   GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE  주 화면 gsc 실행의 프로필 강제(`fake_forced_screen_codec_profile`). 없으면 [화면] 단계가 정한
//!                                그대로, `screen` 이면 모든 단계를 gsc1 로, `video` · `large-block` 이면 뷰어가 gsc2 · gsc3 을 알렸을 때 선명 ·
//!                                부드럽게 · 느린 회선을 그 프로필로 연다(얼리지 않은 단계를 다시 재려고). 그 밖의 값은 없는 것과 같다. 장면 파일과 따로 쓴다.
//!
//!   GPV_REMOTE_FAKE_SLOW_LINK    느린 회선 단계의 모양을 바꿔 잰다 — `<폭>x<높이>:<기둥 하한>:<요청 창 보정>`(예: 1280x720:4:1). 없거나 못 읽으면 단계 그대로다.
//!   GPV_REMOTE_FAKE_COARSEST_QUALITY  화질 눈금 제어의 가장 거친 값(36 ~ 63). 없거나 못 읽으면 제품 값이다.
//!
//! 화면 크기(`GPV_REMOTE_FAKE_CAPTURE_SIZE`)는 벤치가 파일 크기 × TILE 로 맞춘다. 캡쳐 자식이 받은 `--size` 가 그보다 작으면
//! (H.264 소프트웨어 상자 · 품질 단) X11 · macOS 원본과 같은 CPU 축소를 거친다 — 그 시간은 grab 에 들어간다.

use std::fs::File;
use std::time::{Duration, Instant};

use crate::capture_frame_scale::BgraBoxScaler;
use crate::native_capture::{CaptureBgraSource, CAPTURE_EXIT_BAD_ARGS, CAPTURE_EXIT_SOURCE_OPEN_FAILED};
use gpv_remote_core::wire::RemoteScreenProfile;
use gpv_screen_codec::ScreenCodecProfile;

pub(crate) const FAKE_CORPUS_ENV: &str = "GPV_REMOTE_FAKE_CORPUS";
const FAKE_CORPUS_SIZE_ENV: &str = "GPV_REMOTE_FAKE_CORPUS_SIZE";
const FAKE_CORPUS_FPS_ENV: &str = "GPV_REMOTE_FAKE_CORPUS_FPS";
const FAKE_CORPUS_TILE_ENV: &str = "GPV_REMOTE_FAKE_CORPUS_TILE";
const FAKE_SCREEN_CODEC_PROFILE_ENV: &str = "GPV_REMOTE_FAKE_SCREEN_CODEC_PROFILE";

/// 측정용 프로필 강제 — `chosen` 은 진짜 길이 [화면] 단계로 고른 프로필(`capture_args::screen_codec_profile_for_step`)이다. `video` · `large-block` 도
/// 그 이름을 모르는 뷰어 · 글자 우선에는 열지 않는다. 이 모듈은 가짜 도우미 빌드에만 있다(`native_capture` 의 `the_real_capture_path_takes_its_profile_from_the_screen_step_alone`).
fn forced_screen_codec_profile(switch: Option<&str>, chosen: ScreenCodecProfile, profile: RemoteScreenProfile, viewer_accepts_video: bool, viewer_accepts_large_block: bool) -> ScreenCodecProfile {
    let video_step = matches!(profile, RemoteScreenProfile::VideoSharp | RemoteScreenProfile::VideoSmooth | RemoteScreenProfile::SlowLink);
    match switch {
        Some("screen") => ScreenCodecProfile::Screen,
        Some("video") if viewer_accepts_video && video_step => ScreenCodecProfile::Video,
        Some("large-block") if viewer_accepts_large_block && video_step => ScreenCodecProfile::LargeBlock,
        _ => chosen,
    }
}

pub(crate) fn fake_forced_screen_codec_profile(chosen: ScreenCodecProfile, profile: RemoteScreenProfile, viewer_accepts_video: bool, viewer_accepts_large_block: bool) -> ScreenCodecProfile {
    forced_screen_codec_profile(std::env::var(FAKE_SCREEN_CODEC_PROFILE_ENV).ok().as_deref(), chosen, profile, viewer_accepts_video, viewer_accepts_large_block)
}

/// `GPV_REMOTE_FAKE_SLOW_LINK` 의 뜻 — (화소 수 상한, 기둥 수 하한, 요청 창 보정).
fn slow_link_shape_from(text: &str) -> Option<(u64, usize, u32)> {
    let mut parts = text.split(':');
    let (width, height) = crate::native_capture::parse_size(parts.next()?)?;
    let shape = (u64::from(width) * u64::from(height), parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(shape)
}

pub(crate) fn fake_slow_link_shape() -> Option<(u64, usize, u32)> {
    slow_link_shape_from(&std::env::var("GPV_REMOTE_FAKE_SLOW_LINK").ok()?)
}

pub(crate) fn fake_coarsest_quality() -> Option<u8> {
    std::env::var("GPV_REMOTE_FAKE_COARSEST_QUALITY").ok()?.parse().ok().filter(|quality| (36..=63).contains(quality))
}

pub(crate) struct CorpusSource {
    file: File,
    /// 파일 한 장의 크기와 장 수.
    width: usize,
    height: usize,
    frames: u64,
    tile: usize,
    fps: f64,
    opened: Instant,
    /// 마지막으로 낸 눈금(열린 뒤 몇 번째 1/fps 인가) — 같은 눈금이면 화면이 안 바뀐 것이다.
    shown_tick: Option<u64>,
    bgr: Vec<u8>,
    /// 붙인 그림(폭 = width × tile) — 한 점 = B | G<<8 | R<<16 | A<<24(리틀 엔디언 바이트 순서 B G R A).
    picture: Vec<u32>,
    scaler: Option<(BgraBoxScaler, Vec<u32>)>,
}

fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buffer.len() {
            let read = file.seek_read(&mut buffer[done..], offset + done as u64)?;
            if read == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += read;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_exact_at(buffer, offset)
    }
}

impl CorpusSource {
    /// None = 장면을 청하지 않았다(시험 무늬로 간다). Err = 청했는데 못 연다 — 시험 무늬로 조용히 바꾸면 벤치가 엉뚱한 것을 잰다.
    pub(crate) fn from_env(out_width: u32, out_height: u32) -> Option<Result<Self, i32>> {
        let path = std::env::var_os(FAKE_CORPUS_ENV)?;
        let size = std::env::var(FAKE_CORPUS_SIZE_ENV).ok().map_or(Some((1920, 1080)), |text| crate::native_capture::parse_size(&text));
        let fps = std::env::var(FAKE_CORPUS_FPS_ENV).ok().map_or(Some(30.0), |text| text.trim().parse::<f64>().ok().filter(|fps| *fps > 0.0 && *fps <= 240.0));
        let tile = std::env::var(FAKE_CORPUS_TILE_ENV).ok().map_or(Some(1), |text| text.trim().parse::<usize>().ok().filter(|tile| matches!(tile, 1 | 2)));
        let (Some((width, height)), Some(fps), Some(tile)) = (size, fps, tile) else {
            agent_log!("capture: {FAKE_CORPUS_SIZE_ENV} / {FAKE_CORPUS_FPS_ENV} / {FAKE_CORPUS_TILE_ENV} are not WxH / 0..240 / 1|2");
            return Some(Err(CAPTURE_EXIT_BAD_ARGS));
        };
        Some(Self::open(std::path::Path::new(&path), (width as usize, height as usize), fps, tile, (out_width, out_height)))
    }

    fn open(path: &std::path::Path, (width, height): (usize, usize), fps: f64, tile: usize, (out_width, out_height): (u32, u32)) -> Result<Self, i32> {
        let file = File::open(path).map_err(|error| {
            agent_log!("capture: corpus {} could not be opened: {error}", path.display());
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        })?;
        let frame_bytes = (width * height * 3) as u64;
        let file_bytes = file.metadata().map_err(|error| {
            agent_log!("capture: corpus {} has no size: {error}", path.display());
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        })?.len();
        if frame_bytes == 0 || file_bytes == 0 || file_bytes % frame_bytes != 0 {
            agent_log!("capture: corpus {} is {file_bytes} B — not whole {width}x{height} BGR24 frames", path.display());
            return Err(CAPTURE_EXIT_BAD_ARGS);
        }
        let (picture_width, picture_height) = (width * tile, height * tile);
        // 확대는 하지 않는다 — 축소기는 줄이기 전용이고, 늘린 그림은 벤치가 잰다고 믿는 그림이 아니다
        if out_width as usize > picture_width || out_height as usize > picture_height {
            agent_log!("capture: --size {out_width}x{out_height} is larger than the corpus picture {picture_width}x{picture_height}");
            return Err(CAPTURE_EXIT_BAD_ARGS);
        }
        let scaler = ((out_width as usize, out_height as usize) != (picture_width, picture_height))
            .then(|| (BgraBoxScaler::new(picture_width as u32, picture_height as u32, out_width, out_height), vec![0u32; out_width as usize * out_height as usize]));
        agent_log!("capture: corpus {} — {} frames of {width}x{height} at {fps} fps, tile {tile}, out {out_width}x{out_height}", path.display(), file_bytes / frame_bytes);
        Ok(Self {
            file,
            width,
            height,
            frames: file_bytes / frame_bytes,
            tile,
            fps,
            opened: Instant::now(),
            shown_tick: None,
            bgr: vec![0; frame_bytes as usize],
            picture: vec![0; picture_width * picture_height],
            scaler,
        })
    }

    fn tick_at(&self, at: Instant) -> u64 {
        (at.saturating_duration_since(self.opened).as_secs_f64() * self.fps) as u64
    }

    fn tick_starts(&self, tick: u64) -> Instant {
        self.opened + Duration::from_secs_f64(tick as f64 / self.fps)
    }

    /// 눈금 `tick` 의 그림을 `picture` 에 그린다. 칸 q(왼쪽 위부터)는 장 번호를 q/4 바퀴 어긋낸 장이다.
    fn draw(&mut self, tick: u64) -> Result<(), i32> {
        let frame_bytes = self.bgr.len() as u64;
        let picture_width = self.width * self.tile;
        for quadrant in 0..self.tile * self.tile {
            let frame = (tick + quadrant as u64 * self.frames / 4) % self.frames;
            if let Err(error) = read_exact_at(&self.file, &mut self.bgr, frame * frame_bytes) {
                agent_log!("capture: corpus frame {frame} could not be read: {error}");
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
            let (left, top) = (quadrant % self.tile * self.width, quadrant / self.tile * self.height);
            for (row, bgr_row) in self.bgr.chunks_exact(self.width * 3).enumerate() {
                let start = (top + row) * picture_width + left;
                for (pixel, bgr) in self.picture[start..start + self.width].iter_mut().zip(bgr_row.chunks_exact(3)) {
                    *pixel = u32::from(bgr[0]) | u32::from(bgr[1]) << 8 | u32::from(bgr[2]) << 16 | 0xff00_0000;
                }
            }
        }
        self.shown_tick = Some(tick);
        Ok(())
    }

    fn frame_bytes(&mut self) -> &[u8] {
        let pixels: &[u32] = match &mut self.scaler {
            Some((scaler, scaled)) => {
                scaler.scale(&self.picture, scaled);
                scaled
            }
            None => &self.picture,
        };
        // SAFETY: u32 슬라이스를 같은 메모리의 바이트로 본다 — 정렬은 u8 이 더 느슨하고 길이는 정확히 네 배다(capture_macos.rs 와 같은 꼴).
        unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len() * 4) }
    }
}

// DXGI 처럼 군다: 지금 눈금이 이미 낸 것이면 다음 눈금이나 `wait_until` 중 이른 쪽까지 기다리고, 그때도 안 바뀌었으면 None.
impl CaptureBgraSource for CorpusSource {
    fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        let now = Instant::now();
        let mut tick = self.tick_at(now);
        if self.shown_tick == Some(tick) {
            let next = self.tick_starts(tick + 1);
            if next > wait_until {
                std::thread::sleep(wait_until.saturating_duration_since(now));
                return Ok(None);
            }
            std::thread::sleep(next.saturating_duration_since(now));
            tick += 1;
        }
        self.draw(tick)?;
        Ok(Some(self.frame_bytes()))
    }

    fn shown_picture_changed_at(&self) -> Option<Instant> {
        self.shown_tick.map(|tick| self.tick_starts(tick))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slow_link_switch_reads_a_size_columns_and_window_or_nothing() {
        assert_eq!(slow_link_shape_from("1280x720:4:1"), Some((921_600, 4, 1)));
        for broken in ["", "1280x720", "1280x720:4", "1280x720:4:1:0", "x720:4:1", "1280x720:four:1"] {
            assert_eq!(slow_link_shape_from(broken), None, "{broken:?}");
        }
    }

    #[test]
    fn the_switch_forces_a_profile_and_otherwise_keeps_the_steps_choice() {
        use RemoteScreenProfile as P;
        use ScreenCodecProfile::{LargeBlock, Screen, Video};
        let steps = [P::TextFirst, P::VideoSharp, P::VideoSmooth, P::SlowLink, P::Unknown];
        for profile in steps {
            for (video, large_block) in [(false, false), (true, false), (true, true)] {
                let chosen = crate::capture_args::screen_codec_profile_for_step(profile, video, large_block);
                let forced = |switch| forced_screen_codec_profile(switch, chosen, profile, video, large_block);
                // 없거나 모르는 값이면 단계가 고른 그대로
                for switch in [None, Some(""), Some("Video"), Some("video "), Some("gsc2")] {
                    assert_eq!(forced(switch), chosen, "{profile:?} {video} {large_block} {switch:?}");
                }
                assert_eq!(forced(Some("screen")), Screen, "{profile:?} {video} {large_block}");
                let video_step = profile != P::TextFirst && profile != P::Unknown;
                for (switch, announced, name) in [("video", video, Video), ("large-block", large_block, LargeBlock)] {
                    let want = if announced && video_step { name } else { chosen };
                    assert_eq!(forced(Some(switch)), want, "{profile:?} {video} {large_block}: a viewer that did not announce {name:?} never gets it");
                }
            }
        }
    }

    fn corpus_file(width: usize, height: usize, frames: usize) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("gpv-corpus-test-{}-{width}x{height}x{frames}.bgr", std::process::id()));
        // 장 i 의 모든 점 = (B, G, R) = (i, 2i, 3i)
        let bytes: Vec<u8> = (0..frames).flat_map(|i| std::iter::repeat([i as u8, (2 * i) as u8, (3 * i) as u8]).take(width * height).flatten()).collect();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn the_corpus_steps_at_its_own_fps_and_reports_no_change_in_between() {
        let path = corpus_file(16, 8, 4);
        let mut source = CorpusSource::open(&path, (16, 8), 20.0, 1, (16, 8)).unwrap();
        let first = source.next_frame(Instant::now()).unwrap().unwrap()[..4].to_vec();
        assert_eq!(first, [0, 0, 0, 255]);
        // 같은 눈금(50ms) 안에서 곧바로 다시 보면 안 바뀌었다
        assert!(source.next_frame(Instant::now()).unwrap().is_none());
        // 다음 눈금까지 기다려 주면 다음 장이다
        let second = source.next_frame(Instant::now() + Duration::from_millis(200)).unwrap().unwrap()[..4].to_vec();
        assert_eq!(second, [1, 2, 3, 255]);
        // 바뀐 때는 기다리기 시작한 때가 아니라 두 번째 눈금의 시작(열린 뒤 50ms)이다 — 벤치는 지연을 여기서 잰다
        assert_eq!(source.shown_picture_changed_at(), Some(source.opened + Duration::from_millis(50)));
        // 1초 = 20 눈금 = 다섯 바퀴 — 장 번호는 파일 길이로 돈다
        let started = Instant::now();
        let mut new_frames = 0;
        while started.elapsed() < Duration::from_secs(1) {
            if source.next_frame(Instant::now() + Duration::from_millis(5)).unwrap().is_some() {
                new_frames += 1;
            }
        }
        assert!((18..=21).contains(&new_frames), "{new_frames} new frames in one second at 20 fps");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_tiled_corpus_shows_four_different_frames_and_shrinks_to_the_requested_size() {
        let path = corpus_file(64, 32, 8);
        let mut source = CorpusSource::open(&path, (64, 32), 30.0, 2, (128, 64)).unwrap();
        let picture = source.next_frame(Instant::now()).unwrap().unwrap().to_vec();
        let at = |x: usize, y: usize| picture[(y * 128 + x) * 4];
        // 칸 q 는 장 q × 8/4 = 0, 2, 4, 6
        assert_eq!([at(0, 0), at(64, 0), at(0, 32), at(64, 32)], [0, 2, 4, 6]);
        let mut half = CorpusSource::open(&path, (64, 32), 30.0, 2, (64, 32)).unwrap();
        assert_eq!(half.next_frame(Instant::now()).unwrap().unwrap().len(), 64 * 32 * 4);
        assert!(CorpusSource::open(&path, (64, 32), 30.0, 1, (128, 64)).is_err(), "enlarging is refused");
        std::fs::remove_file(path).unwrap();
    }
}
