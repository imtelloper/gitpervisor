//! `--capture --source dxgi:<어댑터>:<출력>` 의 원본(DOCS/remote-native-capture-design.md §3.1 · §8): DXGI Desktop Duplication 으로 그
//! 출력을 복제하고, 커서를 섞고, D3D11 비디오 프로세서로 내보낼 크기로 바꾼다. 하드웨어 경로는 NV12 텍스처를 GPU 에 둔 채 MFT
//! (`h264_mf_windows`)에 넘기고, 소프트웨어 경로는 BGRA 를 CPU 로 읽어 소프트웨어 MFT · OpenH264 에 넘긴다 — 축소는 두 경로 모두 GPU 가 한다.
//! 화면 내용은 이 프로세스의 메모리를 지나 stdout 으로만 간다. 로그에는 크기 · 결과 코드만 쓴다(본 설계서 §11.6).

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::core::{Interface, HRESULT};
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
    D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC, D3D11_USAGE, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CAPS, D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_ROTATION, D3D11_VIDEO_PROCESSOR_ROTATION_180, D3D11_VIDEO_PROCESSOR_ROTATION_270, D3D11_VIDEO_PROCESSOR_ROTATION_90,
    D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY, D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D,
    D3D11_VPOV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_MODE_ROTATION_ROTATE90,
    DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_SESSION_DISCONNECTED,
    DXGI_ERROR_UNSUPPORTED, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME,
};

use crate::capture_frame_scale::BgraBoxScaler;
use crate::native_capture::{
    CaptureBgraSource, NativeCaptureArgs, CAPTURE_EXIT_ENCODER_OPEN_FAILED, CAPTURE_EXIT_ENCODE_FAILED, CAPTURE_EXIT_SOURCE_ACCESS_DENIED, CAPTURE_EXIT_SOURCE_CHANGED,
    CAPTURE_EXIT_SOURCE_OPEN_FAILED,
};

/// `DXGI_ERROR_ACCESS_LOST`(모드 변경 · 전체 화면 앱 · 데스크톱 전환) 뒤 다시 복제해 보는 횟수와 간격. 데스크톱이 보안 데스크톱으로
/// 넘어간 것이면 계속 거부된다 — 그때는 끝내고 감독 루프가 데스크톱이 돌아오기를 기다린다.
const DXGI_DUPLICATE_AGAIN_ATTEMPTS: u32 = 5;
const DXGI_DUPLICATE_AGAIN_INTERVAL: Duration = Duration::from_millis(100);
/// 하드웨어 경로의 NV12 출력 텍스처 수. MFT 는 다음 입력을 청할 때까지 넣은 텍스처를 읽을 수 있다 — 한 번에 한 장만 받으므로(§8)
/// 둘이면 되지만, 출력과 다음 청함 사이의 순서를 벤더마다 재지 못해 넉넉히 둔다.
const DXGI_NV12_RING_SLOTS: usize = 4;
/// 화면이 멈춰 있는 동안 인코더 이벤트 스레드의 끝(파이프 닫힘 · 인코딩 실패)을 보러 깨어나는 간격.
const DXGI_IDLE_WAKE: Duration = Duration::from_millis(250);
/// 상한에 눌린 움직임이 멈춘 뒤 같은 그림을 더 넣는 장 수(정지 직후 화질 보정 장). 하드웨어 MFT 의 레이트 컨트롤은 시각이 아니라 장 수로
/// 움직여 남는 비트를 이 장들에 나눠 쓴다 — 2026-12-08 NVIDIA 1080p 60fps 8000k 글자 문서 스크롤(§8 표 1): 장마다 54px 이면 +60장에
/// +18.3dB(누적 296KB), 18px 이면 +8장에 +4.8dB · +60장에 +5.7dB(102KB). 수렴한 뒤의 장은 70B 안팎의 건너뛴 장이다.
const DXGI_STILL_REFINE_FRAMES: u32 = 60;
/// 실제 변화 장의 출력이 장당 평균 예산(`mean_frame_bytes`)의 이 분의 일 이상이면 "인코더가 눌렸다"로 보고 보정 장을 채운다.
/// 같은 측정에서 스크롤 장은 중앙값 6.3~15.8KB(예산 12.5KB), 수렴한 화면의 깜빡이는 커서 장은 120~670B 였다 — 문턱 3.1KB 가 둘을 가른다.
/// 오래 멈춘 뒤 첫 작은 변화는 인코더가 남은 비트를 몰아 써 14~20KB 로 나와 한 번 더 채우지만, 그 뒤의 깜빡임은 다시 가볍다(§8 표 4).
/// NVIDIA 에 QualityVsSpeed 33 을 건 뒤에도 같다(§8 표 7 — 스크롤 장 중앙값 6.4~8.4KB, 커서 장 73~135B, 54px +60장 +19.3dB · 321KB).
const DXGI_STILL_REFINE_HEAVY_DIVISOR: usize = 4;

// ───────────────────────── 순수 계산: 회전 · 크기 · 커서 ─────────────────────────

/// 복제 표면(모니터가 스캔하는 방향)을 사용자가 보는 데스크톱 방향으로 세우는 시계 방향 회전. Desktop Duplication 은 돌리기 전의
/// 그림을 준다(DXGI_OUTDUPL_DESC.Rotation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DxgiSurfaceRotation {
    Identity,
    Clockwise90,
    Clockwise180,
    Clockwise270,
}

impl DxgiSurfaceRotation {
    fn from_dxgi(rotation: DXGI_MODE_ROTATION) -> Self {
        match rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Self::Clockwise90,
            DXGI_MODE_ROTATION_ROTATE180 => Self::Clockwise180,
            DXGI_MODE_ROTATION_ROTATE270 => Self::Clockwise270,
            // UNSPECIFIED 는 회전 없음과 같다(DXGI 문서).
            _ => Self::Identity,
        }
    }

    /// 표면 크기(폭, 높이) → 데스크톱 방향의 크기.
    fn desktop_size(self, (width, height): (u32, u32)) -> (u32, u32) {
        match self {
            Self::Clockwise90 | Self::Clockwise270 => (height, width),
            Self::Identity | Self::Clockwise180 => (width, height),
        }
    }

    // **미실측**(이 개발기에 돌린 모니터가 없다): 방향은 Microsoft DesktopDuplication 예제의 SetDirtyVert 가 표면 사각형을 데스크톱으로
    // 옮기는 식(ROTATE90: 왼쪽 = 폭 - 아래, 위 = 왼쪽)에서 읽었다 — 표면의 윗줄이 데스크톱의 오른쪽 열이 되는 시계 방향 90도다.
    fn video_processor_rotation(self) -> D3D11_VIDEO_PROCESSOR_ROTATION {
        match self {
            Self::Identity => D3D11_VIDEO_PROCESSOR_ROTATION_IDENTITY,
            Self::Clockwise90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            Self::Clockwise180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
            Self::Clockwise270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
        }
    }
}

/// 표면 픽셀 → 그 출력의 데스크톱 좌표 픽셀. `surface` 는 표면의 (폭, 높이).
fn dxgi_surface_to_desktop((x, y): (u32, u32), (surface_width, surface_height): (u32, u32), rotation: DxgiSurfaceRotation) -> (u32, u32) {
    match rotation {
        DxgiSurfaceRotation::Identity => (x, y),
        DxgiSurfaceRotation::Clockwise90 => (surface_height - 1 - y, x),
        DxgiSurfaceRotation::Clockwise180 => (surface_width - 1 - x, surface_height - 1 - y),
        DxgiSurfaceRotation::Clockwise270 => (y, surface_width - 1 - x),
    }
}

/// `dxgi_surface_to_desktop` 의 역.
fn dxgi_desktop_to_surface((x, y): (u32, u32), (surface_width, surface_height): (u32, u32), rotation: DxgiSurfaceRotation) -> (u32, u32) {
    match rotation {
        DxgiSurfaceRotation::Identity => (x, y),
        DxgiSurfaceRotation::Clockwise90 => (y, surface_height - 1 - x),
        DxgiSurfaceRotation::Clockwise180 => (surface_width - 1 - x, surface_height - 1 - y),
        DxgiSurfaceRotation::Clockwise270 => (surface_width - 1 - y, x),
    }
}

