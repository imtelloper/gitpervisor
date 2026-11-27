//! 정규화 좌표(0~65535, 캡쳐 중인 디스플레이 기준) → 호스트 OS 좌표, 그리고 휠 단계 누적(설계서 §7.3).
//!
//! 이 함수들은 **받은 사각형이 맞다고 믿는다.** Windows 도우미가 Per-Monitor DPI 인식을 선언하지 않으면
//! 사각형 자체가 가상화된 값으로 들어오는데, 그것은 여기서 잡지 못한다 — 실기(네 모서리 클릭)로 본다.

/// 가상 데스크톱 위의 사각형 — 물리 픽셀. 주 모니터 왼쪽·위쪽 모니터는 원점이 음수다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopPixelRect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

const NORMALIZED_MAX: i64 = 65535;

/// 0 → 첫 칸, 65535 → 마지막 칸(extent - 1). 결과는 언제나 [0, extent - 1] 안이다.
fn normalized_to_offset(value: u16, extent: u32) -> i64 {
    let last = i64::from(extent.saturating_sub(1));
    (i64::from(value) * last + NORMALIZED_MAX / 2) / NORMALIZED_MAX
}

pub fn display_pixel_from_normalized(x: u16, y: u16, display: DesktopPixelRect) -> (i32, i32) {
    (
        display.left.saturating_add(normalized_to_offset(x, display.width) as i32),
        display.top.saturating_add(normalized_to_offset(y, display.height) as i32),
    )
}

/// Windows `SendInput` 의 `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` 에 넣는 dx·dy.
/// `VIRTUALDESK` 의 0~65535 는 주 모니터가 아니라 **가상 데스크톱 전체**에 걸리므로 그 원점을 빼야 한다 —
/// 빼지 않으면 원점이 음수인 구성에서 포인터가 왼쪽 모니터로 간다.
/// 환산식은 Chromium remoting 호스트(`remoting/host/input_injector_win.cc`)의 `(x * 65535) / (width - 1)` 과 같다.
pub fn windows_absolute_from_normalized(x: u16, y: u16, display: DesktopPixelRect, virtual_desktop: DesktopPixelRect) -> (i32, i32) {
    let (pixel_x, pixel_y) = display_pixel_from_normalized(x, y, display);
    let to_absolute = |pixel: i32, origin: i32, extent: u32| -> i32 {
        if extent <= 1 {
            return 0;
        }
        let offset = i64::from(pixel) - i64::from(origin);
        (offset * NORMALIZED_MAX / i64::from(extent - 1)).clamp(0, NORMALIZED_MAX) as i32
    };
    (
        to_absolute(pixel_x, virtual_desktop.left, virtual_desktop.width),
        to_absolute(pixel_y, virtual_desktop.top, virtual_desktop.height),
    )
}

/// macOS `CGEventPost` 의 전역 좌표 — **포인트**다. 영상(픽셀)의 크기가 아니라 디스플레이의 포인트
/// 경계(`CGDisplayBounds`)를 넣는다: Retina 에서 픽셀 크기를 넣으면 포인터가 두 배 멀리 간다.
pub fn macos_point_from_normalized(x: u16, y: u16, display_origin: (f64, f64), display_size: (f64, f64)) -> (f64, f64) {
    let along = |value: u16, origin: f64, extent: f64| origin + f64::from(value) / NORMALIZED_MAX as f64 * (extent - 1.0).max(0.0);
    (along(x, display_origin.0, display_size.0), along(y, display_origin.1, display_size.1))
}

/// 포털 `NotifyPointerMotionAbsolute` 의 좌표 — 그 스트림의 픽셀.
pub fn stream_position_from_normalized(x: u16, y: u16, stream_width: u32, stream_height: u32) -> (f64, f64) {
    macos_point_from_normalized(x, y, (0.0, 0.0), (f64::from(stream_width), f64::from(stream_height)))
}

/// 와이어의 휠 단위 — 120 이 한 칸(Windows `WHEEL_DELTA`).
pub const WHEEL_UNITS_PER_STEP: i32 = 120;

/// 칸 단위로만 받는 백엔드(포털의 discrete 축, macOS 의 줄 단위)를 위한 누적기.
/// 트랙패드·고해상도 휠은 한 칸보다 작은 값을 여러 번 보낸다 — 버리면 스크롤이 안 되고, 올리면 너무 빠르다.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WheelStepAccumulator {
    remainder_x: i32,
    remainder_y: i32,
}

