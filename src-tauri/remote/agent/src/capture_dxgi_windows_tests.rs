use super::*;

// ───────────── 읽기 쪽(DxgiFrameReader)을 합성 텍스처로: GPU 변화 지도 길 == 지금 길 ─────────────
// 창을 띄우지 않고 화면을 복제하지 않는다 — 어댑터마다 D3D11 장치만 만들고 `composed` 자리에 합성 텍스처를 올린다.

use crate::capture_dxgi_change_map::tests::{fill_rect, percentiles, rgb_equal, wait_for_idle_gpu, XorShift};
use crate::capture_dxgi_change_map::CHANGE_MAP_REST_FRAMES;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL};
use windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_FLAG;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, DXGI_ERROR_NOT_FOUND};

struct ReaderTestDevice {
    name: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    has_video_processor: bool,
}

/// 실제 열기와 같게: 비디오 지원 장치를 먼저 청하고, 안 되면 그 플래그 없이(비디오 프로세서 없음 — CPU 축소 갈래).
fn reader_test_device(name: String, adapter: Option<&IDXGIAdapter>) -> Option<ReaderTestDevice> {
    let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_WARP };
    let levels: [D3D_FEATURE_LEVEL; 2] = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let create = |flags: D3D11_CREATE_DEVICE_FLAG| {
        let (mut device, mut context) = (None, None);
        unsafe { D3D11CreateDevice(adapter, driver, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)) }.ok()?;
        Some((device?, context?))
    };
    if let Some((device, context)) = create(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
        return Some(ReaderTestDevice { name, device, context, has_video_processor: true });
    }
    let (device, context) = create(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
    Some(ReaderTestDevice { name, device, context, has_video_processor: false })
}

/// 이 PC 의 어댑터 전부 + WARP.
fn reader_test_devices() -> Vec<ReaderTestDevice> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.expect("CreateDXGIFactory1");
    let mut devices = Vec::new();
    for index in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => panic!("EnumAdapters1({index}): {error}"),
        };
        let description = unsafe { adapter.GetDesc1() }.expect("GetDesc1");
        let name = format!("adapter {index} ({:04x}:{:04x})", description.VendorId, description.DeviceId);
        match reader_test_device(name.clone(), Some(&adapter.cast().expect("IDXGIAdapter"))) {
            Some(device) => devices.push(device),
            None => eprintln!("{name}: no Direct3D 11 device - skipped"),
        }
    }
    devices.push(reader_test_device("WARP".to_string(), None).expect("a WARP device"));
    devices
}

/// 한 장: 이 그림을 올리고, `read` 면 원본이 읽는다(false = DXGI 갱신이 와도 루프가 안 읽은 장 — 변화가 다음 읽기에 쌓인다),
/// `reset` 이면 읽기 전에 초기화를 청한다.
struct ReaderTestStep {
    frame: Vec<u32>,
    read: bool,
    reset: bool,
}

/// 타자 · 커서 이동 · 정지 · 흩어진 점 · 건너뛴 장 · 초기화 · 스크롤 · 화면 전체 변화 연속(셰이더를 쉬고 다시 보는 데까지) · 그 뒤 작은 변화로 돌아오기.
fn reader_test_steps((width, height): (u32, u32), seed: u64) -> Vec<ReaderTestStep> {
    let (width, height) = (width as usize, height as usize);
    let mut random = XorShift(seed);
    let mut frame: Vec<u32> = (0..width * height).map(|_| random.next() as u32).collect();
    let mut steps = vec![ReaderTestStep { frame: frame.clone(), read: true, reset: false }];
    let mut push = |frame: &[u32], read: bool, reset: bool| steps.push(ReaderTestStep { frame: frame.to_vec(), read, reset });
    // 타자: 한 줄에 글자 크기 사각형을 이어 찍는다
    for index in 0..20 {
        fill_rect(&mut frame, width, (40 + index * 7, 300, 6, 10), 0x0010_1010 * (index as u32 % 15));
        push(&frame, true, false);
    }
    // 커서: 옛 자리를 되돌리고 새 자리에 그린다
    let under = frame.clone();
    for index in 0..10 {
        if index > 0 {
            let (x, y) = (200 + (index - 1) * 13, 400 + (index - 1) * 5);
            for row in y..y + 16 {
                frame[row * width + x..row * width + x + 16].copy_from_slice(&under[row * width + x..row * width + x + 16]);
            }
        }
        fill_rect(&mut frame, width, (200 + index * 13, 400 + index * 5, 16, 16), 0x00FF_FFFF);
        push(&frame, true, false);
    }
    // 정지: 갱신은 왔는데 화소가 같다
    for _ in 0..5 {
        push(&frame, true, false);
    }
    // 흩어진 작은 변화: 여러 타일 줄에 띠가 여럿 생긴다
    for _ in 0..5 {
        for _ in 0..8 {
            let at = random.below(width * height);
            frame[at] ^= 0x0040_2010;
        }
        push(&frame, true, false);
    }
    // 건너뛴 장: 셋 중 하나만 읽는다
    for index in 0..9 {
        fill_rect(&mut frame, width, (random.below(width - 50), random.below(height - 50), 50, 50), random.next() as u32);
        push(&frame, index % 3 == 2, false);
    }
    // 초기화: 그대로인 화면, 그리고 바뀐 화면
    push(&frame, true, true);
    let before_reset = frame.clone();
    fill_rect(&mut frame, width, (width - 33, height - 21, 33, 21), 0x0055_AA55);
    push(&frame, true, true);
    // 초기화 장에서 바뀐 곳을 그 전 값으로 되돌린다 — 초기화 장에서도 셰이더가 앞 장을 맞췄어야 지도에 잡힌다
    frame.clone_from(&before_reset);
    push(&frame, true, false);
    // 스크롤: 24줄 올리고 아래를 새로 채운다(화면 전체가 바뀌는 장이라 셋째부터 셰이더를 쉰다 — 그래서 작은 변화 장면들 뒤에 둔다)
    for _ in 0..10 {
        frame.copy_within(24 * width.., 0);
        for pixel in &mut frame[(height - 24) * width..] {
            *pixel = random.next() as u32;
        }
        push(&frame, true, false);
    }
    // 화면 전체 변화 연속(동영상 꼴) — 셋 뒤 셰이더를 쉬고, 쉬는 장 수 뒤 다시 본다(다시 보는 장 · 그다음 견주는 장도 큰 변화라 다시 쉰다)
    for _ in 0..CHANGE_MAP_REST_FRAMES as usize + 15 {
        frame.iter_mut().for_each(|pixel| *pixel = random.next() as u32);
        push(&frame, true, false);
    }
    // 작은 변화로 돌아온다 — 다시 보는 장 둘(낡은 앞 장 대비 한 번, 그 뒤 한 번)을 지나 견주기로 돌아갈 만큼
    for index in 0..80 {
        fill_rect(&mut frame, width, (40 + (index % 60) * 7, 600.min(height - 10), 6, 10), random.next() as u32);
        push(&frame, true, false);
    }
    steps
}

fn bgra_words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|bgra| u32::from_le_bytes([bgra[0], bgra[1], bgra[2], bgra[3]])).collect()
}

