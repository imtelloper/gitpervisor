//! 디스플레이 목록의 번호 · 주 모니터 · 세션 도중 구성 변경의 판정(설계서 §11.3). OS 를 부르지 않는 순수 함수만 둔다 —
//! Windows(DXGI 출력, `displays_windows`)와 X11(RandR 모니터, `displays_x11`)이 같은 규칙을 쓴다.

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::wire::{RemoteDisplay, RemoteDisplayMode, DISPLAY_MODES_MAX};

use crate::desktop_backend::{DisplayChange, DisplayChangeCapture};

/// 열거한 디스플레이 하나가 판정에 내놓는 것.
pub(crate) trait LayoutDisplayOutput: PartialEq {
    fn is_primary(&self) -> bool;
    fn size(&self) -> (u32, u32);
    /// 구성이 바뀐 뒤에도 같은 디스플레이인가 — 목록의 자리 · 좌표는 꽂고 뽑거나 주 모니터를 바꾸면 달라진다.
    fn is_same_display(&self, other: &Self) -> bool;
    /// 캡쳐 인자를 정하는 값이 같은가 — 같으면 돌던 캡쳐를 다시 띄울 까닭이 없다.
    fn has_same_capture_source(&self, other: &Self) -> bool;
}

/// 뷰어에 보내는 목록. `id` 는 열거한 목록에서의 자리다 — 모니터를 꽂고 뽑으면 같은 번호가 다른 출력을 가리킬 수 있어, 구성이
/// 바뀌면 목록을 다시 보내고 잡던 디스플레이의 새 번호를 net 에 알린다(`plan_display_change`). 장치 이름에서 뽑은 고정 번호로 바꾸지
/// 않은 까닭: `RemoteDisplay.id` 가 u32 라 이름을 담지 못하고(해시는 겹칠 수 있다), 뷰어가 가진 번호는 어차피 마지막으로 들은
/// 목록의 것이라 다시 보내기만 하면 맞는다.
pub(crate) fn remote_displays_from_outputs<T: LayoutDisplayOutput>(outputs: &[T]) -> Vec<RemoteDisplay> {
    outputs
        .iter()
        .enumerate()
        .map(|(id, output)| {
            let (width, height) = output.size();
            RemoteDisplay { id: id as u32, width, height, primary: output.is_primary(), modes: Vec::new() }
        })
        .collect()
}

/// `CaptureStart.display_id` 가 가리키는 출력. 그 번호가 사라졌으면 주 모니터로 돌아간다(§11.3). None = 잡을 출력이 없다.
pub(crate) fn display_output_for_id<T: LayoutDisplayOutput>(outputs: &[T], display_id: u32) -> Option<&T> {
    outputs.get(display_id as usize).or_else(|| outputs.get(fallback_display_index(outputs)?))
}

/// 고른 디스플레이가 없을 때 가는 곳: 주 모니터, 주 모니터가 없으면(열거가 중간에 끊겼다) 첫 출력.
fn fallback_display_index<T: LayoutDisplayOutput>(outputs: &[T]) -> Option<usize> {
    outputs.iter().position(T::is_primary).or((!outputs.is_empty()).then_some(0))
}

/// net 이 고른 번호(마지막으로 알린 목록 `offered` 의 자리)를 지금 목록의 자리로 옮긴다. 구성이 바뀐 뒤 1초 감시가 아직 새 목록을
/// 알리기 전에 온 `CaptureStart`(사다리 · Resume)도 net 이 뜻한 디스플레이를 잡게 한다.
pub(crate) fn current_display_id<T: LayoutDisplayOutput>(offered: &[T], now: &[T], display_id: u32) -> u32 {
    let Some(wanted) = offered.get(display_id as usize) else { return display_id };
    // 그 디스플레이가 사라졌으면 주 모니터 — 같은 자리의 다른 출력을 잡지 않는다
    now.iter().position(|output| output.is_same_display(wanted)).or_else(|| fallback_display_index(now)).map_or(display_id, |index| index as u32)
}