/// 내보낼 크기가 이 출력의 데스크톱 크기에서 나온 것인가 — 종횡비가 같고(짝수로 내린 만큼만 다르다) 키우지 않는다. 다르면 감독 루프가
/// 인자를 만든 뒤 모드(해상도 · 회전)가 바뀐 것이다.
fn dxgi_output_size_fits_desktop((width, height): (u32, u32), (desktop_width, desktop_height): (u32, u32)) -> bool {
    let (width, height, desktop_width, desktop_height) = (u64::from(width), u64::from(height), u64::from(desktop_width), u64::from(desktop_height));
    // `capture_args::fit_inside_viewer_box` 는 한 변을 상자에 맞추고 다른 변을 비례로 내린 뒤 둘 다 짝수로 내린다 — 한 변당 2픽셀 남짓
    // 어긋나므로 교차곱의 차는 (데스크톱 폭 + 높이) × 2 안이다.
    width <= desktop_width && height <= desktop_height && (width * desktop_height).abs_diff(height * desktop_width) <= 2 * (desktop_width + desktop_height)
}

/// 표면 위의 사각형(오른쪽 · 아래는 포함하지 않는다).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DxgiSurfaceRect {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl DxgiSurfaceRect {
    fn width(self) -> u32 {
        self.right - self.left
    }

    fn height(self) -> u32 {
        self.bottom - self.top
    }
}

/// 커서 한 픽셀이 화면 픽셀에 하는 일. 세 모양(`DXGI_OUTDUPL_POINTER_SHAPE_TYPE`)을 둘로 모은다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DxgiCursorPixel {
    /// 컬러 커서: 곱해지지 않은 알파로 섞는다(Microsoft 예제의 SRC_ALPHA · INV_SRC_ALPHA 와 같다).
    Blend { bgr: [u8; 3], alpha: u8 },
    /// 단색 · 마스크 컬러 커서: 화면 = (화면 AND `and`) XOR `xor`. `and` 는 0 또는 0xFF.
    AndXor { and: u8, xor: [u8; 3] },
}

/// 데스크톱 방향의 커서 그림(왼쪽 위가 `DXGI_OUTDUPL_POINTER_POSITION.Position`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct DxgiCursorImage {
    width: u32,
    height: u32,
    pixels: Vec<DxgiCursorPixel>,
}

/// `GetFramePointerShape` 가 준 버퍼를 픽셀 연산으로 푼다. None = 모르는 모양이거나 버퍼가 크기에 모자란다.
fn decode_dxgi_pointer_shape(shape_type: u32, width: u32, height: u32, pitch: u32, buffer: &[u8]) -> Option<DxgiCursorImage> {
    let (width_px, pitch) = (width as usize, pitch as usize);
    if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32 {
        // 1비트 AND 마스크가 위 절반, XOR 마스크가 아래 절반이다 — 높이는 그림의 두 배로 온다.
        let rows = (height / 2) as usize;
        if pitch * rows * 2 > buffer.len() || width_px > pitch * 8 {
            return None;
        }
        let bit = |row: usize, x: usize| buffer[row * pitch + x / 8] & (0x80 >> (x % 8)) != 0;
        let pixels = (0..rows)
            .flat_map(|y| (0..width_px).map(move |x| (y, x)))
            .map(|(y, x)| DxgiCursorPixel::AndXor { and: if bit(y, x) { 0xFF } else { 0 }, xor: if bit(y + rows, x) { [0xFF; 3] } else { [0; 3] } })
            .collect();
        return Some(DxgiCursorImage { width, height: rows as u32, pixels });
    }
    let masked = shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    if !masked && shape_type != DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32 {
        return None;
    }
    let rows = height as usize;
    if pitch * rows > buffer.len() || width_px * 4 > pitch {
        return None;
    }
    let pixels = (0..rows)
        .flat_map(|y| (0..width_px).map(move |x| y * pitch + x * 4))
        .map(|at| {
            let (bgr, alpha) = ([buffer[at], buffer[at + 1], buffer[at + 2]], buffer[at + 3]);
            match (masked, alpha) {
                // 마스크 컬러: 알파 0 = 색으로 바꾼다, 0xFF = 화면과 XOR(DXGI 문서). 그 밖의 값은 정의돼 있지 않아 XOR 로 둔다.
                (true, 0) => DxgiCursorPixel::AndXor { and: 0, xor: bgr },
                (true, _) => DxgiCursorPixel::AndXor { and: 0xFF, xor: bgr },
                (false, _) => DxgiCursorPixel::Blend { bgr, alpha },
            }
        })
        .collect();
    Some(DxgiCursorImage { width, height, pixels })
}

/// 커서가 덮는 표면 위의 사각형(표면 밖은 잘라낸다). `cursor_at` 은 데스크톱 방향의 왼쪽 위 — 화면 밖으로 반쯤 나가면 음수다.
fn dxgi_cursor_rect_on_surface(surface: (u32, u32), rotation: DxgiSurfaceRotation, cursor: (u32, u32), cursor_at: (i32, i32)) -> Option<DxgiSurfaceRect> {
    let (desktop_width, desktop_height) = rotation.desktop_size(surface);
    let clip = |start: i32, length: u32, limit: u32| -> (u32, u32) {
        let end = i64::from(start) + i64::from(length);
        (i64::from(start).clamp(0, i64::from(limit)) as u32, end.clamp(0, i64::from(limit)) as u32)
    };
    let (left, right) = clip(cursor_at.0, cursor.0, desktop_width);
    let (top, bottom) = clip(cursor_at.1, cursor.1, desktop_height);
    if left >= right || top >= bottom {
        return None;
    }
    let (ax, ay) = dxgi_desktop_to_surface((left, top), surface, rotation);
    let (bx, by) = dxgi_desktop_to_surface((right - 1, bottom - 1), surface, rotation);
    Some(DxgiSurfaceRect { left: ax.min(bx), top: ay.min(by), right: ax.max(bx) + 1, bottom: ay.max(by) + 1 })
}

/// `region` = 표면의 `rect` 를 잘라 온 BGRA(행 간격 = 폭 × 4)에 커서를 섞는다. 알파 바이트는 건드리지 않는다.
fn blend_dxgi_cursor_into_region(region: &mut [u8], rect: DxgiSurfaceRect, surface: (u32, u32), rotation: DxgiSurfaceRotation, cursor: &DxgiCursorImage, cursor_at: (i32, i32)) {
    let row_bytes = rect.width() as usize * 4;
    for sy in rect.top..rect.bottom {
        for sx in rect.left..rect.right {
            let (dx, dy) = dxgi_surface_to_desktop((sx, sy), surface, rotation);
            let (cx, cy) = (i64::from(dx) - i64::from(cursor_at.0), i64::from(dy) - i64::from(cursor_at.1));
            if cx < 0 || cy < 0 || cx >= i64::from(cursor.width) || cy >= i64::from(cursor.height) {
                continue;
            }
            let at = (sy - rect.top) as usize * row_bytes + (sx - rect.left) as usize * 4;
            let screen = &mut region[at..at + 3];
            match cursor.pixels[cy as usize * cursor.width as usize + cx as usize] {
                DxgiCursorPixel::Blend { bgr, alpha } => {
                    let alpha = u32::from(alpha);
                    for (channel, value) in screen.iter_mut().zip(bgr) {
                        *channel = ((u32::from(value) * alpha + u32::from(*channel) * (255 - alpha) + 127) / 255) as u8;
                    }
                }
                DxgiCursorPixel::AndXor { and, xor } => {
                    for (channel, value) in screen.iter_mut().zip(xor) {
                        *channel = (*channel & and) ^ value;
                    }
                }
            }
        }
    }
}

/// 커서 그림 → 뷰어 포인터가 쓸 RGBA(곱하지 않은 알파). 화면을 뒤집는 픽셀(I빔 같은 단색 · 마스크 컬러 커서)은 CSS 로 그릴 수 없어
/// 검은 불투명으로 바꾸고, 그 둘레의 투명한 픽셀 1px 을 흰색으로 칠한다 — 어두운 화면 위에서도 보이게(설계서 §8 M).
fn dxgi_cursor_rgba(image: &DxgiCursorImage) -> Vec<u8> {
    let (width, height) = (image.width as usize, image.height as usize);
    let inverts = |x: usize, y: usize| matches!(image.pixels[y * width + x], DxgiCursorPixel::AndXor { and: 0xFF, xor } if xor != [0; 3]);
    let next_to_invert = |x: usize, y: usize| {
        (y.saturating_sub(1)..(y + 2).min(height)).any(|ny| (x.saturating_sub(1)..(x + 2).min(width)).any(|nx| (nx, ny) != (x, y) && inverts(nx, ny)))
    };
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            rgba.extend(match image.pixels[y * width + x] {
                DxgiCursorPixel::Blend { bgr: [b, g, r], alpha } => [r, g, b, alpha],
                // AND 0 = 그 색으로 바꾼다
                DxgiCursorPixel::AndXor { and: 0, xor: [b, g, r] } => [r, g, b, 255],
                _ if inverts(x, y) => [0, 0, 0, 255],
                // 화면을 그대로 두는 픽셀(AND 0xFF · XOR 0)
                _ if next_to_invert(x, y) => [255, 255, 255, 255],
                _ => [0, 0, 0, 0],
            });
        }
    }
    rgba
}