/// 문 G1 의 원본 쪽: 같은 합성 화면 열을 GPU 변화 지도 길과 지금 길의 실제 읽기 코드(DxgiFrameReader)에 넣어, 돌려주는 화면 버퍼가 장마다
/// rgb 까지 같다(알파는 화면 코덱이 버리고, GPU 길은 알파만 바뀐 화소를 다시 읽지 않는다). 크기 그대로 · 비디오 프로세서 축소 · CPU 축소
/// 갈래, 이 PC 의 어댑터 전부 + WARP(실제 길에서는 꺼지지만 여기서는 판정을 건너뛰고 켠다).
#[test]
fn the_change_map_reader_returns_the_same_screen_as_whole_reads() {
    for device in reader_test_devices() {
        for (surface, output) in [((1920, 1080), (1920, 1080)), ((1366, 768), (1366, 768)), ((1920, 1080), (1280, 720))] {
            let label = format!("{} {surface:?} -> {output:?}", device.name);
            let (mut gpu, opened) = open_test_reader(&device, surface, output, true);
            assert_eq!(opened, Ok(()), "{label}: the GPU path did not open");
            let (mut whole, _) = open_test_reader(&device, surface, output, false);
            assert!(whole.change_map.is_none());
            let scaled_on_gpu = matches!(gpu.scaler, DxgiBgraScaler::Gpu(..));
            let staging_pixels = (gpu.staging_size.0 * gpu.staging_size.1) as usize;
            let oracle_staging = create_dxgi_texture(&device.device, gpu.staging_size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, D3D11_BIND_FLAG(0), true).expect("oracle staging");
            let mut oracle = vec![0u32; staging_pixels];
            let mut rested = false;
            let (mut previous, mut mapped) = (vec![0u32; (output.0 * output.1) as usize], 0);
            let steps = reader_test_steps(surface, u64::from(surface.0) << 16 | u64::from(output.1));
            for (index, step) in steps.iter().enumerate() {
                for reader in [&gpu, &whole] {
                    unsafe { device.context.UpdateSubresource(&reader.composed, 0, None, step.frame.as_ptr().cast(), surface.0 * 4, 0) };
                }
                if !step.read {
                    continue;
                }
                if step.reset {
                    gpu.change_map.as_mut().expect("the GPU path stays on").read_whole_next();
                }
                let from_gpu = bgra_words(gpu.read().unwrap_or_else(|code| panic!("{label}: step {index}: read failed ({code})")));
                let from_whole = bgra_words(whole.read().unwrap_or_else(|code| panic!("{label}: step {index}: whole read failed ({code})")));
                assert!(gpu.change_map.is_some(), "{label}: step {index}: the GPU path fell back");
                rested |= gpu.change_map.as_ref().is_some_and(|map| !map.is_comparing());
                // 같은 텍스처를 지금 길로 다시 읽은 값 — GPU 길이 받은 화소의 기준이다(비디오 프로세서의 출력이 장치마다 달라도 같은 텍스처다)
                let current = match &gpu.scaler {
                    DxgiBgraScaler::Gpu(_, scaled, _) => scaled,
                    DxgiBgraScaler::None | DxgiBgraScaler::Cpu(..) => &gpu.composed,
                };
                unsafe {
                    device.context.CopyResource(&oracle_staging, current);
                    read_staging_boxes(&device.context, &oracle_staging, &[dxgi_whole_box(gpu.staging_size)], dxgi_pixel_bytes_mut(&mut oracle), gpu.staging_size.0 as usize * 4).expect("oracle read");
                }
                assert!(rgb_equal(&gpu.staged, &oracle), "{label}: step {index}: the mirror differs from a whole read of the same texture");
                assert!(rgb_equal(&from_gpu, &from_whole), "{label}: step {index}: the GPU path returned a different screen than the whole-read path");
                // 원본이 루프에 주는 지도 = 직전에 돌려준 장 대비 이 장의 화소 비교(인코더가 건너뛰는 근거)
                if let Some(changed) = gpu.changed_blocks() {
                    assert_eq!(changed, crate::capture_dxgi_change_map::dxgi_change_map_between(&previous, &from_gpu, output), "{label}: step {index}: the map handed to the loop");
                    mapped += 1;
                }
                previous.clone_from(&from_gpu);
                if !scaled_on_gpu && surface == output {
                    assert!(rgb_equal(&from_gpu, &step.frame), "{label}: step {index}: the returned screen is not the uploaded one");
                }
            }
            assert!(rested, "{label}: the large changes never rested the shader");
            assert!(scaled_on_gpu || surface == output || mapped == 0, "{label}: the CPU scaler handed a map in surface blocks");
            assert!(mapped >= 50 || !(scaled_on_gpu || surface == output), "{label}: only {mapped} maps were handed to the loop");
            assert!(gpu.change_map.as_ref().is_some_and(|map| map.is_comparing()), "{label}: the GPU path did not come back to comparing after the large changes");
            eprintln!("{label}: {} steps equal (video processor: {scaled_on_gpu})", steps.len());
        }
    }
}

/// 합성 `composed` 텍스처(크기 `surface`) 위에 실제 읽기 코드를 연다.
fn open_test_reader(device: &ReaderTestDevice, surface: (u32, u32), output: (u32, u32), want_change_map: bool) -> (DxgiFrameReader, Result<(), String>) {
    let composed = create_dxgi_texture(&device.device, surface, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, false).expect("composed texture");
    let picture = DxgiComposedTexture { device: device.device.clone(), context: device.context.clone(), texture: composed, surface, rotation: DxgiSurfaceRotation::Identity, has_video_processor: device.has_video_processor };
    DxgiFrameReader::open(picture, output, 30, want_change_map).unwrap_or_else(|code| panic!("{}: opening the reader failed ({code})", device.name))
}

/// 캡쳐 루프의 한 화면 길: 읽기 코드 → 루프가 모은 지도 → 넘기는 함수(`encode_latest_picture`) → 인코더.
struct EncodeTestPath {
    reader: DxgiFrameReader,
    encoder: gpv_screen_codec::ScreenEncoder,
    rate: crate::screen_rate_control::ScreenRateControl,
    changes: crate::screen_codec_capture::ScreenChangesSinceHanded,
    out: Vec<u8>,
    /// 가장 최근에 읽은 장
    latest: Vec<u8>,
    /// 첫 화면 띠: (잡은 그림, 다음 띠)
    strips: Option<(Vec<u8>, usize)>,
    uses_map: bool,
}

/// 루프가 한 장에 하는 일.
#[derive(Clone, Copy, Debug)]
enum EncodeTestAction {
    /// 실행의 첫 장 — 띠로 나눠 첫 띠를 낸다.
    FirstStrip,
    /// 띠 도중: 읽은 장은 들고만 있고 잡아 둔 그림의 다음 띠를 낸다.
    NextStrip,
    /// 읽은 장을 들고만 있다(몫 없음).
    Hold,
    /// 가장 최근에 읽은 장을 화면 전체로 넘긴다.
    Hand { reset: bool },
    /// 장 상한을 넘어 마지막 그림을 초기화 장으로 다시 낸다.
    ReencodeAsReset,
}

