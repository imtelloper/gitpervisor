//! macOS 의 디스플레이 열거(설계서 §6.8 · §11.3). 영상 크기는 **픽셀**(캡쳐가 내는 크기), 입력 좌표는 **포인트**(`CGDisplayBounds`)다 —
//! Retina 에서 둘이 두 배 차이 난다. 미러링으로 다른 화면을 비추는 디스플레이는 뺀다(같은 그림을 두 번 내놓지 않는다).

use crate::display_layout::LayoutDisplayOutput;
use crate::macos_sys::*;

/// 열거할 디스플레이의 상한 — 이 수보다 많이 꽂힌 Mac 은 없다.
const MACOS_DISPLAYS_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MacDisplay {
    pub(crate) id: CGDirectDisplayID,
    /// 전역 좌표(포인트) — 주 디스플레이의 왼쪽 위가 원점이고 y 는 아래로 는다.
    pub(crate) bounds: CGRect,
    pub(crate) pixel_width: u32,
    pub(crate) pixel_height: u32,
    pub(crate) primary: bool,
}

impl LayoutDisplayOutput for MacDisplay {
    fn is_primary(&self) -> bool {
        self.primary
    }

    fn size(&self) -> (u32, u32) {
        (self.pixel_width, self.pixel_height)
    }

    /// 디스플레이 번호는 같은 모니터가 꽂혀 있는 동안 바뀌지 않는다.
    fn is_same_display(&self, other: &Self) -> bool {
        self.id == other.id
    }

    /// 캡쳐 인자는 번호와 (축소를 정하는) 픽셀 크기다 — 자리 · 주 모니터가 바뀐 것만으로는 다시 띄우지 않는다.
    fn has_same_capture_source(&self, other: &Self) -> bool {
        self.id == other.id && self.pixel_width == other.pixel_width && self.pixel_height == other.pixel_height
    }
}

/// 디스플레이 모드의 픽셀 크기 — 실패하면 포인트 크기로 대신한다(Retina 가 아니면 같다).
fn display_pixel_size(id: CGDirectDisplayID, bounds: CGRect) -> (u32, u32) {
    // SAFETY: Copy 규칙의 모드를 받아 읽고 놓는다. NULL 이면 읽지 않는다.
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if !mode.is_null() {
            let size = (CGDisplayModeGetPixelWidth(mode) as u32, CGDisplayModeGetPixelHeight(mode) as u32);
            CGDisplayModeRelease(mode);
            if size.0 > 0 && size.1 > 0 {
                return size;
            }
        }
    }
    (bounds.size.width.round() as u32, bounds.size.height.round() as u32)
}

/// 켜져 있는 디스플레이. 순서는 OS 가 준 그대로다(주 디스플레이가 먼저 온다). 실패하면 빈 목록 — 세션 가드가 `noDisplay` 를 알린다.
pub(crate) fn enumerate_macos_displays() -> Vec<MacDisplay> {
    let mut ids = [kCGNullDirectDisplay; MACOS_DISPLAYS_MAX];
    let mut count = 0u32;
    // SAFETY: 배열 길이를 상한으로 넘긴다 — OS 는 그 안에만 쓴다.
    let error = unsafe { CGGetActiveDisplayList(MACOS_DISPLAYS_MAX as u32, ids.as_mut_ptr(), &mut count) };
    if error != kCGErrorSuccess {
        agent_log!("the displays could not be listed (CGGetActiveDisplayList error {error})");
        return Vec::new();
    }
    // SAFETY: 인자 없는 질의다.
    let main = unsafe { CGMainDisplayID() };
    ids[..(count as usize).min(MACOS_DISPLAYS_MAX)]
        .iter()
        // SAFETY: 열거가 돌려준 번호로 묻는다.
        .filter(|&&id| unsafe { CGDisplayMirrorsDisplay(id) } == kCGNullDirectDisplay)
        .map(|&id| {
            // SAFETY: 위와 같다.
            let bounds = unsafe { CGDisplayBounds(id) };
            let (pixel_width, pixel_height) = display_pixel_size(id, bounds);
            MacDisplay { id, bounds, pixel_width, pixel_height, primary: id == main }
        })
        .filter(|display| display.pixel_width > 0 && display.pixel_height > 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_mac_lists_a_primary_display_with_retina_aware_sizes() {
        let displays = enumerate_macos_displays();
        // CI 의 macOS 러너에도 가상 디스플레이가 하나 있다
        assert!(!displays.is_empty(), "no display");
        assert_eq!(displays.iter().filter(|display| display.primary).count(), 1, "{displays:?}");
        for display in &displays {
            // 픽셀은 포인트 이상이다(Retina 는 두 배)
            assert!(f64::from(display.pixel_width) >= display.bounds.size.width.floor(), "{display:?}");
            assert!(f64::from(display.pixel_height) >= display.bounds.size.height.floor(), "{display:?}");
        }
    }
}