/// 내보낼 커서 모양. 128×128 을 넘으면 None — 브라우저가 그보다 큰 CSS 커서를 무시한다. 핫스팟이 그림 밖이면 안으로 당긴다.
fn dxgi_cursor_shape(image: &DxgiCursorImage, hot_spot: (i32, i32)) -> Option<gpv_remote_core::flv::FlvCursorShape> {
    use gpv_remote_core::wire::CURSOR_SHAPE_SIDE_MAX;
    if image.width == 0 || image.height == 0 || image.width > CURSOR_SHAPE_SIDE_MAX || image.height > CURSOR_SHAPE_SIDE_MAX {
        return None;
    }
    let clamp = |value: i32, side: u32| value.clamp(0, side as i32 - 1) as u16;
    Some(gpv_remote_core::flv::FlvCursorShape {
        width: image.width as u16,
        height: image.height as u16,
        hot_x: clamp(hot_spot.0, image.width),
        hot_y: clamp(hot_spot.1, image.height),
        rgba: dxgi_cursor_rgba(image),
    })
}

// ───────────────────────── Desktop Duplication ─────────────────────────

fn log_dxgi_failure(what: &str, error: &windows::core::Error) {
    // windows::core::Error 의 Display 가 HRESULT 를 같이 적는다.
    agent_log!("capture: {what} failed: {error}");
}

/// 보안 데스크톱(UAC · 잠금 · 화면 보호기)과 세션 전환은 원본이 거부된 것이다 — 감독 루프가 인코더를 바꾸지 않고 기다린다.
fn dxgi_exit_code_for(error: HRESULT, otherwise: i32) -> i32 {
    if error == E_ACCESSDENIED || error == DXGI_ERROR_SESSION_DISCONNECTED {
        CAPTURE_EXIT_SOURCE_ACCESS_DENIED
    } else {
        otherwise
    }
}

/// 잠금 화면(LockApp)은 입력 데스크톱을 바꾸지 않는다 — 잠긴 동안에도 OpenInputDesktop 은 "Default" 를 준다(2026-12-01 실측). 그래서
/// 세션의 잠김 표시를 따로 본다. 못 재면 잠기지 않은 것으로 둔다 — 그때는 감독 루프의 첫 프레임 기한이 받는다. 세션 끝 잠금의 확인
/// (`DesktopBackend::desktop_is_locked`)도 이것을 본다.
pub(crate) fn windows_session_is_locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK,
    };
    let (mut buffer, mut bytes) = (std::ptr::null_mut(), 0u32);
    if unsafe { WTSQuerySessionInformationW(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSSessionInfoEx, &mut buffer, &mut bytes) } == 0 {
        agent_log!("capture: whether this session is locked could not be read: {}", std::io::Error::last_os_error());
        return false;
    }
    // SAFETY: WTSSessionInfoEx 의 버퍼는 WTSINFOEXW 하나다(크기를 확인하고 읽는다). Level 1 만 정의돼 있다.
    let locked = bytes as usize >= std::mem::size_of::<WTSINFOEXW>() && unsafe {
        let info = &*(buffer as *const WTSINFOEXW);
        info.Level == 1 && info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
    };
    unsafe { WTSFreeMemory(buffer.cast()) };
    locked
}

/// 지금은 이 세션의 화면을 복제할 수 없다(보안 데스크톱 · 화면 보호기 · 잠금 화면).
pub(crate) fn dxgi_screen_is_unavailable() -> bool {
    crate::screen_saver_windows::input_desktop_is_elsewhere() || windows_session_is_locked()
}

/// SYSTEM 캡쳐 자식(권한 입력 중계가 지금의 입력 데스크톱에 띄운 것, 부록 D-7)이 붙은 데스크톱이 더는 입력 데스크톱이 아니다.
/// 다른 데스크톱으로 넘어간 뒤의 복제는 프레임을 주지 않으므로 끝내고 감독 루프가 새 데스크톱에서 다시 띄운다.
fn system_capture_desktop_was_left() -> bool {
    use crate::screen_saver_windows::{input_desktop_name, this_thread_desktop_name, InputDesktopName};
    match (input_desktop_name(), this_thread_desktop_name()) {
        (InputDesktopName::Named(input), Some(own)) => !input.eq_ignore_ascii_case(&own),
        // 못 재면 그대로 둔다 — 그때는 ACCESS_LOST 와 첫 프레임 기한이 받는다.
        _ => false,
    }
}

/// 새 그림 없이 돌아온 `wait_for_change` 에서 이 캡쳐를 끝낼 이유.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DxgiIdleEnd {
    /// SYSTEM 캡쳐가 붙은 데스크톱이 더는 입력 데스크톱이 아니다.
    DesktopLeft,
    /// SYSTEM 캡쳐를 연 뒤 세션이 잠기거나 풀렸다.
    LockChanged { locked: bool },
    /// 사용자 토큰 캡쳐가 볼 수 없는 화면(보안 데스크톱 · 잠금 · 화면 보호기)이 됐다.
    ScreenUnavailable,
}

impl DxgiIdleEnd {
    fn exit_code(self) -> i32 {
        match self {
            Self::DesktopLeft | Self::LockChanged { .. } => CAPTURE_EXIT_SOURCE_CHANGED,
            Self::ScreenUnavailable => CAPTURE_EXIT_SOURCE_ACCESS_DENIED,
        }
    }
}

/// Win+L 은 입력 데스크톱을 Winlogon 으로 0.1~0.45초 옮겼다가 Default(LockApp)로 되돌린다(remote-logon-screen-design 실측 8). 그 뒤의 SYSTEM
/// 캡쳐는 데스크톱 이름이 같아 끝나지 않았고 잠긴 뒤로 한 장도 주지 않아 뷰어가 잠그기 전 화면에 멈췄다 — 첫 클릭이 LogonUI(Winlogon)로 넘겨
/// ACCESS_LOST 가 나서야 풀렸다(0.95.16 · 0.95.17 VM). 그래서 잠김이 바뀌는 것도 데스크톱 전환처럼 새 프로세스로 다시 띄운다. 기준은 연 때의
/// 잠김이다(다시 복제 · 그림마다 바꾸지 않는다) — 전환 중에 잡힌 한 장(검은 화면)이 기준을 옮겨 다시 멈추지 않게.
fn dxgi_idle_end(
    runs_as_system: bool,
    system_locked_at_open: bool,
    desktop_left: impl FnOnce() -> bool,
    session_locked: impl FnOnce() -> bool,
    screen_unavailable: impl FnOnce() -> bool,
) -> Option<DxgiIdleEnd> {
    if !runs_as_system {
        return screen_unavailable().then_some(DxgiIdleEnd::ScreenUnavailable);
    }
    if desktop_left() {
        return Some(DxgiIdleEnd::DesktopLeft);
    }
    let locked = session_locked();
    (locked != system_locked_at_open).then_some(DxgiIdleEnd::LockChanged { locked })
}

/// 새 그림 없이 돌아올 때마다 재지 않고 이 간격에 한 번 잰다 — 잠김은 세션 관리자 RPC 이고, 그림 없는 돌아옴은 보정 장(0ms 확인)이나 그림 없는
/// 갱신이 오는 동안 장마다(최대 60번/초) 생긴다. 목표는 전환 뒤 1~2초 안의 재시작이다.
const DXGI_IDLE_CHECK_INTERVAL: Duration = Duration::from_millis(500);
/// 그림 없이 지난 시간을 이 간격에 한 줄 적는다(진단) — 장을 못 낸 주기는 `capture: stats` 가 찍히지 않아(native_capture) 멈춤과 "돌지만 그림이
/// 없음"을 로그로 가를 수 없었다(0.95.17 VM).
const DXGI_IDLE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

