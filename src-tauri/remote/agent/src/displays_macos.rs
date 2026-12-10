//! macOS 의 디스플레이 열거(설계서 §6.8 · §11.3). 영상 크기는 **픽셀**(캡쳐가 내는 크기), 입력 좌표는 **포인트**(`CGDisplayBounds`)다 —
//! Retina 에서 둘이 두 배 차이 난다. 미러링으로 다른 화면을 비추는 디스플레이는 뺀다(같은 그림을 두 번 내놓지 않는다).

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::wire::RemoteDisplayMode;

use crate::display_layout::{display_mode_menu, display_modes_to_restore, DisplayModeOptions, LayoutDisplayOutput};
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

/// 모드 하나에서 고르는 데 쓰는 값(원격 도입 설계서 §10-Q).
#[derive(Debug, Clone, Copy, PartialEq)]
struct MacModeFacts {
    /// `RemoteDisplay` 의 크기가 픽셀이다.
    pixel: RemoteDisplayMode,
    /// 포인트 폭 — 픽셀 폭과의 비가 배율(Retina 는 2)이다.
    point_width: u32,
    refresh_hz: f64,
}

/// 살아 있는 모드만 넘긴다 — 배열(`MacDisplayModeList`)이 쥔 모드이거나 Copy 로 받아 아직 놓지 않은 모드.
fn read_mac_mode_facts(mode: CGDisplayModeRef) -> MacModeFacts {
    // SAFETY: 호출자가 살아 있는 모드를 넘긴다. 읽기만 한다.
    unsafe {
        MacModeFacts {
            pixel: RemoteDisplayMode { width: CGDisplayModeGetPixelWidth(mode) as u32, height: CGDisplayModeGetPixelHeight(mode) as u32 },
            point_width: CGDisplayModeGetWidth(mode) as u32,
            refresh_hz: CGDisplayModeGetRefreshRate(mode),
        }
    }
}

/// 그 디스플레이의 지금 모드. None = 읽지 못했다(그런 디스플레이가 없다).
fn current_mac_mode_facts(id: CGDirectDisplayID) -> Option<MacModeFacts> {
    // SAFETY: Copy 규칙의 모드를 받아 읽고 놓는다. NULL 이면 읽지 않는다.
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if mode.is_null() {
            return None;
        }
        let facts = read_mac_mode_facts(mode);
        CGDisplayModeRelease(mode);
        Some(facts)
    }
}

/// `CGDisplayCopyAllDisplayModes` 의 배열 — Copy 규칙이라 놓을 때 `CFRelease`. 안의 모드는 배열이 쥔 것(Get 규칙)이라 배열이 사는 동안만 쓴다.
struct MacDisplayModeList(CFArrayRef);

impl MacDisplayModeList {
    /// 옵션 NULL — HiDPI 의 겹치는 저해상도 모드는 빠진 목록이다. None = 목록을 받지 못했다.
    fn copy(id: CGDirectDisplayID) -> Option<Self> {
        // SAFETY: 옵션 사전은 NULL 이어도 된다. 받은 배열은 Drop 이 놓는다.
        let array = unsafe { CGDisplayCopyAllDisplayModes(id, std::ptr::null()) };
        (!array.is_null()).then_some(Self(array))
    }

    /// 데스크톱에 쓸 수 있는 모드와 그 값(배열 순서). 모드는 `self` 가 사는 동안만 유효하다.
    fn usable_modes(&self) -> Vec<(CGDisplayModeRef, MacModeFacts)> {
        // SAFETY: 살아 있는 배열의 길이를 묻는다.
        let count = unsafe { CFArrayGetCount(self.0) };
        (0..count)
            .filter_map(|index| {
                // SAFETY: 0..count 안의 자리를 묻는다 — 값은 배열이 쥔 모드다.
                let mode = unsafe { CFArrayGetValueAtIndex(self.0, index) } as CGDisplayModeRef;
                // SAFETY: 배열이 살아 있는 동안 그 모드를 묻는다.
                (!mode.is_null() && unsafe { CGDisplayModeIsUsableForDesktopGUI(mode) }).then(|| (mode, read_mac_mode_facts(mode)))
            })
            .collect()
    }
}