/// 세션 도중 다시 센 출력(`now`)을 마지막으로 알린 목록(`offered`)과 견준다(§11.3). None = 그대로다. `captured` = 지금 캡쳐 ·
/// 포인터가 가리키는 출력 — 새 목록에서 "같은 디스플레이"로 찾는다.
pub(crate) fn plan_display_change<T: LayoutDisplayOutput>(offered: &[T], now: &[T], captured: Option<&T>) -> Option<DisplayChange> {
    if offered == now {
        return None;
    }
    let capture = match captured {
        None => DisplayChangeCapture::NoTarget,
        Some(captured) => match now.iter().position(|output| output.is_same_display(captured)) {
            Some(index) if now[index].has_same_capture_source(captured) => DisplayChangeCapture::Keep { display_id: index as u32 },
            Some(index) => DisplayChangeCapture::Restart { display_id: index as u32 },
            None => match fallback_display_index(now) {
                Some(index) => DisplayChangeCapture::Move { display_id: index as u32 },
                None => DisplayChangeCapture::NoTarget,
            },
        },
    };
    Some(DisplayChange { displays: remote_displays_from_outputs(now), capture })
}

/// 한 모니터의 지금 해상도와 바꿀 수 있는 해상도(원격 도입 설계서 §8-N). `menu` 가 비면 바꿀 수 없다.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))] // 해상도 바꾸기는 아직 Windows 백엔드만 쓴다
pub(crate) struct DisplayModeOptions {
    pub(crate) current: RemoteDisplayMode,
    pub(crate) menu: Vec<RemoteDisplayMode>,
}

/// OS 가 내놓은 모드(같은 크기가 주사율마다 여러 번 · 지금 해상도가 빠질 수 있다)를 뷰어에 보낼 목록으로: 중복을 지우고, 큰 것부터,
/// `DISPLAY_MODES_MAX` 개까지, 지금 해상도는 언제나 넣는다(메뉴가 지금 값을 가리켜야 한다). 지금 해상도 하나뿐이면 비운다 — 고를 것이 없다.
#[cfg_attr(not(windows), allow(dead_code))] // 해상도 바꾸기는 아직 Windows 백엔드만 쓴다
pub(crate) fn display_mode_menu(raw: impl IntoIterator<Item = RemoteDisplayMode>, current: RemoteDisplayMode) -> Vec<RemoteDisplayMode> {
    let by_size_descending = |a: &RemoteDisplayMode, b: &RemoteDisplayMode| (u64::from(b.width) * u64::from(b.height), b.width).cmp(&(u64::from(a.width) * u64::from(a.height), a.width));
    let mut menu: Vec<RemoteDisplayMode> = raw.into_iter().filter(|mode| mode.is_sane()).collect();
    menu.sort_by(by_size_descending);
    menu.dedup();
    menu.truncate(DISPLAY_MODES_MAX);
    if current.is_sane() && !menu.contains(&current) {
        if menu.len() == DISPLAY_MODES_MAX {
            menu.pop();
        }
        menu.push(current);
        menu.sort_by(by_size_descending);
    }
    if menu.len() < 2 {
        menu.clear();
    }
    menu
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))] // 해상도 바꾸기는 아직 Windows 백엔드만 쓴다
pub(crate) enum DisplayModeRequestPlan {
    Apply,
    AlreadyCurrent,
    /// 방금 다시 센 목록에 없다 — 뷰어가 지어낸 값이거나 그 사이 모니터가 바뀌었다.
    NotOffered,
}

/// 뷰어가 고른 해상도를 그 모니터에 걸어도 되는가. `options` 는 **방금 다시 센** 값이어야 한다 — 뷰어가 본 목록은 옛것일 수 있다.
#[cfg_attr(not(windows), allow(dead_code))] // 해상도 바꾸기는 아직 Windows 백엔드만 쓴다
pub(crate) fn plan_display_mode_request(options: &DisplayModeOptions, wanted: RemoteDisplayMode) -> DisplayModeRequestPlan {
    if !options.menu.contains(&wanted) {
        DisplayModeRequestPlan::NotOffered
    } else if wanted == options.current {
        DisplayModeRequestPlan::AlreadyCurrent
    } else {
        DisplayModeRequestPlan::Apply
    }
}