fn dxgi_idle_check_is_due(last_check: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_check) >= DXGI_IDLE_CHECK_INTERVAL
}

/// 마지막 새 그림 뒤로 `AcquireNextFrame` 이 무엇을 줬는지(진단).
#[derive(Debug)]
struct DxgiIdleDiagnosis {
    since: Instant,
    reported: Instant,
    timeouts: u32,
    updates_without_picture: u32,
    pointer_only_updates: u32,
    duplicated_again: u32,
}

impl DxgiIdleDiagnosis {
    fn new(now: Instant) -> Self {
        Self { since: now, reported: now, timeouts: 0, updates_without_picture: 0, pointer_only_updates: 0, duplicated_again: 0 }
    }

    fn report_if_due(&mut self, now: Instant) -> Option<String> {
        if now.saturating_duration_since(self.reported) < DXGI_IDLE_REPORT_INTERVAL {
            return None;
        }
        self.reported = now;
        Some(format!(
            "no new picture for {:.0}s: {} waits timed out, {} updates without a picture ({} only moved the pointer), {} re-duplications",
            now.saturating_duration_since(self.since).as_secs_f64(),
            self.timeouts,
            self.updates_without_picture,
            self.pointer_only_updates,
            self.duplicated_again
        ))
    }
}

#[derive(Default)]
struct DxgiPointerState {
    visible: bool,
    at: (i32, i32),
    image: Option<DxgiCursorImage>,
    shape_buffer: Vec<u8>,
    /// 지금 모양의 핫스팟(그림 왼쪽 위에서) — 영상 합성은 쓰지 않고 모양 전송(`take_cursor_shape`)만 쓴다.
    hot_spot: (i32, i32),
    /// 모양이 바뀐 뒤 아직 내보내지 않았다.
    shape_unsent: bool,
    /// 포인터 위치 정보를 한 번이라도 받았다 — 받기 전의 `visible = false` 는 숨은 것이 아니라 모르는 것이다.
    known: bool,
    /// 숨음 표지(§10-P)를 내보냈고 아직 다시 보이지 않았다.
    hidden_sent: bool,
}

impl DxgiPointerState {
    /// 다음 프레임 앞에 실을 커서 태그. 숨으면(다른 모니터로 나간 것 포함) 숨음 표지를 한 번, 다시 보이면 지금 모양을 다시 싣는다 —
    /// 뷰어는 숨음을 받고 포인터를 작은 점으로 바꿔 두었다.
    fn take_cursor_tag(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        if !self.visible {
            if !self.known || self.hidden_sent {
                return None;
            }
            self.hidden_sent = true;
            return Some(gpv_remote_core::flv::FlvCursorShape::hidden());
        }
        if std::mem::take(&mut self.hidden_sent) {
            self.shape_unsent = true;
        }
        if !self.shape_unsent {
            return None;
        }
        self.shape_unsent = false;
        dxgi_cursor_shape(self.image.as_ref()?, self.hot_spot)
    }
}

/// 한 출력의 복제와 "커서를 섞은 지금 화면"(`composed`). 장치는 그 출력의 어댑터 것이다 — 하이브리드 GPU 에서 다른 어댑터의 장치로는
/// 복제가 안 되고(DXGI_ERROR_UNSUPPORTED), MFT 도 같은 어댑터의 것을 골라야 텍스처를 넘길 수 있다(§9).
struct DxgiDesktopDuplication {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// false = GPU 가 없는 PC 의 소프트웨어 렌더러 장치 — 비디오 프로세서가 없어 축소를 CPU 가 한다(`DxgiBgraSource`).
    has_video_processor: bool,
    output: IDXGIOutput1,
    /// `DXGI_ERROR_ACCESS_LOST` 뒤 다시 복제하는 동안만 None — 같은 출력의 복제를 새로 만들려면 먼저 놓아야 한다.
    duplication: Option<IDXGIOutputDuplication>,
    /// 복제한 화면 그대로(커서 없음). 마우스만 움직인 갱신은 이 위에 커서를 다시 얹는다.
    screen: ID3D11Texture2D,
    composed: ID3D11Texture2D,
    surface: (u32, u32),
    rotation: DxgiSurfaceRotation,
    adapter_luid: LUID,
    /// 권한 입력 중계가 띄운 SYSTEM 캡쳐 자식이다 — 보안 데스크톱 · 잠금 화면에서도 미리 끝내지 않는다(부록 D-7).
    runs_as_system: bool,
    /// SYSTEM 캡쳐를 열 때 세션이 잠겨 있었다(`dxgi_idle_end`). 사용자 토큰 캡쳐는 쓰지 않는다.
    system_locked_at_open: bool,
    /// 마지막으로 `dxgi_idle_end` 를 잰 때.
    idle_checked_at: Instant,
    idle: DxgiIdleDiagnosis,
    has_picture: bool,
    /// false = `--no-cursor`(§10-P) — 커서를 섞지 않고, 포인터가 움직인 것만으로는 새 그림을 내지 않는다(그릴 것이 없다 — 비트레이트를
    /// 아낀다). 모양 · 숨음 수집은 그대로다.
    draws_cursor: bool,
    pointer: DxgiPointerState,
    cursor_staging: Option<((u32, u32), ID3D11Texture2D)>,
    cursor_region: Vec<u8>,
}

fn create_dxgi_texture(device: &ID3D11Device, (width, height): (u32, u32), format: DXGI_FORMAT, usage: D3D11_USAGE, bind: D3D11_BIND_FLAG, cpu_read: bool) -> windows::core::Result<ID3D11Texture2D> {
    let description = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: usage,
        BindFlags: bind.0 as u32,
        CPUAccessFlags: if cpu_read { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&description, None, Some(&mut texture))? };
    texture.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))
}