impl Drop for MacDisplayModeList {
    fn drop(&mut self) {
        // SAFETY: `copy` 가 받은 Copy 규칙의 배열을 한 번 놓는다.
        unsafe { CFRelease(self.0) };
    }
}

/// 같은 픽셀 크기의 모드가 여럿일 때 걸 것: 지금 모드와 배율(픽셀 ÷ 포인트)이 같은 것 → 주사율이 가까운 것, 같으면 먼저 나온 것. None = 그 크기가 없다.
fn mac_mode_index_for_size(modes: &[MacModeFacts], current: MacModeFacts, wanted: RemoteDisplayMode) -> Option<usize> {
    // 나눗셈 없이 견준다 — pixel / point == current.pixel / current.point
    let other_scale = |mode: &MacModeFacts| u64::from(mode.pixel.width) * u64::from(current.point_width) != u64::from(current.pixel.width) * u64::from(mode.point_width);
    let refresh_distance = |mode: &MacModeFacts| (mode.refresh_hz - current.refresh_hz).abs();
    modes
        .iter()
        .enumerate()
        .filter(|(_, mode)| mode.pixel == wanted)
        // min_by 는 같은 것 중 첫째를 돌려준다
        .min_by(|(_, a), (_, b)| other_scale(a).cmp(&other_scale(b)).then(refresh_distance(a).total_cmp(&refresh_distance(b))))
        .map(|(index, _)| index)
}

/// 그 디스플레이의 지금 해상도와 바꿀 수 있는 해상도(픽셀, 설계서 §10-Q) — 읽기만 한다. None = 지금 모드를 읽지 못했다(그런 디스플레이가 없다).
pub(crate) fn macos_display_mode_options(id: CGDirectDisplayID) -> Option<DisplayModeOptions> {
    let Some(current) = current_mac_mode_facts(id) else {
        agent_log!("the current mode of display {id} could not be read");
        return None;
    };
    let Some(list) = MacDisplayModeList::copy(id) else {
        agent_log!("the modes of display {id} could not be listed");
        return Some(DisplayModeOptions { current: current.pixel, menu: Vec::new() });
    };
    let menu = display_mode_menu(list.usable_modes().into_iter().map(|(_, facts)| facts.pixel), current.pixel);
    Some(DisplayModeOptions { current: current.pixel, menu })
}

/// 그 디스플레이를 그 해상도로 바꾼다 — **테스트에서 부르지 않는다.** 부른 프로세스(도우미)가 사는 동안만 가는 변경이라 도우미가 죽어도
/// OS 가 영구 설정으로 되돌린다.
pub(crate) fn change_macos_display_mode(id: CGDirectDisplayID, wanted: RemoteDisplayMode) -> Result<(), String> {
    let current = current_mac_mode_facts(id).ok_or_else(|| format!("the current mode of display {id} could not be read"))?;
    let list = MacDisplayModeList::copy(id).ok_or_else(|| format!("the modes of display {id} could not be listed"))?;
    let modes = list.usable_modes();
    let facts: Vec<MacModeFacts> = modes.iter().map(|&(_, facts)| facts).collect();
    let index = mac_mode_index_for_size(&facts, current, wanted).ok_or_else(|| format!("display {id} has no usable {}x{} mode", wanted.width, wanted.height))?;
    // SAFETY: 배열(`list`)이 쥔 모드를 배열이 사는 동안 넘긴다. 옵션은 예약된 자리라 NULL.
    let error = unsafe { CGDisplaySetDisplayMode(id, modes[index].0, std::ptr::null()) };
    if error != kCGErrorSuccess {
        return Err(format!("display {id} did not change to {}x{} (CGDisplaySetDisplayMode error {error})", wanted.width, wanted.height));
    }
    Ok(())
}