impl EncodeTestPath {
    /// `want_change_map` = 읽기 코드가 GPU 길을 연다, `uses_map` = 루프가 원본의 지도를 받는다(false = 늘 "모름" — 인코더가 다 견준다).
    fn open(device: &ReaderTestDevice, size: (u32, u32), columns: usize, threads: usize, profile: gpv_screen_codec::ScreenCodecProfile, want_change_map: bool, uses_map: bool) -> Self {
        let (reader, opened) = open_test_reader(device, size, size, want_change_map);
        assert!(!want_change_map || opened.is_ok(), "{}: the GPU path did not open: {opened:?}", device.name);
        Self {
            reader,
            encoder: gpv_screen_codec::ScreenEncoder::new_with_profile(size.0, size.1, threads, columns, profile).expect("encoder"),
            rate: crate::screen_rate_control::ScreenRateControl::new(Instant::now()),
            changes: Default::default(),
            out: Vec::new(),
            latest: Vec::new(),
            strips: None,
            uses_map,
        }
    }

    fn read(&mut self, label: &str) {
        let read = self.reader.read().unwrap_or_else(|code| panic!("{label}: read failed ({code})"));
        self.latest.clear();
        self.latest.extend_from_slice(read);
        self.changes.note(if self.uses_map { self.reader.changed_blocks() } else { None });
    }

    /// 몫이 있는 장의 루프 그대로: 읽고, 원본이 빌려준 슬라이스를 복사하지 않고 화면 전체로 넘긴다(`read` + `act` 는 `latest` 로 한 장을
    /// 통째로 복사한다 — 4K 33MB 라 시간 탐침에 넣으면 두 길에 같은 시간이 얹힌다).
    fn read_and_hand(&mut self, label: &str, quality: u8) -> gpv_screen_codec::EncodedScreenFrame {
        let size = (self.reader.staging_size.0, self.reader.staging_size.1);
        self.reader.read().unwrap_or_else(|code| panic!("{label}: read failed ({code})"));
        self.changes.note(if self.uses_map { self.reader.changed_blocks() } else { None });
        let bgra = self.reader.pixels();
        crate::screen_codec_capture::encode_latest_picture(&mut self.encoder, &mut self.rate, &mut self.out, quality, Instant::now(), bgra, size, size.1, false, &mut self.changes).expect("encode").0
    }

    fn act(&mut self, action: EncodeTestAction, quality: u8, strip_rows: &[u32]) -> Option<gpv_screen_codec::EncodedScreenFrame> {
        use crate::screen_codec_capture::encode_latest_picture;
        let size = (self.reader.staging_size.0, self.reader.staging_size.1);
        let now = Instant::now();
        let kind = match action {
            EncodeTestAction::Hold => return None,
            EncodeTestAction::FirstStrip => {
                self.strips = Some((self.latest.clone(), 1));
                encode_latest_picture(&mut self.encoder, &mut self.rate, &mut self.out, quality, now, &self.latest, size, strip_rows[0], false, &mut self.changes)
            }
            EncodeTestAction::NextStrip => {
                let (picture, next) = self.strips.as_mut().expect("strips in progress");
                let rows = strip_rows[*next];
                *next += 1;
                self.encoder.set_quality(quality);
                let kind = self.encoder.encode_bgra_rows(&picture[..(size.0 * rows * 4) as usize], rows, &mut self.out).expect("strip");
                Ok((kind, quality))
            }
            EncodeTestAction::Hand { reset } => {
                self.strips = None;
                encode_latest_picture(&mut self.encoder, &mut self.rate, &mut self.out, quality, now, &self.latest, size, size.1, reset, &mut self.changes)
            }
            EncodeTestAction::ReencodeAsReset => {
                self.encoder.set_quality(quality);
                Ok((self.encoder.encode_last_picture_as_reset(&mut self.out), quality))
            }
        };
        Some(kind.expect("encode").0)
    }
}

/// 문 G1 의 도우미 끝에서 끝: 같은 합성 화면 열을 GPU 변화 지도 길(원본의 지도를 모아 인코더를 건너뛰거나 지도를 넘김)과 지금 길(통째 읽기 ·
/// 늘 전부 견줌)의 실제 읽기 코드 → 루프의 넘기는 함수 → 인코더에 넣어 장마다 비트열이 바이트까지 같다. 첫 화면 띠 · 읽었지만 넘기지 않은 장 ·
/// 초기화 · 상한 초과 재부호화를 섞는다. 이 PC 의 어댑터 전부 + WARP(실제 길에서는 꺼지지만 판정을 건너뛰고 켠다). 1440p 기둥 넷은 첫 어댑터와
/// WARP 에서만 — 어댑터마다 다른 것은 읽기 코드뿐이고 시험 시간은 인코드가 거의 전부다.
#[test]
fn the_change_map_path_and_the_whole_read_path_encode_to_the_same_bytes() {
    use gpv_screen_codec::ScreenCodecProfile;
    let devices = reader_test_devices();
    let last = devices.len() - 1;
    for (device_index, device) in devices.iter().enumerate() {
        for (size, columns, threads, profile) in [((1920u32, 1080u32), 1usize, 8usize, ScreenCodecProfile::Screen), ((1366, 768), 2, 3, ScreenCodecProfile::Video), ((2560, 1440), 4, 8, ScreenCodecProfile::Screen)] {
            if columns == 4 && device_index != 0 && device_index != last {
                continue;
            }
            let label = format!("{} {size:?} {columns} columns {threads} threads {profile:?}", device.name);
            let path = |uses_map: bool| EncodeTestPath::open(device, size, columns, threads, profile, uses_map, uses_map);
            let (mut gpu, mut whole) = (path(true), path(false));
            assert!(gpu.reader.change_map.is_some() && whole.reader.change_map.is_none(), "{label}");
            let strip_rows = crate::screen_codec_capture::first_screen_strip_rows(size.1);
            let (mut handed, mut maps, mut large) = (0, 0, 0usize);
            let steps = reader_test_steps(size, u64::from(size.0) << 16 | u64::from(size.1));
            for (index, step) in steps.iter().enumerate() {
                // 화면 대부분이 바뀐 장(스크롤 · 동영상 꼴)은 여덟에 하나만 넘긴다 — 무작위 화소의 부호화가 시험 시간의 거의 전부라서다. 나머지는
                // 읽고 들고만 있어(몫 없음) 루프가 지도를 모은다.
                let mostly_changed = index > 0 && step.frame.iter().zip(&steps[index - 1].frame).filter(|(a, b)| a != b).count() * 2 > step.frame.len();
                large += usize::from(mostly_changed);
                for path in [&gpu, &whole] {
                    unsafe { device.context.UpdateSubresource(&path.reader.composed, 0, None, step.frame.as_ptr().cast(), size.0 * 4, 0) };
                }
                if !step.read {
                    continue;
                }
                if step.reset {
                    gpu.reader.change_map.as_mut().expect("the GPU path stays on").read_whole_next();
                }
                let step_label = format!("{label}: step {index}");
                gpu.read(&step_label);
                whole.read(&step_label);
                maps += usize::from(gpu.reader.changed_blocks().is_some());
                let strips_left = gpu.strips.as_ref().is_some_and(|(_, next)| *next < strip_rows.len());
                let action = if index == 0 && strip_rows.len() > 1 {
                    EncodeTestAction::FirstStrip
                } else if step.reset {
                    EncodeTestAction::Hand { reset: true }
                } else if strips_left {
                    EncodeTestAction::NextStrip
                } else if index % 5 == 3 || mostly_changed && large % 8 != 0 {
                    EncodeTestAction::Hold
                } else {
                    EncodeTestAction::Hand { reset: false }
                };
                let quality = if mostly_changed { 48 } else { [0u8, 24, 40][index % 3] };
                let mut actions = vec![action];
                if matches!(action, EncodeTestAction::Hand { reset: false }) && index % 37 == 0 {
                    actions.push(EncodeTestAction::ReencodeAsReset);
                }
                for action in actions {
                    let (from_gpu, from_whole) = (gpu.act(action, quality, &strip_rows), whole.act(action, quality, &strip_rows));
                    assert_eq!(from_gpu, from_whole, "{step_label}: {action:?}");
                    assert!(gpu.out == whole.out, "{step_label}: {action:?}: the frames differ ({} vs {} bytes)", gpu.out.len(), whole.out.len());
                    handed += usize::from(from_gpu.is_some());
                }
            }
            assert!(maps >= 50, "{label}: only {maps} maps reached the loop");
            eprintln!("{label}: {handed} frames equal, {maps} maps");
        }
    }
}