/// 되돌릴 모니터(복구 파일 · 세션이 적어 둔 처음 값) 중 실제로 되돌릴 것. 지금 없는 모니터, 이미 원래 해상도인 모니터, 원래 해상도가
/// 지금 그 모니터의 목록에 없는 모니터(파일을 누가 고쳤거나 모니터가 바뀌었다)는 건너뛴다. `options_of` = 이름 → 지금 값(없으면 None).
#[cfg_attr(not(windows), allow(dead_code))] // 해상도 바꾸기는 아직 Windows 백엔드만 쓴다
pub(crate) fn display_modes_to_restore<'a>(entries: &'a [DisplayRestoreEntry], mut options_of: impl FnMut(&str) -> Option<DisplayModeOptions>) -> Vec<&'a DisplayRestoreEntry> {
    entries
        .iter()
        .filter(|entry| match options_of(&entry.device) {
            Some(options) => plan_display_mode_request(&options, entry.mode()) == DisplayModeRequestPlan::Apply,
            None => {
                agent_log!("display {} is gone, so its mode was not restored", entry.device);
                false
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(width: u32, height: u32) -> RemoteDisplayMode {
        RemoteDisplayMode { width, height }
    }

    #[test]
    fn the_mode_menu_is_deduplicated_largest_first_and_always_holds_the_current_mode() {
        // 주사율마다 같은 크기가 거듭 나온다
        let raw = [mode(1024, 768), mode(1600, 900), mode(1024, 768), mode(800, 600), mode(1600, 900), mode(0, 600)];
        assert_eq!(display_mode_menu(raw, mode(1024, 768)), [mode(1600, 900), mode(1024, 768), mode(800, 600)]);
        // 지금 해상도가 OS 목록에 없다(스케일링 · 드라이버 사정) — 넣는다
        assert_eq!(display_mode_menu([mode(800, 600)], mode(1280, 720)), [mode(1280, 720), mode(800, 600)]);
        // 고를 것이 없으면 비운다 — 뷰어가 메뉴를 그리지 않는다
        assert!(display_mode_menu([mode(1024, 768), mode(1024, 768)], mode(1024, 768)).is_empty());
        assert!(display_mode_menu([], mode(1024, 768)).is_empty());
        // 상한에서 자르되 지금 해상도는 남긴다
        let many: Vec<_> = (0..50).map(|n| mode(2000 + n, 1000)).collect();
        let menu = display_mode_menu(many, mode(640, 480));
        assert_eq!(menu.len(), DISPLAY_MODES_MAX);
        assert_eq!(menu.last(), Some(&mode(640, 480)));
        assert_eq!(menu[0], mode(2049, 1000));
    }

    #[test]
    fn only_a_mode_from_the_fresh_menu_other_than_the_current_one_is_applied() {
        let options = DisplayModeOptions { current: mode(1024, 768), menu: vec![mode(1600, 900), mode(1024, 768)] };
        assert_eq!(plan_display_mode_request(&options, mode(1600, 900)), DisplayModeRequestPlan::Apply);
        assert_eq!(plan_display_mode_request(&options, mode(1024, 768)), DisplayModeRequestPlan::AlreadyCurrent);
        assert_eq!(plan_display_mode_request(&options, mode(7680, 4320)), DisplayModeRequestPlan::NotOffered);
        // 바꿀 수 없는 모니터(빈 메뉴)는 지금 값도 거절한다
        assert_eq!(plan_display_mode_request(&DisplayModeOptions { current: mode(1024, 768), menu: vec![] }, mode(1024, 768)), DisplayModeRequestPlan::NotOffered);
    }

    #[test]
    fn restoring_skips_gone_displays_displays_already_back_and_modes_no_longer_offered() {
        let entry = |device: &str, width, height| DisplayRestoreEntry { device: device.into(), width, height };
        let entries = [entry("A", 1024, 768), entry("B", 1920, 1080), entry("C", 1280, 720), entry("D", 3000, 2000)];
        let menu = vec![mode(1920, 1080), mode(1600, 900), mode(1280, 720), mode(1024, 768)];
        let restored = display_modes_to_restore(&entries, |device| match device {
            "A" => Some(DisplayModeOptions { current: mode(1600, 900), menu: menu.clone() }),
            "B" => Some(DisplayModeOptions { current: mode(1920, 1080), menu: menu.clone() }),
            "D" => Some(DisplayModeOptions { current: mode(1600, 900), menu: menu.clone() }),
            _ => None,
        });
        assert_eq!(restored, [&entries[0]]);
    }
}