impl DxgiDesktopDuplication {
    /// `output_size` 는 `--size` — 이 출력의 지금 모드에서 나온 크기여야 한다(아니면 `CAPTURE_EXIT_SOURCE_CHANGED`).
    fn open(adapter_index: u32, output_index: u32, output_size: (u32, u32), draws_cursor: bool) -> Result<Self, i32> {
        let open_failed = |what: &str, error: windows::core::Error| {
            log_dxgi_failure(what, &error);
            dxgi_exit_code_for(error.code(), CAPTURE_EXIT_SOURCE_OPEN_FAILED)
        };
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|error| open_failed("CreateDXGIFactory1", error))?;
        let adapter = unsafe { factory.EnumAdapters1(adapter_index) }.map_err(|error| open_failed(&format!("display adapter {adapter_index}"), error))?;
        let adapter_luid = unsafe { adapter.GetDesc1() }.map_err(|error| open_failed(&format!("describing display adapter {adapter_index}"), error))?.AdapterLuid;
        let output: IDXGIOutput1 = unsafe { adapter.EnumOutputs(output_index) }
            .and_then(|output| output.cast())
            .map_err(|error| open_failed(&format!("output {output_index} of display adapter {adapter_index}"), error))?;
        // 잠긴 동안에도 복제는 열리지만 프레임이 한 장도 오지 않는다(2026-12-01 이 개발기 실측: AcquireNextFrame 이 늘 시간 초과) —
        // 첫 프레임 기한까지 기다리지 않고 원본이 거부된 것으로 끝낸다. 중간 무결성 토큰에서 잰 일이다: SYSTEM 캡쳐 자식은 중계가 지금의
        // 입력 데스크톱에 띄웠고, 잠긴 세션의 Default 데스크톱도 SYSTEM 이면 복제된다고 보고 열어 본다(부록 D-7 의 가정 — 실기 확인 대상).
        let runs_as_system = crate::input_relay_windows::this_process_runs_as_system();
        if !runs_as_system && dxgi_screen_is_unavailable() {
            agent_log!("capture: the screen is not available (lock screen, UAC or screen saver)");
            return Err(CAPTURE_EXIT_SOURCE_ACCESS_DENIED);
        }
        // 복제를 만들기 전에 잰다 — 잠기는 중에 열었다면 바뀐 것으로 읽혀 한 번 더 다시 뜰 뿐이다.
        let system_locked_at_open = runs_as_system && windows_session_is_locked();
        let (mut device, mut context) = (None, None);
        let mut create_device = |flags| unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                flags,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        // GPU 가 없는 Windows(가상 머신 · 서버의 기본 디스플레이 어댑터)는 VIDEO_SUPPORT 를 단 11.x 장치를 만들지 못한다 — 접속하자마자
        // "화면 캡처 실패"로 끝났다(2026-12-08 Hyper-V VM 실기: DXGI_ERROR_UNSUPPORTED). 그 플래그를 빼면 소프트웨어 렌더러 장치가 나온다.
        let has_video_processor = match create_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
            Err(error) if error.code() == DXGI_ERROR_UNSUPPORTED => {
                agent_log!("capture: display adapter {adapter_index} gives no video-capable Direct3D device (no GPU?) — using a plain one and scaling on the CPU");
                create_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT).map_err(|error| open_failed("D3D11CreateDevice without video support", error))?;
                false
            }
            created => {
                created.map_err(|error| open_failed("D3D11CreateDevice", error))?;
                true
            }
        };
        let (Some(device), Some(context)) = (device, context) else {
            agent_log!("capture: D3D11CreateDevice returned no device");
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        };
        // MFT 는 자기 스레드에서 같은 장치 · 즉시 컨텍스트를 쓴다 — 보호를 켜지 않으면 커서 섞기의 Map 과 인코더가 컨텍스트를 동시에 만진다.
        let multithread: ID3D11Multithread = device.cast().map_err(|error| open_failed("ID3D11Multithread", error))?;
        // 돌려주는 값은 이전 설정이다(실패를 알리지 않는다).
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
        let duplication = unsafe { output.DuplicateOutput(&device) }.map_err(|error| open_failed("DuplicateOutput", error))?;
        let description = unsafe { duplication.GetDesc() };
        let surface = (description.ModeDesc.Width, description.ModeDesc.Height);
        let rotation = DxgiSurfaceRotation::from_dxgi(description.Rotation);
        let desktop = rotation.desktop_size(surface);
        if !dxgi_output_size_fits_desktop(output_size, desktop) {
            agent_log!("capture: output {output_index} of adapter {adapter_index} is {}x{} now, which does not give a {}x{} picture", desktop.0, desktop.1, output_size.0, output_size.1);
            return Err(CAPTURE_EXIT_SOURCE_CHANGED);
        }
        let create = |usage, bind, cpu_read| create_dxgi_texture(&device, surface, DXGI_FORMAT_B8G8R8A8_UNORM, usage, bind, cpu_read);
        let screen = create(D3D11_USAGE_DEFAULT, D3D11_BIND_FLAG(0), false).map_err(|error| open_failed("the screen texture", error))?;
        let composed = create(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, false).map_err(|error| open_failed("the composed texture", error))?;
        Ok(Self {
            device,
            context,
            has_video_processor,
            output,
            duplication: Some(duplication),
            screen,
            composed,
            surface,
            rotation,
            adapter_luid,
            runs_as_system,
            system_locked_at_open,
            idle_checked_at: Instant::now(),
            idle: DxgiIdleDiagnosis::new(Instant::now()),
            has_picture: false,
            draws_cursor,
            pointer: DxgiPointerState::default(),
            cursor_staging: None,
            cursor_region: Vec::new(),
        })
    }

    /// `until` 까지 화면 · 커서가 바뀌기를 기다린다. Ok(true) = 바뀌었다(`compose` 로 그림을 만든다), Ok(false) = 그때까지 그대로다.
    fn wait_for_change(&mut self, until: Instant) -> Result<bool, i32> {
        if self.acquire_change(until)? {
            self.idle = DxgiIdleDiagnosis::new(Instant::now());
            return Ok(true);
        }
        self.end_if_the_screen_moved_away()?;
        Ok(false)
    }

    /// 새 그림 없이 돌아올 때마다(시간 초과뿐 아니라 그림 없는 갱신 · 다시 복제 뒤에도) 일정 간격으로 잰다 — 0.95.16 판은 시간 초과에서만 재서,
    /// 잠긴 뒤 시간 초과가 한 번도 오지 않은 VM 에서 이 검사가 돌지 않았다(0.95.17 VM: 주 스레드가 매번 장 간격 sleep 에 있었다).
    /// 열려 있던 복제도 잠긴 동안에는 갱신이 끊긴다 — 그대로 두면 풀린 뒤에도 그 복제가 다시 프레임을 줄지 재지 못했다. 끝내고 감독 루프가
    /// 데스크톱이 돌아오면 다시 띄운다(ffmpeg 때와 같은 동선).
    fn end_if_the_screen_moved_away(&mut self) -> Result<(), i32> {
        let now = Instant::now();
        if let Some(line) = self.idle.report_if_due(now) {
            agent_log!("capture: {line}");
        }
        if !dxgi_idle_check_is_due(self.idle_checked_at, now) {
            return Ok(());
        }
        self.idle_checked_at = now;
        let Some(end) = dxgi_idle_end(self.runs_as_system, self.system_locked_at_open, system_capture_desktop_was_left, windows_session_is_locked, dxgi_screen_is_unavailable) else {
            return Ok(());
        };
        match end {
            DxgiIdleEnd::DesktopLeft => agent_log!("capture: the input desktop moved away from the one this SYSTEM capture runs on"),
            DxgiIdleEnd::LockChanged { locked } => {
                agent_log!("capture: the session was {} after this SYSTEM capture opened; ending so it starts again", if locked { "locked" } else { "unlocked" })
            }
            DxgiIdleEnd::ScreenUnavailable => agent_log!("capture: the screen became unavailable (lock screen, UAC or screen saver)"),
        }
        Err(end.exit_code())
    }

    /// Ok(true) = 새 그림(또는 커서만 바뀐 장), Ok(false) = 아직 없다.
    fn acquire_change(&mut self, until: Instant) -> Result<bool, i32> {
        let Some(duplication) = self.duplication.clone() else { return self.duplicate_again().map(|()| false) };
        let timeout_ms = until.saturating_duration_since(Instant::now()).as_millis().min(u128::from(u32::MAX)) as u32;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        if let Err(error) = unsafe { duplication.AcquireNextFrame(timeout_ms, &mut info, &mut resource) } {
            return match error.code() {
                DXGI_ERROR_WAIT_TIMEOUT => {
                    self.idle.timeouts += 1;
                    Ok(false)
                }
                DXGI_ERROR_ACCESS_LOST => self.duplicate_again().map(|()| false),
                code => {
                    log_dxgi_failure("AcquireNextFrame", &error);
                    Err(dxgi_exit_code_for(code, CAPTURE_EXIT_ENCODE_FAILED))
                }
            };
        }
        let changed = self.take_frame(&duplication, &info, resource);
        // 프레임을 쥔 채로 두면 다음 갱신이 쌓이지 않는다 — 그림은 이미 `screen` 에 옮겼다.
        if let Err(error) = unsafe { duplication.ReleaseFrame() } {
            if error.code() == DXGI_ERROR_ACCESS_LOST {
                return self.duplicate_again().map(|()| false);
            }
            log_dxgi_failure("ReleaseFrame", &error);
            return Err(dxgi_exit_code_for(error.code(), CAPTURE_EXIT_ENCODE_FAILED));
        }
        if changed == Ok(false) {
            self.idle.updates_without_picture += 1;
            if info.LastPresentTime == 0 && info.LastMouseUpdateTime != 0 {
                self.idle.pointer_only_updates += 1;
            }
        }
        changed
    }

    fn take_frame(&mut self, duplication: &IDXGIOutputDuplication, info: &DXGI_OUTDUPL_FRAME_INFO, resource: Option<IDXGIResource>) -> Result<bool, i32> {
        let mut changed = false;
        if info.LastMouseUpdateTime != 0 {
            let visible = info.PointerPosition.Visible.as_bool();
            let at = (info.PointerPosition.Position.x, info.PointerPosition.Position.y);
            // 보임 · 숨음이 바뀐 것은 그리지 않아도 새 장을 낸다 — 숨음 · 모양 태그는 프레임 앞에만 실린다
            changed |= visible != self.pointer.visible || (self.draws_cursor && visible && at != self.pointer.at);
            self.pointer.visible = visible;
            self.pointer.at = at;
            self.pointer.known = true;
        }
        if info.PointerShapeBufferSize > 0 {
            self.pointer.shape_buffer.resize(info.PointerShapeBufferSize as usize, 0);
            let (mut needed, mut shape) = (0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
            let buffer = &mut self.pointer.shape_buffer;
            match unsafe { duplication.GetFramePointerShape(buffer.len() as u32, buffer.as_mut_ptr().cast(), &mut needed, &mut shape) } {
                Ok(()) => match decode_dxgi_pointer_shape(shape.Type, shape.Width, shape.Height, shape.Pitch, buffer) {
                    Some(image) => {
                        self.pointer.image = Some(image);
                        self.pointer.hot_spot = (shape.HotSpot.x, shape.HotSpot.y);
                        self.pointer.shape_unsent = true;
                        changed |= self.pointer.visible;
                    }
                    // 지난 모양을 계속 그린다 — 커서가 잠깐 틀린 모양인 것이 화면이 멈추는 것보다 낫다.
                    None => agent_log!("capture: a pointer shape of type {} ({}x{}, pitch {}) was not understood", shape.Type, shape.Width, shape.Height, shape.Pitch),
                },
                Err(error) => log_dxgi_failure("GetFramePointerShape", &error),
            }
        }
        if info.LastPresentTime != 0 {
            let Some(resource) = resource else {
                agent_log!("capture: a frame with a new picture carried no texture");
                return Err(CAPTURE_EXIT_ENCODE_FAILED);
            };
            let texture: ID3D11Texture2D = resource.cast().map_err(|error| {
                log_dxgi_failure("reading the duplicated texture", &error);
                CAPTURE_EXIT_ENCODE_FAILED
            })?;
            let mut description = D3D11_TEXTURE2D_DESC::default();
            unsafe { texture.GetDesc(&mut description) };
            if (description.Width, description.Height) != self.surface {
                agent_log!("capture: the duplicated picture is {}x{}, not the {}x{} mode it was opened with", description.Width, description.Height, self.surface.0, self.surface.1);
                return Err(CAPTURE_EXIT_SOURCE_CHANGED);
            }
            unsafe { self.context.CopyResource(&self.screen, &texture) };
            self.has_picture = true;
            changed = true;
        }
        // 첫 그림이 오기 전의 커서 갱신으로는 낼 그림이 없다.
        Ok(changed && self.has_picture)
    }

    /// 바뀐 뒤 아직 내보내지 않은 모양(커서가 이 출력에 보일 때만), 또는 숨음 표지(`DxgiPointerState::take_cursor_tag`).
    fn take_cursor_shape(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        self.pointer.take_cursor_tag()
    }

    fn duplicate_again(&mut self) -> Result<(), i32> {
        self.duplication = None;
        let mut last_error = None;
        for attempt in 0..DXGI_DUPLICATE_AGAIN_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(DXGI_DUPLICATE_AGAIN_INTERVAL);
            }
            match unsafe { self.output.DuplicateOutput(&self.device) } {
                Ok(duplication) => {
                    let description = unsafe { duplication.GetDesc() };
                    let (surface, rotation) = ((description.ModeDesc.Width, description.ModeDesc.Height), DxgiSurfaceRotation::from_dxgi(description.Rotation));
                    if (surface, rotation) != (self.surface, self.rotation) {
                        agent_log!("capture: the output's mode changed from {}x{} {:?} to {}x{} {rotation:?}", self.surface.0, self.surface.1, self.rotation, surface.0, surface.1);
                        return Err(CAPTURE_EXIT_SOURCE_CHANGED);
                    }
                    self.duplication = Some(duplication);
                    self.idle.duplicated_again += 1;
                    return Ok(());
                }
                Err(error) => last_error = Some(error),
            }
        }
        let error = last_error.expect("at least one attempt was made");
        log_dxgi_failure(&format!("duplicating the output again after its access was lost ({DXGI_DUPLICATE_AGAIN_ATTEMPTS} attempts)"), &error);
        Err(dxgi_exit_code_for(error.code(), CAPTURE_EXIT_SOURCE_CHANGED))
    }

    /// `composed` = 지금 화면 + 커서. 커서 사각형만 CPU 로 읽어 섞고 되올린다 — 셰이더(HLSL 컴파일 의존)를 쓰지 않는다(§3.1).
    fn compose(&mut self) -> Result<(), i32> {
        unsafe { self.context.CopyResource(&self.composed, &self.screen) };
        let (true, true, Some(cursor)) = (self.draws_cursor, self.pointer.visible, &self.pointer.image) else { return Ok(()) };
        let Some(rect) = dxgi_cursor_rect_on_surface(self.surface, self.rotation, (cursor.width, cursor.height), self.pointer.at) else { return Ok(()) };
        let size = (rect.width(), rect.height());
        if !matches!(&self.cursor_staging, Some(((width, height), _)) if *width >= size.0 && *height >= size.1) {
            let staging = create_dxgi_texture(&self.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_USAGE_STAGING, D3D11_BIND_FLAG(0), true).map_err(|error| {
                log_dxgi_failure("the cursor staging texture", &error);
                CAPTURE_EXIT_ENCODE_FAILED
            })?;
            self.cursor_staging = Some((size, staging));
        }
        let Some((_, staging)) = &self.cursor_staging else { unreachable!("the staging texture was just made") };
        let region_box = D3D11_BOX { left: rect.left, top: rect.top, front: 0, right: rect.right, bottom: rect.bottom, back: 1 };
        let row_bytes = size.0 as usize * 4;
        self.cursor_region.resize(row_bytes * size.1 as usize, 0);
        unsafe {
            self.context.CopySubresourceRegion(staging, 0, 0, 0, 0, &self.screen, 0, Some(&region_box));
            read_dxgi_staging_rows(&self.context, staging, row_bytes, size.1 as usize, &mut self.cursor_region)?;
        }
        blend_dxgi_cursor_into_region(&mut self.cursor_region, rect, self.surface, self.rotation, cursor, self.pointer.at);
        unsafe { self.context.UpdateSubresource(&self.composed, 0, Some(&region_box), self.cursor_region.as_ptr().cast(), row_bytes as u32, 0) };
        Ok(())
    }
}