/// 시스템 전체 CPU 부하(%) — 두 시각 사이. 시간 탐침의 값이 부하 있는 PC 값인지 같이 적는다.
struct CpuLoadMeter((u64, u64));

impl CpuLoadMeter {
    fn times() -> (u64, u64) {
        use windows_sys::Win32::Foundation::FILETIME;
        let (mut idle, mut kernel, mut user) = (FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
        let ok = unsafe { windows_sys::Win32::System::Threading::GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        assert_ne!(ok, 0, "GetSystemTimes failed");
        let value = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        // 커널 시간에 유휴 시간이 들어 있다
        (value(idle), value(kernel) + value(user))
    }

    fn start() -> Self {
        Self(Self::times())
    }

    fn percent(&self) -> u64 {
        let (idle, total) = Self::times();
        let (idle, total) = (idle - self.0 .0, total - self.0 .1);
        if total == 0 {
            0
        } else {
            100 - idle * 100 / total
        }
    }
}

/// 시간 탐침(문 G2 · G3 — 값은 참고만, 판정은 조용한 PC 에서): "원본 받기 + 인코드"(compose 의 화면 전체 GPU 복사 흉내 + 읽기 코드 + 루프의
/// 넘기는 함수 + 인코더)의 p50 · p90 을 세 칸으로 — 지금 길(통째 읽기 · 전부 견줌) / 캡쳐 쪽만(GPU 길로 읽고 인코더는 전부 견줌) / 마스크까지
/// (GPU 길 + 바뀐 블록 없으면 건너뛰고 있으면 지도를 넘김). 하드웨어 어댑터마다(켜지 않는 벤더도 잰다 — 다시 판정할 때의 근거다), 4K 블록 하나 · 타일 1% · 화면 전체
/// 변화 연속(동영상 꼴), 1080p 화면 전체 변화 연속. 기둥 · 스레드는 이 PC 에서 캡쳐 자식이 고르는 값, 눈금은 화질 제어의 처음 값(화면 전체
/// 변화는 40). 줄 끝에 CPU 부하. 루프의 몫이 있는 장처럼 읽은 슬라이스를 그대로 넘긴다(`read_and_hand`) — 재는 구간에 탐침 자신의 화면 전체 복사가 없다.
/// 세 칸은 한 장면 안에서 열 회차씩 번갈아 돌아, 줄 끝의 CPU 부하는 장면 하나에 하나다.
///   cargo test -p gpv-remote-agent --lib --offline change_map_capture_and_encode_timing_probe -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "timing probe, run by hand with --ignored --nocapture"]
fn change_map_capture_and_encode_timing_probe() {
    let first_quality = crate::screen_rate_control::ScreenRateControl::new(Instant::now()).quality();
    for device in reader_test_devices() {
        let description = {
            let adapter: IDXGIAdapter1 = unsafe { device.device.cast::<IDXGIDevice>().and_then(|dxgi| dxgi.GetAdapter()) }.and_then(|adapter| adapter.cast()).expect("adapter");
            unsafe { adapter.GetDesc1() }.expect("GetDesc1")
        };
        if crate::capture_dxgi_change_map::dxgi_adapter_is_software(description.VendorId, description.Flags) {
            continue;
        }
        for (size, scenes) in [((3840u32, 2160u32), &["one 8x8 block", "1% tiles", "whole screen every frame"][..]), ((1920, 1080), &["whole screen every frame"][..])] {
            let pixels = (size.0 * size.1) as usize;
            let columns = gpv_screen_codec::screen_codec_columns(size.0, size.1);
            let threads = crate::screen_codec_capture::screen_codec_threads(crate::host_cpus::HostCpus::of_this_host(), columns, 1);
            let mut random = XorShift(u64::from(size.0) ^ 0xe0);
            let texture_from = |frame: &[u32]| {
                let texture = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_FLAG(0), false).expect("source texture");
                unsafe { device.context.UpdateSubresource(&texture, 0, None, frame.as_ptr().cast(), size.0 * 4, 0) };
                texture
            };
            // 글자 화면에 가깝게: 단색 바탕에 흩어진 글자 크기 사각형
            let mut base = vec![0xFFF8_F6F4u32; pixels];
            for _ in 0..pixels / 400 {
                let (x, y) = (random.below(size.0 as usize - 8), random.below(size.1 as usize - 12));
                fill_rect(&mut base, size.0 as usize, (x, y, 6, 10), 0xFF20_3040);
            }
            for &scene in scenes {
                // 한 칸만 장 수를 늘려 다시 잴 때 쓴다 — 화면 전체 칸은 장 60 으로는 3% 를 가르지 못한다
                let label = format!("{}x{} {scene}", size.0, size.1);
                if std::env::var("GPV_CHANGE_MAP_PROBE_ONLY").is_ok_and(|only| !only.split(',').any(|part| label.contains(part.trim()))) {
                    continue;
                }
                let quality = if scene.starts_with("whole") { 40 } else { first_quality };
                let (even, odd, rounds) = match scene {
                    "one 8x8 block" => {
                        let mut changed = base.clone();
                        fill_rect(&mut changed, size.0 as usize, (800, 600, 8, 8), 0x0012_3456);
                        (texture_from(&base), texture_from(&changed), 200)
                    }
                    "1% tiles" => {
                        let mut changed = base.clone();
                        let (tiles_wide, tiles_high) = (size.0.div_ceil(64) as usize, size.1.div_ceil(64) as usize);
                        for _ in 0..(tiles_wide * tiles_high).div_ceil(100) {
                            let tile = random.below(tiles_wide * tiles_high);
                            let (x, y) = ((tile % tiles_wide) * 64, (tile / tiles_wide) * 64);
                            fill_rect(&mut changed, size.0 as usize, (x, y, 64.min(size.0 as usize - x), 64.min(size.1 as usize - y)), random.next() as u32);
                        }
                        (texture_from(&base), texture_from(&changed), 200)
                    }
                    _ => {
                        // 동영상 꼴: 매끈한 무늬가 장마다 한 단계 흘러 모든 화소가 바뀐다(무작위 화소는 4K 한 장 인코드가 몇 초라 탐침에 맞지 않다)
                        let flowing = |phase: u32| -> Vec<u32> {
                            (0..pixels as u32).map(|at| {
                                let (x, y) = (at % size.0, at / size.0);
                                0xFF00_0000 | ((x / 4 + phase) & 255) << 16 | ((y / 4 + 2 * phase) & 255) << 8 | ((x + y) / 8 + 3 * phase) & 255
                            }).collect()
                        };
                        (texture_from(&flowing(0)), texture_from(&flowing(1)), std::env::var("GPV_CHANGE_MAP_PROBE_WHOLE_ROUNDS").ok().and_then(|rounds| rounds.parse().ok()).unwrap_or(60))
                    }
                };
                let cells = [("now", false, false), ("capture", true, false), ("mask", true, true)];
                let mut paths: Vec<EncodeTestPath> = cells.iter().map(|&(_, want_change_map, uses_map)| EncodeTestPath::open(&device, size, columns, threads, gpv_screen_codec::ScreenCodecProfile::Screen, want_change_map, uses_map)).collect();
                // 첫 장(초기화)과 그다음 장으로 앞 장을 맞춘다
                for path in &mut paths {
                    for texture in [&even, &odd] {
                        unsafe { device.context.CopyResource(&path.reader.composed, texture) };
                        path.read_and_hand(&device.name, quality);
                    }
                }
                // 세 칸을 열 회차씩 번갈아 돌고 묶음마다 먼저 도는 칸을 바꾼다 — 칸마다 회차를 몰아 돌면 회차 안에서 한쪽으로 쏠리는 변화(열 제한 ·
                // 배경 부하)가 늘 뒤 칸에 얹혔다(2026-12-25 검토: 바쁜 PC 의 화면 전체 칸이 now → capture → mask 차례로 커졌다)
                const ROUNDS_PER_TURN: usize = 10;
                let load = CpuLoadMeter::start();
                let mut samples: Vec<Vec<f64>> = vec![Vec::with_capacity(rounds); cells.len()];
                for turn in 0..rounds.div_ceil(ROUNDS_PER_TURN) {
                    for offset in 0..cells.len() {
                        let cell = (turn + offset) % cells.len();
                        let path = &mut paths[cell];
                        for _ in 0..ROUNDS_PER_TURN.min(rounds - samples[cell].len()) {
                            wait_for_idle_gpu(&device.device, &device.context);
                            let started = Instant::now();
                            unsafe { device.context.CopyResource(&path.reader.composed, if samples[cell].len() % 2 == 0 { &even } else { &odd }) };
                            path.read_and_hand(&device.name, quality);
                            samples[cell].push(started.elapsed().as_secs_f64() * 1000.0);
                        }
                    }
                }
                let load = load.percent();
                for (&(column, _, _), samples) in cells.iter().zip(samples) {
                    println!("{} {}x{} {:<26} {:<7} {}  {columns} columns {threads} threads q{quality}  cpu {load}%", device.name, size.0, size.1, scene, column, percentiles(samples));
                }
            }
        }
    }
}

/// 시간 탐침(문 G2 · G3 의 원본 쪽 — 값은 참고만, 판정은 조용한 PC 에서): 같은 합성 열에서 "원본 받기"(compose 의 화면 전체 GPU 복사 흉내 +
/// DxgiFrameReader::read)의 p50 · p90 을 GPU 길과 지금 길로. 하드웨어 어댑터마다(켜지 않는 벤더도 잰다 — 다시 판정할 때의 근거다), 4K · 1080p, 변화 없음 · 블록
/// 하나 · 타일 1% · 10% · 화면 전체 변화 연속(큰 변화 갈래 켬). 회차마다 GPU 가 빈 뒤 잰다. 줄 끝에 그동안의 CPU 부하를 적는다.
///   cargo test -p gpv-remote-agent --lib --offline change_map_reader_timing_probe -- --ignored --nocapture --test-threads=1
#[test]
#[ignore = "timing probe, run by hand with --ignored --nocapture"]
fn change_map_reader_timing_probe() {
    const ROUNDS: usize = 200;
    for device in reader_test_devices() {
        let description = {
            let adapter: IDXGIAdapter1 = unsafe { device.device.cast::<IDXGIDevice>().and_then(|dxgi| dxgi.GetAdapter()) }.and_then(|adapter| adapter.cast()).expect("adapter");
            unsafe { adapter.GetDesc1() }.expect("GetDesc1")
        };
        if crate::capture_dxgi_change_map::dxgi_adapter_is_software(description.VendorId, description.Flags) {
            continue;
        }
        for size in [(3840u32, 2160u32), (1920, 1080)] {
            let pixels = (size.0 * size.1) as usize;
            let mut random = XorShift(u64::from(size.0));
            let texture_from = |frame: &[u32]| {
                let texture = create_dxgi_texture(&device.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_DEFAULT, D3D11_BIND_FLAG(0), false).expect("source texture");
                unsafe { device.context.UpdateSubresource(&texture, 0, None, frame.as_ptr().cast(), size.0 * 4, 0) };
                texture
            };
            let base: Vec<u32> = (0..pixels).map(|_| random.next() as u32).collect();
            let with_tiles = |fraction: f64, random: &mut XorShift| {
                let mut frame = base.clone();
                let (tiles_wide, tiles_high) = (size.0.div_ceil(64) as usize, size.1.div_ceil(64) as usize);
                let count = ((tiles_wide * tiles_high) as f64 * fraction).round().max(1.0) as usize;
                for _ in 0..count {
                    let tile = random.below(tiles_wide * tiles_high);
                    let (x, y) = ((tile % tiles_wide) * 64, (tile / tiles_wide) * 64);
                    fill_rect(&mut frame, size.0 as usize, (x, y, 64.min(size.0 as usize - x), 64.min(size.1 as usize - y)), random.next() as u32);
                }
                frame
            };
            let mut one_block = base.clone();
            fill_rect(&mut one_block, size.0 as usize, (800, 600, 8, 8), 0x0012_3456);
            let base_texture = texture_from(&base);
            let full_a = texture_from(&(0..pixels).map(|_| random.next() as u32).collect::<Vec<_>>());
            let full_b = texture_from(&(0..pixels).map(|_| random.next() as u32).collect::<Vec<_>>());
            let scenes: Vec<(&str, ID3D11Texture2D, ID3D11Texture2D)> = vec![
                ("no change (texture rewritten)", base_texture.clone(), base_texture.clone()),
                ("one 8x8 block", base_texture.clone(), texture_from(&one_block)),
                ("1% tiles", base_texture.clone(), texture_from(&with_tiles(0.01, &mut random))),
                ("10% tiles", base_texture.clone(), texture_from(&with_tiles(0.10, &mut random))),
                ("whole screen every frame", full_a, full_b),
            ];
            for (scene, even, odd) in &scenes {
                for want_change_map in [true, false] {
                    let (mut reader, opened) = open_test_reader(&device, size, size, want_change_map);
                    let composed = reader.composed.clone();
                    assert!(!want_change_map || opened.is_ok(), "{}: {opened:?}", device.name);
                    // 앞 장을 맞춰 둔다(첫 장은 검정 대비라 화면 전체가 바뀐다)
                    unsafe { device.context.CopyResource(&composed, even) };
                    reader.read().expect("first read");
                    let load = CpuLoadMeter::start();
                    let mut samples = Vec::with_capacity(ROUNDS);
                    for round in 0..ROUNDS {
                        wait_for_idle_gpu(&device.device, &device.context);
                        let started = std::time::Instant::now();
                        unsafe { device.context.CopyResource(&composed, if round % 2 == 0 { odd } else { even }) };
                        reader.read().expect("read");
                        samples.push(started.elapsed().as_secs_f64() * 1000.0);
                    }
                    println!(
                        "{} {}x{} {:<30} {:<5} {}  cpu {}%",
                        device.name,
                        size.0,
                        size.1,
                        scene,
                        if want_change_map { "gpu" } else { "whole" },
                        percentiles(samples),
                        load.percent()
                    );
                }
            }
        }
    }
}

const ROTATIONS: [DxgiSurfaceRotation; 4] = [DxgiSurfaceRotation::Identity, DxgiSurfaceRotation::Clockwise90, DxgiSurfaceRotation::Clockwise180, DxgiSurfaceRotation::Clockwise270];

fn bgra_pixels(region: &[u8]) -> Vec<[u8; 3]> {
    region.chunks(4).map(|pixel| [pixel[0], pixel[1], pixel[2]]).collect()
}

#[test]
fn surface_and_desktop_coordinates_map_back_and_forth_for_every_rotation() {
    let surface = (5, 3);
    for rotation in ROTATIONS {
        let (desktop_width, desktop_height) = rotation.desktop_size(surface);
        let mut seen = std::collections::HashSet::new();
        for y in 0..surface.1 {
            for x in 0..surface.0 {
                let desktop = dxgi_surface_to_desktop((x, y), surface, rotation);
                assert!(desktop.0 < desktop_width && desktop.1 < desktop_height, "{rotation:?} {x},{y} -> {desktop:?}");
                assert_eq!(dxgi_desktop_to_surface(desktop, surface, rotation), (x, y), "{rotation:?}");
                seen.insert(desktop);
            }
        }
        assert_eq!(seen.len(), 15, "{rotation:?} is not a one-to-one mapping");
    }
    // 시계 방향 90도: 표면의 윗줄이 데스크톱의 오른쪽 열이 된다(왼쪽 끝이 위로)
    assert_eq!(dxgi_surface_to_desktop((0, 0), surface, DxgiSurfaceRotation::Clockwise90), (2, 0));
    assert_eq!(dxgi_surface_to_desktop((4, 0), surface, DxgiSurfaceRotation::Clockwise90), (2, 4));
    assert_eq!(dxgi_surface_to_desktop((0, 0), surface, DxgiSurfaceRotation::Clockwise270), (0, 4));
}

#[test]
fn an_idle_system_capture_ends_when_its_desktop_or_the_session_lock_changes() {
    let never = || -> bool { panic!("this probe must not be read") };
    // Win+L: 데스크톱 이름은 Default 그대로인데 잠겼다 → 다시 띄운다(원본 탓 23 — 감독이 실패로 세지 않는다)
    let end = dxgi_idle_end(true, false, || false, || true, never);
    assert_eq!(end, Some(DxgiIdleEnd::LockChanged { locked: true }));
    assert_eq!(end.unwrap().exit_code(), CAPTURE_EXIT_SOURCE_CHANGED);
    // 잠긴 채 연 캡쳐(다시 띄운 뒤)는 잠긴 동안 그대로 — 되풀이해 다시 뜨지 않는다. 풀리면 다시 띄운다
    assert_eq!(dxgi_idle_end(true, true, || false, || true, never), None);
    assert_eq!(dxgi_idle_end(true, true, || false, || false, never), Some(DxgiIdleEnd::LockChanged { locked: false }));
    assert_eq!(dxgi_idle_end(true, false, || false, || false, never), None);
    // 데스크톱 전환이 먼저다(잠김은 재지 않는다)
    assert_eq!(dxgi_idle_end(true, false, || true, never, never), Some(DxgiIdleEnd::DesktopLeft));
    assert_eq!(DxgiIdleEnd::DesktopLeft.exit_code(), CAPTURE_EXIT_SOURCE_CHANGED);
}

#[test]
fn an_idle_user_capture_ends_only_when_the_screen_is_unavailable() {
    let never = || -> bool { panic!("this probe must not be read") };
    assert_eq!(dxgi_idle_end(false, false, never, never, || false), None);
    let end = dxgi_idle_end(false, false, never, never, || true);
    assert_eq!(end, Some(DxgiIdleEnd::ScreenUnavailable));
    assert_eq!(end.unwrap().exit_code(), CAPTURE_EXIT_SOURCE_ACCESS_DENIED);
}

#[test]
fn the_idle_check_runs_at_most_every_interval_whatever_the_wait_returned() {
    let start = Instant::now();
    assert!(!dxgi_idle_check_is_due(start, start));
    assert!(!dxgi_idle_check_is_due(start, start + DXGI_IDLE_CHECK_INTERVAL - Duration::from_millis(1)));
    assert!(dxgi_idle_check_is_due(start, start + DXGI_IDLE_CHECK_INTERVAL));
    // 시계가 뒤로 읽혀도(다른 스레드의 Instant) 재지 않을 뿐 터지지 않는다
    assert!(!dxgi_idle_check_is_due(start + DXGI_IDLE_CHECK_INTERVAL, start));
    // 전환 뒤 2초 안에 다시 띄우려면 간격이 1초를 넘으면 안 된다
    assert!(DXGI_IDLE_CHECK_INTERVAL <= Duration::from_secs(1));
}

#[test]
fn the_idle_diagnosis_reports_once_an_interval_what_came_without_a_picture() {
    let start = Instant::now();
    let mut idle = DxgiIdleDiagnosis::new(start);
    idle.updates_without_picture = 7;
    idle.pointer_only_updates = 3;
    idle.timeouts = 2;
    idle.duplicated_again = 1;
    assert_eq!(idle.report_if_due(start + DXGI_IDLE_REPORT_INTERVAL - Duration::from_millis(1)), None);
    let line = idle.report_if_due(start + DXGI_IDLE_REPORT_INTERVAL).unwrap();
    assert_eq!(line, "no new picture for 60s: 2 waits timed out, 7 updates without a picture (3 only moved the pointer), 1 re-duplications");
    // 한 간격에 한 줄 — 셈은 마지막 새 그림부터 누적이다
    assert_eq!(idle.report_if_due(start + DXGI_IDLE_REPORT_INTERVAL * 2 - Duration::from_millis(1)), None);
    assert!(idle.report_if_due(start + DXGI_IDLE_REPORT_INTERVAL * 2).unwrap().starts_with("no new picture for 120s: 2 waits"));
}

#[test]
fn the_output_size_must_come_from_the_current_desktop_size() {
    // capture_frame_size 가 4K 에서 내는 크기들(단 0 · 1 · 2 · 작은 뷰어 상자)
    for size in [(3840, 2160), (2560, 1440), (1920, 1080), (1280, 720), (2, 2)] {
        assert!(dxgi_output_size_fits_desktop(size, (3840, 2160)), "{size:?}");
    }
    // 짝수로 내린 크기 · 세로로 세운 4K 의 단 0
    assert!(dxgi_output_size_fits_desktop((1706, 1066), (2560, 1600)));
    assert!(dxgi_output_size_fits_desktop((1214, 2160), (2160, 3840)));
    assert!(dxgi_output_size_fits_desktop((1365, 767), (1366, 768)));
    // 해상도가 바뀌었다(16:9 → 16:10) · 돌렸다 · 키워야 한다
    assert!(!dxgi_output_size_fits_desktop((3840, 2160), (2560, 1600)));
    assert!(!dxgi_output_size_fits_desktop((1920, 1080), (1080, 1920)));
    assert!(!dxgi_output_size_fits_desktop((3840, 2160), (1920, 1080)));
}

#[test]
fn pointer_shapes_of_all_three_types_decode_into_pixel_operations() {
    // 단색 8×2(위 2줄 AND, 아래 2줄 XOR · 한 줄 1바이트) — 왼쪽부터 (AND, XOR) = (1,0) (0,0) (0,1) (1,1)
    let mono = [0b1001_0000, 0b1001_0000, 0b0011_0000, 0b0011_0000];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32, 8, 4, 1, &mono).unwrap();
    assert_eq!((image.width, image.height), (8, 2));
    assert_eq!(
        image.pixels[..4],
        [
            DxgiCursorPixel::AndXor { and: 0xFF, xor: [0; 3] },
            DxgiCursorPixel::AndXor { and: 0, xor: [0; 3] },
            DxgiCursorPixel::AndXor { and: 0, xor: [0xFF; 3] },
            DxgiCursorPixel::AndXor { and: 0xFF, xor: [0xFF; 3] },
        ]
    );
    // 컬러 2×1(행 간격 12 — 4바이트 남는다)
    let color = [10, 20, 30, 128, 1, 2, 3, 0, 9, 9, 9, 9];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32, 2, 1, 12, &color).unwrap();
    assert_eq!(image.pixels, [DxgiCursorPixel::Blend { bgr: [10, 20, 30], alpha: 128 }, DxgiCursorPixel::Blend { bgr: [1, 2, 3], alpha: 0 }]);
    // 마스크 컬러: 알파 0 = 바꾸기, 0xFF = XOR
    let masked = [10, 20, 30, 0, 1, 2, 3, 0xFF];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32, 2, 1, 8, &masked).unwrap();
    assert_eq!(image.pixels, [DxgiCursorPixel::AndXor { and: 0, xor: [10, 20, 30] }, DxgiCursorPixel::AndXor { and: 0xFF, xor: [1, 2, 3] }]);
    // 버퍼가 모자라거나 모르는 모양이면 풀지 않는다
    assert_eq!(decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32, 2, 2, 8, &masked), None);
    assert_eq!(decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32, 16, 4, 1, &mono), None);
    assert_eq!(decode_dxgi_pointer_shape(8, 2, 1, 8, &masked), None);
}