impl WheelStepAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// 이번에 내보낼 (가로, 세로) 칸 수. 나머지는 다음 호출로 넘어간다.
    pub fn add(&mut self, dx: i16, dy: i16) -> (i32, i32) {
        let total_x = self.remainder_x + i32::from(dx);
        let total_y = self.remainder_y + i32::from(dy);
        self.remainder_x = total_x % WHEEL_UNITS_PER_STEP;
        self.remainder_y = total_y % WHEEL_UNITS_PER_STEP;
        (total_x / WHEEL_UNITS_PER_STEP, total_y / WHEEL_UNITS_PER_STEP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_origin_virtual_desktop_maps_through_its_origin() {
        // 이 개발기: 가상 데스크톱 8960x3251, 원점 (-2560, 0), 주 모니터 2560x1440(DOCS/screen-capture-design.md §2.3)
        let virtual_desktop = DesktopPixelRect { left: -2560, top: 0, width: 8960, height: 3251 };
        let primary = DesktopPixelRect { left: 0, top: 0, width: 2560, height: 1440 };
        assert_eq!(display_pixel_from_normalized(0, 0, primary), (0, 0));
        assert_eq!(display_pixel_from_normalized(65535, 65535, primary), (2559, 1439));
        // 주 모니터의 왼쪽 위는 0 이 아니다 — 원점을 빼지 않으면 (0, 0) 이 나와 왼쪽 모니터를 찍는다
        assert_eq!(windows_absolute_from_normalized(0, 0, primary, virtual_desktop), (18726, 0));
        assert_eq!(windows_absolute_from_normalized(65535, 65535, primary, virtual_desktop), (37445, 29016));

        // 가상 데스크톱 왼쪽 끝에 붙은 모니터
        let left_monitor = DesktopPixelRect { left: -2560, top: 0, width: 2560, height: 1440 };
        assert_eq!(display_pixel_from_normalized(0, 65535, left_monitor), (-2560, 1439));
        assert_eq!(windows_absolute_from_normalized(0, 0, left_monitor, virtual_desktop), (0, 0));
        assert_eq!(windows_absolute_from_normalized(65535, 0, left_monitor, virtual_desktop), (18719, 0));
    }

    #[test]
    fn mixed_dpi_layouts_use_each_backends_own_units() {
        // Windows: 150% 4K 옆의 100% FHD — 사각형은 배율과 무관하게 물리 픽셀이다
        let virtual_desktop = DesktopPixelRect { left: 0, top: 0, width: 5760, height: 2160 };
        let fhd_at_100 = DesktopPixelRect { left: 3840, top: 0, width: 1920, height: 1080 };
        assert_eq!(display_pixel_from_normalized(65535, 65535, fhd_at_100), (5759, 1079));
        assert_eq!(windows_absolute_from_normalized(65535, 65535, fhd_at_100, virtual_desktop), (65535, 32752));
        assert_eq!(windows_absolute_from_normalized(0, 0, fhd_at_100, virtual_desktop), (43697, 0));

        // macOS: 영상은 2880x1800 픽셀이지만 Retina(2x) 내장 화면의 좌표는 1440x900 포인트다
        let (x, y) = macos_point_from_normalized(65535, 65535, (0.0, 0.0), (1440.0, 900.0));
        assert_eq!((x, y), (1439.0, 899.0));
        // 그 오른쪽에 붙은 1x 외장 모니터의 한가운데
        let (x, y) = macos_point_from_normalized(32768, 32768, (1440.0, 0.0), (1920.0, 1080.0));
        assert!((x - 2399.5).abs() < 0.1 && (y - 539.5).abs() < 0.1, "({x}, {y})");

        assert_eq!(stream_position_from_normalized(65535, 0, 2560, 1440), (2559.0, 0.0));
    }

    #[test]
    fn results_stay_inside_the_display() {
        let display = DesktopPixelRect { left: 100, top: -50, width: 1920, height: 1080 };
        for (x, y) in [(0, 0), (65535, 65535), (1, 65534), (32768, 32767)] {
            let (pixel_x, pixel_y) = display_pixel_from_normalized(x, y, display);
            assert!((100..100 + 1920).contains(&pixel_x) && (-50..-50 + 1080).contains(&pixel_y), "({pixel_x}, {pixel_y})");
        }
        // 낡은 디스플레이 사각형이 가상 데스크톱 밖을 가리켜도 주입 값은 범위를 벗어나지 않는다
        let virtual_desktop = DesktopPixelRect { left: 0, top: 0, width: 1920, height: 1080 };
        let unplugged = DesktopPixelRect { left: 1920, top: -1080, width: 2560, height: 1440 };
        assert_eq!(windows_absolute_from_normalized(65535, 0, unplugged, virtual_desktop), (65535, 0));
        // 크기가 0·1 인 사각형으로 나누지 않는다
        let degenerate = DesktopPixelRect { left: 7, top: 7, width: 0, height: 1 };
        assert_eq!(display_pixel_from_normalized(65535, 65535, degenerate), (7, 7));
        assert_eq!(windows_absolute_from_normalized(65535, 65535, degenerate, degenerate), (0, 0));
    }

    #[test]
    fn two_half_wheel_steps_make_one_step() {
        let mut wheel = WheelStepAccumulator::new();
        assert_eq!(wheel.add(0, 60), (0, 0));
        assert_eq!(wheel.add(0, 60), (0, 1));
        assert_eq!(wheel.add(0, 60), (0, 0));
        // 방향을 바꾸면 쌓인 반 칸이 상쇄된다
        assert_eq!(wheel.add(0, -60), (0, 0));
        assert_eq!(wheel.add(0, -120), (0, -1));
        assert_eq!(wheel.add(-40, 0), (0, 0));
        assert_eq!(wheel.add(-40, 0), (0, 0));
        assert_eq!(wheel.add(-40, 250), (-1, 2));
    }
}