/// 스테이징 텍스처의 왼쪽 위 `rows` 줄 × `row_bytes` 를 `into` 로 빽빽하게 옮긴다(드라이버의 행 간격은 더 넓을 수 있다).
unsafe fn read_dxgi_staging_rows(context: &ID3D11DeviceContext, staging: &ID3D11Texture2D, row_bytes: usize, rows: usize, into: &mut [u8]) -> Result<(), i32> {
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    if let Err(error) = context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) {
        log_dxgi_failure("mapping a staging texture", &error);
        return Err(CAPTURE_EXIT_ENCODE_FAILED);
    }
    for row in 0..rows {
        let source = std::slice::from_raw_parts((mapped.pData as *const u8).add(row * mapped.RowPitch as usize), row_bytes);
        into[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(source);
    }
    context.Unmap(staging, 0);
    Ok(())
}

// ───────────────────────── 비디오 프로세서 ─────────────────────────

/// `composed`(복제 표면 크기의 BGRA) → 내보낼 크기의 NV12(하드웨어 경로) 또는 BGRA(소프트웨어 경로). 회전도 여기서 세운다.
struct DxgiVideoProcessor {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_view: ID3D11VideoProcessorInputView,
}

impl DxgiVideoProcessor {
    fn open(duplication: &DxgiDesktopDuplication, output_size: (u32, u32), fps: u32, output_format: DXGI_FORMAT) -> Result<Self, i32> {
        let failed = |what: &str, error: windows::core::Error| {
            log_dxgi_failure(what, &error);
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        };
        let video_device: ID3D11VideoDevice = duplication.device.cast().map_err(|error| failed("ID3D11VideoDevice", error))?;
        let video_context: ID3D11VideoContext = duplication.context.cast().map_err(|error| failed("ID3D11VideoContext", error))?;
        let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: duplication.surface.0,
            InputHeight: duplication.surface.1,
            OutputFrameRate: rate,
            OutputWidth: output_size.0,
            OutputHeight: output_size.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let enumerator = unsafe { video_device.CreateVideoProcessorEnumerator(&content) }.map_err(|error| failed("CreateVideoProcessorEnumerator", error))?;
        let supports = |format: DXGI_FORMAT, flag: i32| unsafe { enumerator.CheckVideoProcessorFormat(format) }.is_ok_and(|flags| flags & flag as u32 != 0);
        if !supports(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0) || !supports(output_format, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0) {
            agent_log!("capture: the video processor of this adapter cannot turn BGRA into {output_format:?}");
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        }
        if duplication.rotation != DxgiSurfaceRotation::Identity {
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            unsafe { enumerator.GetVideoProcessorCaps(&mut caps) }.map_err(|error| failed("GetVideoProcessorCaps", error))?;
            if caps.FeatureCaps & D3D11_VIDEO_PROCESSOR_FEATURE_CAPS_ROTATION.0 as u32 == 0 {
                agent_log!("capture: this output is rotated {:?} and the adapter's video processor cannot rotate", duplication.rotation);
                return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
            }
        }
        let processor = unsafe { video_device.CreateVideoProcessor(&enumerator, 0) }.map_err(|error| failed("CreateVideoProcessor", error))?;
        // 색 공간 비트(D3D11_VIDEO_PROCESSOR_COLOR_SPACE): 0 = RGB 전범위(0-255). NV12 출력은 YCbCr_Matrix(비트 2) = BT.709,
        // Nominal_Range(비트 4..5) = 1(16-235) — MFT 의 입력 형식(MF_MT_YUV_MATRIX · NOMINAL_RANGE)과 같게 적는다(§4 · §8 의 색 막대 실측).
        let output_color_space = if output_format == DXGI_FORMAT_NV12 { (1 << 2) | (1 << 4) } else { 0 };
        unsafe {
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
            video_context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: output_color_space });
            // 자동 처리(잡음 제거 · 경계 강화 등)가 글자를 뭉갠다.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            video_context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            if duplication.rotation != DxgiSurfaceRotation::Identity {
                video_context.VideoProcessorSetStreamRotation(&processor, 0, true, duplication.rotation.video_processor_rotation());
            }
        }
        let input_description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut input_view = None;
        unsafe { video_device.CreateVideoProcessorInputView(&duplication.composed, &enumerator, &input_description, Some(&mut input_view)) }
            .map_err(|error| failed("CreateVideoProcessorInputView", error))?;
        let input_view = input_view.ok_or(CAPTURE_EXIT_SOURCE_OPEN_FAILED)?;
        Ok(Self { video_device, video_context, enumerator, processor, input_view })
    }

    fn output_view(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView, i32> {
        let description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let mut view = None;
        unsafe { self.video_device.CreateVideoProcessorOutputView(texture, &self.enumerator, &description, Some(&mut view)) }.map_err(|error| {
            log_dxgi_failure("CreateVideoProcessorOutputView", &error);
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        })?;
        view.ok_or(CAPTURE_EXIT_SOURCE_OPEN_FAILED)
    }

    fn convert(&self, output: &ID3D11VideoProcessorOutputView) -> Result<(), i32> {
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(Some(self.input_view.clone())), ..Default::default() };
        let converted = unsafe { self.video_context.VideoProcessorBlt(&self.processor, output, 0, std::slice::from_ref(&stream)) };
        // 구조체가 쥔 참조는 손으로 놓는다(ManuallyDrop) — 놓지 않으면 입력 뷰가 장마다 하나씩 샌다.
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        converted.map_err(|error| {
            log_dxgi_failure("VideoProcessorBlt", &error);
            CAPTURE_EXIT_ENCODE_FAILED
        })
    }
}