#[test]
fn cursor_pixels_blend_into_the_screen_as_their_type_says() {
    let cursor = DxgiCursorImage {
        width: 6,
        height: 1,
        pixels: vec![
            DxgiCursorPixel::Blend { bgr: [255, 255, 255], alpha: 255 },
            DxgiCursorPixel::Blend { bgr: [200, 0, 100], alpha: 128 },
            DxgiCursorPixel::AndXor { and: 0xFF, xor: [0; 3] },
            DxgiCursorPixel::AndXor { and: 0, xor: [0; 3] },
            DxgiCursorPixel::AndXor { and: 0, xor: [0xFF; 3] },
            DxgiCursorPixel::AndXor { and: 0xFF, xor: [0xFF; 3] },
        ],
    };
    let surface = (6, 1);
    let rect = dxgi_cursor_rect_on_surface(surface, DxgiSurfaceRotation::Identity, (6, 1), (0, 0)).unwrap();
    assert_eq!(rect, DxgiSurfaceRect { left: 0, top: 0, right: 6, bottom: 1 });
    let mut region = [0, 100, 200, 77].repeat(6);
    blend_dxgi_cursor_into_region(&mut region, rect, surface, DxgiSurfaceRotation::Identity, &cursor, (0, 0));
    assert_eq!(
        bgra_pixels(&region),
        [[255, 255, 255], [100, 50, 150], [0, 100, 200], [0, 0, 0], [255, 255, 255], [255, 155, 55]],
        "replace · half blend · keep · black · white · invert"
    );
    assert!(region.chunks(4).all(|pixel| pixel[3] == 77), "the alpha byte is left alone");
}