/// 세션 끝 정리 · `--restore-displays` 가 부른다. 되돌릴 디스플레이가 하나라도 있으면 영구 설정으로 한 번에 돌린다 — 디스플레이마다
/// 따로 걸 값이 없다(세션의 변경은 애초에 영구 설정에 남지 않는다).
pub(crate) fn restore_macos_display_modes(entries: &[DisplayRestoreEntry]) {
    // 장치 이름은 디스플레이 번호의 십진 글자다 — 숫자가 아니면 그런 디스플레이가 없는 것으로 친다(`display_modes_to_restore` 가 로그를 남긴다)
    let to_restore = display_modes_to_restore(entries, |device| device.parse::<CGDirectDisplayID>().ok().and_then(macos_display_mode_options));
    if to_restore.is_empty() {
        return;
    }
    // SAFETY: 인자 없는 호출이다.
    unsafe { CGRestorePermanentDisplayConfiguration() };
    for entry in to_restore {
        // 위에서 숫자로 읽힌 이름만 남았다 — 읽지 못한 지금 값은 None 으로 적힌다
        let now = entry.device.parse::<CGDirectDisplayID>().ok().and_then(current_mac_mode_facts).map(|facts| facts.pixel);
        agent_log!("display {} was restored to the permanent configuration: now {now:?}, before the session {}x{}", entry.device, entry.width, entry.height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(width: u32, height: u32, point_width: u32, refresh_hz: f64) -> MacModeFacts {
        MacModeFacts { pixel: RemoteDisplayMode { width, height }, point_width, refresh_hz }
    }

    #[test]
    fn a_mode_of_the_same_scale_then_the_nearest_refresh_rate_is_chosen() {
        let wanted = RemoteDisplayMode { width: 2880, height: 1800 };
        // Retina 2배 · 60Hz 로 돌고 있다
        let current = facts(3024, 1964, 1512, 60.0);
        // 같은 픽셀 크기가 1배(외장 4K 의 2880 폭) · 2배 · 주사율마다 나온다
        let modes = [facts(2880, 1800, 2880, 60.0), facts(2880, 1800, 1440, 120.0), facts(2880, 1800, 1440, 59.5), facts(2880, 1800, 1440, 60.5), facts(1920, 1200, 960, 60.0)];
        // 1배는 주사율이 같아도 뒤로 · 59.5 와 60.5 는 거리가 같다 → 먼저 나온 것
        assert_eq!(mac_mode_index_for_size(&modes, current, wanted), Some(2));
        // 같은 배율이 없으면 주사율만
        assert_eq!(mac_mode_index_for_size(&modes[..1], current, wanted), Some(0));
        assert_eq!(mac_mode_index_for_size(&modes, current, RemoteDisplayMode { width: 1024, height: 768 }), None);
        // 120Hz 로 돌고 있으면 120Hz
        assert_eq!(mac_mode_index_for_size(&modes, facts(3024, 1964, 1512, 120.0), wanted), Some(1));
    }

    /// 이 Mac 의 모드를 읽는다 — 읽기만 한다(해상도를 바꾸는 함수는 테스트에서 부르지 않는다).
    #[test]
    fn this_macs_displays_offer_their_current_mode_in_their_mode_menu() {
        for display in enumerate_macos_displays() {
            let options = macos_display_mode_options(display.id).unwrap_or_else(|| panic!("display {} has no readable current mode", display.id));
            println!("    display {}: now {:?}, {} modes {:?}", display.id, options.current, options.menu.len(), options.menu.first());
            // 열거가 내놓은 픽셀 크기와 메뉴의 지금 값이 같아야 뷰어의 메뉴가 지금 값을 가리킨다
            assert_eq!((options.current.width, options.current.height), display.size(), "display {}", display.id);
            if !options.menu.is_empty() {
                assert!(options.menu.contains(&options.current), "display {}: {options:?}", display.id);
            }
        }
        assert!(macos_display_mode_options(kCGNullDirectDisplay).is_none());
    }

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