// ───────────────────────── 하드웨어 경로: NV12 → MFT ─────────────────────────

/// 정지 직후 화질 보정 장을 몇 장 더 넣을지. 아무 변화에나 채우지 않는다 — 깜빡이는 커서(0.5초마다 작은 장)에도 60장씩 보내면 호스트
/// 인코더와 뷰어가 쉬지 못한다. 실제 변화 장의 출력이 무거웠을 때(상한에 눌렸을 때)만 채우고, 가벼운 장은 남은 수를 그대로 둔다 —
/// 스크롤의 마지막 장은 가벼워도 흐리다(측정: 2.8KB 에 22.7dB).
#[derive(Debug)]
pub(crate) struct DxgiStillRefine {
    remaining: u32,
    heavy_bytes: usize,
    /// 넣었지만 출력 크기를 아직 받지 못한 장(true = 실제 화면 변화, false = 보정 장). MFT 는 넣은 순서대로 낸다(B 프레임 없음 — §8).
    /// 장을 버리는 MFT 를 만나면 짝이 한 칸 밀린다 — 그래도 보정 장의 큰 출력이 실제 장으로 읽혀 한 번 더 채울 뿐이고, 수렴한 뒤의 장은
    /// 가벼워 저절로 멎는다.
    in_flight: VecDeque<bool>,
}

impl DxgiStillRefine {
    pub(crate) fn new(mean_frame_bytes: usize) -> Self {
        Self { remaining: 0, heavy_bytes: mean_frame_bytes / DXGI_STILL_REFINE_HEAVY_DIVISOR, in_flight: VecDeque::new() }
    }

    pub(crate) fn on_submitted(&mut self, real_change: bool) {
        self.in_flight.push_back(real_change);
        if !real_change {
            self.remaining = self.remaining.saturating_sub(1);
        }
    }

    pub(crate) fn on_output(&mut self, bytes: usize) {
        if self.in_flight.pop_front() == Some(true) && bytes >= self.heavy_bytes {
            self.remaining = DXGI_STILL_REFINE_FRAMES;
        }
    }

    pub(crate) fn wants_refine(&self) -> bool {
        self.remaining > 0
    }
}

/// `--source dxgi:… --encoder mf-hw`. 돌려주는 값이 종료 코드다.
pub(crate) fn run_dxgi_capture_with_hardware_h264(adapter_index: u32, output_index: u32, request: &NativeCaptureArgs) -> i32 {
    match capture_dxgi_with_hardware_h264(adapter_index, output_index, request) {
        Ok(never) => match never {},
        Err(code) => code,
    }
}

fn capture_dxgi_with_hardware_h264(adapter_index: u32, output_index: u32, request: &NativeCaptureArgs) -> Result<std::convert::Infallible, i32> {
    let output_size = (request.width, request.height);
    let mut duplication = DxgiDesktopDuplication::open(adapter_index, output_index, output_size, !request.no_cursor)?;
    if !duplication.has_video_processor {
        // GPU 없는 어댑터에는 하드웨어 H.264 도 없다 — 인코더 실패(24)로 끝내야 감독 루프가 화면 깨우기 재시도 없이 OpenH264 로 간다.
        // 영상 프로세서를 열다 실패하면 원본 실패(21)라 꺼진 화면으로 보고 1초를 더 썼다(0.95.8 VM: 첫 키프레임 ~1초 늦음)
        agent_log!("capture: display adapter {adapter_index} has no video processor — no hardware H.264 here");
        return Err(CAPTURE_EXIT_ENCODER_OPEN_FAILED);
    }
    let processor = DxgiVideoProcessor::open(&duplication, output_size, request.fps, DXGI_FORMAT_NV12)?;
    let mut ring = Vec::with_capacity(DXGI_NV12_RING_SLOTS);
    for _ in 0..DXGI_NV12_RING_SLOTS {
        let texture = create_dxgi_texture(&duplication.device, output_size, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, false).map_err(|error| {
            log_dxgi_failure("an NV12 texture", &error);
            CAPTURE_EXIT_SOURCE_OPEN_FAILED
        })?;
        let view = processor.output_view(&texture)?;
        ring.push((texture, view));
    }
    let mut encoder =
        crate::h264_mf_windows::MfHardwareH264Encoder::open(duplication.adapter_luid, &duplication.device, output_size, request.fps, request.max_kbps, std::io::stdout())
            .map_err(|problem| {
                agent_log!("capture: {problem}");
                CAPTURE_EXIT_ENCODER_OPEN_FAILED
            })?;
    // 출력 태그는 인코더 이벤트 스레드가 쓴다 — 모양은 그쪽 writer 의 받는 칸에 넣어 다음 출력 앞에 실린다.
    let cursor_shapes = encoder.cursor_shape_inbox();
    let frame_interval = Duration::from_secs(1) / request.fps;
    let started = Instant::now();
    let (mut due, mut last_ts_ms, mut next_slot) = (started, None::<u32>, 0);
    let mut stats = crate::native_capture::CaptureLoopStats::new(started);
    let mut refine = DxgiStillRefine::new(encoder.mean_frame_bytes());
    loop {
        if let Some(line) = stats.report_if_due(Instant::now()) {
            agent_log!("capture: {line}");
        }
        // MFT 는 한 번에 한 장만 받는다(출력 뒤에야 다음 입력을 청한다 — §8). 기다리는 동안 Desktop Duplication 이 갱신을 모아 두므로,
        // 청한 뒤에 잡는 그림이 곧 "가장 새 그림"이다.
        encoder.wait_for_input_request()?;
        while let Some(bytes) = encoder.take_output_bytes() {
            refine.on_output(bytes);
        }
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        }
        // 화면이 멈춰 있으면 내지 않는다 — 하드웨어 MFT 는 뒤따르는 입력 없이도 마지막 장을 내놓는다(§8: 10/10). 다만 상한에 눌린 장
        // 뒤에는 이 눈금까지 변화가 없으면 보정 장을 넣는다(`DxgiStillRefine`) — Desktop Duplication 이 갱신을 모아 두므로 눈금에서 한 번
        // 보는 것으로 충분하다.
        let changed = loop {
            if refine.wants_refine() {
                break duplication.wait_for_change(Instant::now())?;
            }
            if duplication.wait_for_change(Instant::now() + DXGI_IDLE_WAKE)? {
                break true;
            }
            encoder.check_still_running()?;
            // ponytail: 출력보다 입력을 먼저 청하는 MFT 라면 무거운 장의 크기가 여기서야 와 보정이 이 간격(최대 250ms)만큼 늦는다.
            while let Some(bytes) = encoder.take_output_bytes() {
                refine.on_output(bytes);
            }
        };
        due = crate::native_capture::next_capture_due(due, Instant::now(), frame_interval);
        // FLV 타임스탬프는 32비트 ms 다(49일 뒤 되돌아간다 — 파서도 같은 폭). 뷰어의 디코더는 장마다 다른 값을 요구한다.
        let captured_ms = started.elapsed().as_millis() as u32;
        let ts_ms = last_ts_ms.map_or(captured_ms, |last| captured_ms.max(last.wrapping_add(1)));
        last_ts_ms = Some(ts_ms);
        if !changed {
            // 마지막으로 인코딩한 슬롯을 compose · convert 없이 다시 넣는다. 링은 비디오 프로세서가 MFT 가 아직 읽는 텍스처에 쓰지 않게
            // 돌리는 것이다 — 이 장은 아무것도 쓰지 않고, 다음 실제 장은 여전히 `next_slot`(이 슬롯이 아니다)에 쓴다.
            let (texture, _) = &ring[(next_slot + ring.len() - 1) % ring.len()];
            encoder.encode_texture(texture, ts_ms)?;
            refine.on_submitted(false);
            stats.on_refine();
            continue;
        }
        let capture_started = Instant::now();
        duplication.compose()?;
        if let Some(shape) = duplication.take_cursor_shape() {
            cursor_shapes.put(shape);
        }
        let (texture, view) = &ring[next_slot];
        next_slot = (next_slot + 1) % ring.len();
        processor.convert(view)?;
        let encode_started = Instant::now();
        encoder.encode_texture(texture, ts_ms)?;
        refine.on_submitted(true);
        // 하드웨어 인코더는 출력을 직접 stdout 에 쓴다 — 바이트 수는 장이 나온 뒤에야 오고(`take_output_bytes`) 보정 판단에만 쓴다.
        stats.on_frame(encode_started - capture_started, encode_started.elapsed(), None);
    }
}