#[test]
fn a_cursor_half_off_the_screen_is_clipped_and_lands_where_the_desktop_shows_it() {
    let marker = |bgr| DxgiCursorPixel::Blend { bgr, alpha: 255 };
    // 2×2 커서, 데스크톱 방향의 왼쪽 위 (-1, 1): 오른쪽 열만 화면 안이다
    let cursor = DxgiCursorImage { width: 2, height: 2, pixels: vec![marker([1, 1, 1]), marker([2, 2, 2]), marker([3, 3, 3]), marker([4, 4, 4])] };
    let surface = (4, 3);
    for rotation in ROTATIONS {
        let desktop = rotation.desktop_size(surface);
        let rect = dxgi_cursor_rect_on_surface(surface, rotation, (2, 2), (-1, 1)).unwrap();
        let mut region = vec![0u8; (rect.width() * rect.height() * 4) as usize];
        blend_dxgi_cursor_into_region(&mut region, rect, surface, rotation, &cursor, (-1, 1));
        // 표면에 섞인 픽셀을 데스크톱 자리로 옮겨 본다: (0,1) 에 2, (0,2) 에 4
        let mut on_desktop = std::collections::BTreeMap::new();
        for sy in rect.top..rect.bottom {
            for sx in rect.left..rect.right {
                let at = ((sy - rect.top) * rect.width() + (sx - rect.left)) as usize * 4;
                if region[at] != 0 {
                    on_desktop.insert(dxgi_surface_to_desktop((sx, sy), surface, rotation), region[at]);
                }
            }
        }
        assert_eq!(on_desktop.into_iter().collect::<Vec<_>>(), [((0, 1), 2), ((0, 2), 4)], "{rotation:?} on a {desktop:?} desktop");
        assert_eq!(rect.width() * rect.height(), 2, "{rotation:?}: only the visible column is read back");
    }
    // 완전히 화면 밖이면 섞을 것이 없다
    assert_eq!(dxgi_cursor_rect_on_surface(surface, DxgiSurfaceRotation::Identity, (2, 2), (-2, 0)), None);
    assert_eq!(dxgi_cursor_rect_on_surface(surface, DxgiSurfaceRotation::Identity, (2, 2), (4, 0)), None);
}

#[test]
fn secure_desktop_errors_are_access_denied_and_the_rest_keep_their_code() {
    assert_eq!(dxgi_exit_code_for(E_ACCESSDENIED, CAPTURE_EXIT_SOURCE_OPEN_FAILED), CAPTURE_EXIT_SOURCE_ACCESS_DENIED);
    assert_eq!(dxgi_exit_code_for(DXGI_ERROR_SESSION_DISCONNECTED, CAPTURE_EXIT_ENCODE_FAILED), CAPTURE_EXIT_SOURCE_ACCESS_DENIED);
    assert_eq!(dxgi_exit_code_for(windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED, CAPTURE_EXIT_SOURCE_OPEN_FAILED), CAPTURE_EXIT_SOURCE_OPEN_FAILED);
}

#[test]
fn still_refine_frames_follow_only_heavy_real_changes() {
    // 1080p 60fps 8000k: 평균 6M → 장당 12500B, 문턱 3125B
    let mut refine = DxgiStillRefine::new(12_500);
    assert!(!refine.wants_refine(), "nothing before the first frame");
    // 가벼운 실제 장(깜빡이는 커서)은 채우지 않는다
    refine.on_submitted(true);
    refine.on_output(400);
    assert!(!refine.wants_refine());
    // 무거운 실제 장(스크롤) → 60장, 마지막 스크롤 장이 가벼워도 남은 수를 그대로 둔다
    refine.on_submitted(true);
    refine.on_output(3_125);
    refine.on_submitted(true);
    refine.on_output(2_800);
    let mut sent = 0;
    while refine.wants_refine() {
        refine.on_submitted(false);
        // 보정 장의 출력은 무거워도 다시 채우지 않는다
        refine.on_output(18_000);
        sent += 1;
    }
    assert_eq!(sent, DXGI_STILL_REFINE_FRAMES);
    // 출력이 늦게 오는 MFT: 넣은 순서대로 짝을 짓는다 — 보정 장 · 실제 장이 겹쳐 있어도 실제 장의 크기로만 채운다
    refine.on_submitted(true);
    refine.on_submitted(false);
    refine.on_output(20_000);
    assert!(refine.wants_refine(), "the heavy output belonged to the real change");
    let left = refine.remaining;
    refine.on_output(20_000);
    assert_eq!(refine.remaining, left, "the refine frame's output does not refill");
    assert_eq!(left, DXGI_STILL_REFINE_FRAMES, "the refine frame put in before the heavy output arrived does not count against the new fill");
}