// ───────────────────────── 소프트웨어 경로: BGRA → CPU ─────────────────────────

/// `--source dxgi:… --encoder mf-sw · openh264` 의 원본. 내보낼 크기의 BGRA 를 스테이징으로 읽어 낸다 — 축소는 GPU 가 하고, 비디오
/// 프로세서가 없는 장치(GPU 없는 PC)에서만 CPU 가 한다.
pub(crate) struct DxgiBgraSource {
    duplication: DxgiDesktopDuplication,
    scaler: DxgiBgraScaler,
    /// CPU 축소면 복제 표면 크기, 그 밖은 내보낼 크기.
    staging: ID3D11Texture2D,
    staging_size: (u32, u32),
    /// 스테이징에서 읽은 화소(u32 하나 = 한 점 — CPU 축소기가 그 단위로 받는다).
    staged: Vec<u32>,
}

enum DxgiBgraScaler {
    /// 크기도 방향도 그대로 — `composed` 를 바로 스테이징에 복사한다.
    None,
    Gpu(DxgiVideoProcessor, ID3D11Texture2D, ID3D11VideoProcessorOutputView),
    /// 축소기와 줄인 그림.
    Cpu(BgraBoxScaler, Vec<u32>),
}

impl DxgiBgraSource {
    pub(crate) fn open(adapter_index: u32, output_index: u32, request: &NativeCaptureArgs) -> Result<Self, i32> {
        let output_size = (request.width, request.height);
        let duplication = DxgiDesktopDuplication::open(adapter_index, output_index, output_size, !request.no_cursor)?;
        let texture = |size, usage, bind, cpu_read, what: &str| {
            create_dxgi_texture(&duplication.device, size, DXGI_FORMAT_B8G8R8A8_UNORM, usage, bind, cpu_read).map_err(|error| {
                log_dxgi_failure(what, &error);
                CAPTURE_EXIT_SOURCE_OPEN_FAILED
            })
        };
        let unrotated = duplication.rotation == DxgiSurfaceRotation::Identity;
        let scaler = if output_size == duplication.surface && unrotated {
            DxgiBgraScaler::None
        } else if duplication.has_video_processor {
            let processor = DxgiVideoProcessor::open(&duplication, output_size, request.fps, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            let scaled = texture(output_size, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, false, "the scaled BGRA texture")?;
            let view = processor.output_view(&scaled)?;
            DxgiBgraScaler::Gpu(processor, scaled, view)
        } else if unrotated {
            let (width, height) = duplication.surface;
            DxgiBgraScaler::Cpu(BgraBoxScaler::new(width, height, output_size.0, output_size.1), vec![0; output_size.0 as usize * output_size.1 as usize])
        } else {
            // ponytail: CPU 경로는 돌리지 않는다 — GPU 없는 PC 에 세로로 돌린 모니터가 나오면 축소 앞에 회전을 넣는다.
            agent_log!("capture: this output is rotated {:?} and the adapter has no video processor to turn it", duplication.rotation);
            return Err(CAPTURE_EXIT_SOURCE_OPEN_FAILED);
        };
        let staging_size = if matches!(scaler, DxgiBgraScaler::Cpu(..)) { duplication.surface } else { output_size };
        let staging = texture(staging_size, D3D11_USAGE_STAGING, D3D11_BIND_FLAG(0), true, "the BGRA staging texture")?;
        let staged = vec![0; staging_size.0 as usize * staging_size.1 as usize];
        Ok(Self { duplication, scaler, staging, staging_size, staged })
    }
}

impl CaptureBgraSource for DxgiBgraSource {
    // 부르지 않는 동안의 변화는 잃지 않는다 — DXGI 가 AcquireNextFrame 사이의 갱신을 쌓아 두고 `take_frame` 이 화면 전체를 복사한다(gsc 가 몫을 기다리는 동안).
    fn next_frame(&mut self, wait_until: Instant) -> Result<Option<&[u8]>, i32> {
        if !self.duplication.wait_for_change(wait_until)? {
            return Ok(None);
        }
        self.duplication.compose()?;
        let context = &self.duplication.context;
        match &self.scaler {
            DxgiBgraScaler::Gpu(processor, scaled, view) => {
                processor.convert(view)?;
                unsafe { context.CopyResource(&self.staging, scaled) };
            }
            DxgiBgraScaler::None | DxgiBgraScaler::Cpu(..) => unsafe { context.CopyResource(&self.staging, &self.duplication.composed) },
        }
        let (row_bytes, rows) = (self.staging_size.0 as usize * 4, self.staging_size.1 as usize);
        // SAFETY: u32 화소 버퍼를 바이트로 채운다 — 길이는 화소 수 × 4 이고 u32 은 어느 바이트 배치든 유효하다.
        let staged_bytes = unsafe { std::slice::from_raw_parts_mut(self.staged.as_mut_ptr().cast::<u8>(), self.staged.len() * 4) };
        unsafe { read_dxgi_staging_rows(context, &self.staging, row_bytes, rows, staged_bytes)? };
        let pixels: &[u32] = match &mut self.scaler {
            DxgiBgraScaler::Cpu(scaler, scaled) => {
                scaler.scale(&self.staged, scaled);
                scaled
            }
            DxgiBgraScaler::None | DxgiBgraScaler::Gpu(..) => &self.staged,
        };
        // SAFETY: u32 화소를 바이트로 읽기만 한다 — 길이는 화소 수 × 4.
        Ok(Some(unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len() * 4) }))
    }

    fn take_cursor_shape(&mut self) -> Option<gpv_remote_core::flv::FlvCursorShape> {
        self.duplication.take_cursor_shape()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