/// RGBA 를 한 줄에 한 글자씩: `#` 검은 불투명 · `o` 흰 불투명 · `.` 투명 · 그 밖은 `?`.
fn rgba_rows(rgba: &[u8], width: usize) -> Vec<String> {
    let glyph = |pixel: &[u8]| match pixel {
        [0, 0, 0, 255] => '#',
        [255, 255, 255, 255] => 'o',
        [_, _, _, 0] => '.',
        _ => '?',
    };
    rgba.chunks(width * 4).map(|row| row.chunks(4).map(glyph).collect()).collect()
}

#[test]
fn an_inverting_i_beam_becomes_black_with_a_white_outline() {
    // 5×5 단색 커서: AND 는 전부 1(화면 유지), XOR 는 가운데 세로줄과 위 · 아래 가로대 — 화면을 뒤집는 I빔이다.
    // 버퍼는 위 절반 AND 다섯 줄, 아래 절반 XOR 다섯 줄(줄당 1바이트, 높이는 두 배인 10 으로 온다).
    let mut mono = vec![0xFF; 5];
    mono.extend([0x70, 0x20, 0x20, 0x20, 0x70]);
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32, 5, 10, 1, &mono).unwrap();
    let shape = dxgi_cursor_shape(&image, (2, 2)).unwrap();
    assert_eq!((shape.width, shape.height, shape.hot_x, shape.hot_y), (5, 5, 2, 2));
    assert_eq!(rgba_rows(&shape.rgba, 5), ["o###o", "oo#oo", ".o#o.", "oo#oo", "o###o"]);
}

#[test]
fn plain_colours_and_screen_keeping_pixels_map_without_an_outline() {
    // 단색 커서의 네 경우: AND 0 · XOR 0 = 검정, AND 0 · XOR 1 = 흰색, AND 1 · XOR 0 = 투명, AND 1 · XOR 1 = 뒤집기(둘레가 흰 테두리)
    let mono = [0b0011_0000, 0b0101_0000];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32, 4, 2, 1, &mono).unwrap();
    assert_eq!(rgba_rows(&dxgi_cursor_rgba(&image), 4), ["#oo#"]);
    // 컬러 커서는 곱하지 않은 알파 그대로 RGBA 로 순서만 바꾼다
    let color = [10, 20, 30, 128, 0, 0, 0, 0];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32, 2, 1, 8, &color).unwrap();
    assert_eq!(dxgi_cursor_rgba(&image), [30, 20, 10, 128, 0, 0, 0, 0]);
    // 마스크 컬러: 알파 0 = 그 색, 0xFF 에 색 0 = 화면 유지(투명)
    let masked = [10, 20, 30, 0, 0, 0, 0, 0xFF];
    let image = decode_dxgi_pointer_shape(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32, 2, 1, 8, &masked).unwrap();
    assert_eq!(dxgi_cursor_rgba(&image), [30, 20, 10, 255, 0, 0, 0, 0]);
}

#[test]
fn shapes_over_128_are_not_sent_and_hotspots_are_pulled_inside() {
    let image = |side: u32| DxgiCursorImage { width: side, height: side, pixels: vec![DxgiCursorPixel::Blend { bgr: [0; 3], alpha: 255 }; (side * side) as usize] };
    assert!(dxgi_cursor_shape(&image(128), (0, 0)).is_some_and(|shape| shape.fits()));
    assert!(dxgi_cursor_shape(&image(129), (0, 0)).is_none());
    let pulled = dxgi_cursor_shape(&image(4), (-3, 9)).unwrap();
    assert_eq!((pulled.hot_x, pulled.hot_y), (0, 3));
}

#[test]
fn a_hidden_pointer_sends_the_hidden_marker_once_and_its_shape_again_when_it_shows() {
    use gpv_remote_core::flv::FlvCursorShape;
    let image = DxgiCursorImage { width: 2, height: 2, pixels: vec![DxgiCursorPixel::Blend { bgr: [0; 3], alpha: 255 }; 4] };
    let shape = dxgi_cursor_shape(&image, (0, 0));
    // 위치 정보가 오기 전의 visible = false 는 모르는 것이다 — 숨음으로 알리지 않는다
    let mut pointer = DxgiPointerState { image: Some(image), shape_unsent: true, ..DxgiPointerState::default() };
    assert_eq!(pointer.take_cursor_tag(), None);
    pointer.known = true;
    pointer.visible = true;
    assert_eq!(pointer.take_cursor_tag(), shape);
    assert_eq!(pointer.take_cursor_tag(), None, "already sent");
    // 숨는다(다른 모니터로 나간 것 포함) — 표지는 한 번만
    pointer.visible = false;
    assert_eq!(pointer.take_cursor_tag(), Some(FlvCursorShape::hidden()));
    assert_eq!(pointer.take_cursor_tag(), None);
    // 다시 보이면 바뀐 것이 없어도 지금 모양을 다시 싣는다 — 뷰어는 점으로 바꿔 두었다
    pointer.visible = true;
    assert_eq!(pointer.take_cursor_tag(), shape);
    assert_eq!(pointer.take_cursor_tag(), None);
}
