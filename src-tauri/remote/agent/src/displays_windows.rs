//! Windows 의 디스플레이 열거(DXGI)와 프로세스 DPI 인식 선언(설계서 §6.8).
//!
//! 캡쳐 원본(`--source dxgi:<어댑터>:<출력>`)은 DXGI 어댑터 · 그 안의 출력 번호다. 해상도로도 설정 앱의 디스플레이 번호로도 맞출 수 없다 — 이 개발기는
//! 출력 5개 중 둘이 3840×2160 이고 순서가 설정 앱과 다르다(`commands/record.rs` 의 `dxgi_output_index` 가 남긴 교훈). 그래서
//! DXGI 를 직접 센다. 그 함수는 어댑터 0 만 보지만 여기는 전부 본다: 캡쳐 인자가 어댑터를 고를 수 있다(`capture_args`).

use gpv_remote_core::pointer::DesktopPixelRect;

use crate::display_layout::LayoutDisplayOutput;

/// 데스크톱에 붙어 있는 DXGI 출력 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DxgiDisplayOutput {
    pub(crate) adapter_index: u32,
    /// 그 어댑터 안에서의 번호(`--source dxgi:<어댑터>:<출력>`).
    pub(crate) output_index: u32,
    /// 가상 데스크톱 위의 자리 — 물리 픽셀(`declare_per_monitor_dpi_awareness` 뒤에 센 것이어야 한다). 입력 좌표 환산
    /// (`gpv_remote_core::pointer`)이 이 사각형을 받는다.
    pub(crate) desktop_rect: DesktopPixelRect,
    /// `DXGI_OUTPUT_DESC.DeviceName`(`\\.\DISPLAY4`) — 구성이 바뀐 뒤 "같은 디스플레이"를 찾는 열쇠(§11.3). 목록의 자리 · 출력 번호 ·
    /// 좌표는 꽂고 뽑거나 주 모니터를 바꾸면 달라진다.
    pub(crate) device_name: [u16; 32],
}

impl LayoutDisplayOutput for DxgiDisplayOutput {
    /// Windows 는 주 모니터의 왼쪽 위를 가상 데스크톱의 원점에 둔다.
    fn is_primary(&self) -> bool {
        self.desktop_rect.left == 0 && self.desktop_rect.top == 0
    }

    fn size(&self) -> (u32, u32) {
        (self.desktop_rect.width, self.desktop_rect.height)
    }

    fn is_same_display(&self, other: &Self) -> bool {
        self.device_name == other.device_name
    }

    /// 캡쳐 인자(`--source` · `--size`)를 정하는 값.
    fn has_same_capture_source(&self, other: &Self) -> bool {
        (self.adapter_index, self.output_index, self.desktop_rect.width, self.desktop_rect.height) == (other.adapter_index, other.output_index, other.desktop_rect.width, other.desktop_rect.height)
    }
}

/// 지금 데스크톱에 붙어 있는 출력을 어댑터 순 · 출력 순으로 센다. 실패는 로그에 남기고 센 데까지 돌려준다 — 빈 목록이면
/// 세션 가드가 `HostNotice { noDisplay }` 를 낸다.
pub(crate) fn enumerate_dxgi_display_outputs() -> Vec<DxgiDisplayOutput> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ERROR_NOT_FOUND};

    let mut outputs = Vec::new();
    // 팩토리는 만들어진 때의 구성을 본다 — 꽂고 뽑은 모니터 · 바뀐 해상도가 보이도록 부를 때마다 새로 만든다.
    let factory: IDXGIFactory1 = match unsafe { CreateDXGIFactory1() } {
        Ok(factory) => factory,
        Err(error) => {
            agent_log!("displays were not enumerated: CreateDXGIFactory1 failed: {error}");
            return outputs;
        }
    };
    for adapter_index in 0u32.. {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) => {
                if error.code() != DXGI_ERROR_NOT_FOUND {
                    agent_log!("display adapters were enumerated only up to {adapter_index}: {error}");
                }
                break;
            }
        };
        for output_index in 0u32.. {
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(error) => {
                    if error.code() != DXGI_ERROR_NOT_FOUND {
                        agent_log!("outputs of display adapter {adapter_index} were enumerated only up to {output_index}: {error}");
                    }
                    break;
                }
            };
            let description = match unsafe { output.GetDesc() } {
                Ok(description) => description,
                Err(error) => {
                    agent_log!("output {output_index} of display adapter {adapter_index} was skipped: {error}");
                    continue;
                }
            };
            let area = description.DesktopCoordinates;
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            // 데스크톱에 붙지 않은 출력은 복제할 화면이 없다.
            if !description.AttachedToDesktop.as_bool() || width <= 0 || height <= 0 {
                continue;
            }
            let desktop_rect = DesktopPixelRect { left: area.left, top: area.top, width: width as u32, height: height as u32 };
            outputs.push(DxgiDisplayOutput { adapter_index, output_index, desktop_rect, device_name: description.DeviceName });
        }
    }
    outputs
}

/// `\\.\DISPLAY4` — 복구 파일 · `DisplayModeChanged.device` 에 적는 이름.
pub(crate) fn display_device_name_text(device_name: &[u16; 32]) -> String {
    let len = device_name.iter().position(|&unit| unit == 0).unwrap_or(device_name.len());
    // 장치 이름은 ASCII 다 — 깨진 값이면 복구 파일의 이름 검사가 아니라 아래 열거에서 "없는 모니터"로 걸러진다
    String::from_utf16_lossy(&device_name[..len])
}

fn wide_device_name(device: &str) -> Vec<u16> {
    device.encode_utf16().chain(std::iter::once(0)).collect()
}

fn blank_devmode() -> windows_sys::Win32::Graphics::Gdi::DEVMODEW {
    // DEVMODEW 는 정수 · 배열 · 정수 union 뿐이라 0 이 올바른 값이다
    let mut mode: windows_sys::Win32::Graphics::Gdi::DEVMODEW = unsafe { std::mem::zeroed() };
    mode.dmSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::DEVMODEW>() as u16;
    mode
}

/// 그 모니터의 지금 해상도와 바꿀 수 있는 해상도(원격 도입 설계서 §8-N) — `EnumDisplaySettingsW` 로 **읽기만** 한다. None = 모니터를 못 읽었다.
/// 지금 색 깊이의 모드만 센다(주사율은 가르지 않는다 — 바꿀 때 OS 가 고른다). 회전된 모니터는 메뉴를 비운다: 모드 목록은 회전 전
/// 방향의 크기라 지금 크기와 견줄 수 없다.
pub(crate) fn windows_display_mode_options(device: &str) -> Option<crate::display_layout::DisplayModeOptions> {
    use gpv_remote_core::wire::RemoteDisplayMode;
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DMDO_DEFAULT, ENUM_CURRENT_SETTINGS};
    // 드라이버가 끝없이 답하는 경우의 안전판 — 실제 목록은 수십~수백 개다
    const MODE_INDEX_MAX: u32 = 4096;
    let name = wide_device_name(device);
    let mut current = blank_devmode();
    if unsafe { EnumDisplaySettingsW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut current) } == 0 {
        agent_log!("the current mode of display {device} could not be read");
        return None;
    }
    let current_mode = RemoteDisplayMode { width: current.dmPelsWidth, height: current.dmPelsHeight };
    if unsafe { current.Anonymous1.Anonymous2.dmDisplayOrientation } != DMDO_DEFAULT {
        return Some(crate::display_layout::DisplayModeOptions { current: current_mode, menu: Vec::new() });
    }
    let mut raw = Vec::new();
    for index in 0..MODE_INDEX_MAX {
        let mut mode = blank_devmode();
        if unsafe { EnumDisplaySettingsW(name.as_ptr(), index, &mut mode) } == 0 {
            break;
        }
        if mode.dmBitsPerPel == current.dmBitsPerPel {
            raw.push(RemoteDisplayMode { width: mode.dmPelsWidth, height: mode.dmPelsHeight });
        }
    }
    Some(crate::display_layout::DisplayModeOptions { current: current_mode, menu: crate::display_layout::display_mode_menu(raw, current_mode) })
}

/// 그 모니터를 그 해상도로 바꾼다 — **이 PC 의 화면을 바꾸는 유일한 곳이다. 테스트에서 부르지 않는다.** `CDS_UPDATEREGISTRY` 없이(임시 변경)
/// 걸어 레지스트리의 값이 그대로 남는다 — 되돌리기(`restore_windows_display_mode_from_registry`)가 그 값으로 간다. 먼저 `CDS_TEST` 로 묻는다.
pub(crate) fn change_windows_display_mode(device: &str, mode: gpv_remote_core::wire::RemoteDisplayMode) -> Result<(), String> {
    use windows_sys::Win32::Graphics::Gdi::{ChangeDisplaySettingsExW, CDS_TEST, DISP_CHANGE_SUCCESSFUL, DM_PELSHEIGHT, DM_PELSWIDTH};
    let name = wide_device_name(device);
    let mut wanted = blank_devmode();
    wanted.dmPelsWidth = mode.width;
    wanted.dmPelsHeight = mode.height;
    wanted.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
    let tested = unsafe { ChangeDisplaySettingsExW(name.as_ptr(), &wanted, std::ptr::null_mut(), CDS_TEST, std::ptr::null()) };
    if tested != DISP_CHANGE_SUCCESSFUL {
        return Err(format!("display {device} refused {}x{} in CDS_TEST (DISP_CHANGE {tested})", mode.width, mode.height));
    }
    let applied = unsafe { ChangeDisplaySettingsExW(name.as_ptr(), &wanted, std::ptr::null_mut(), 0, std::ptr::null()) };
    if applied != DISP_CHANGE_SUCCESSFUL {
        return Err(format!("display {device} did not change to {}x{} (DISP_CHANGE {applied})", mode.width, mode.height));
    }
    Ok(())
}

/// 그 모니터를 레지스트리에 저장된 해상도(세션 전의 값 — 세션은 레지스트리를 바꾸지 않는다)로 되돌린다(`lpDevMode = NULL`).
pub(crate) fn restore_windows_display_mode_from_registry(device: &str) -> Result<(), String> {
    use windows_sys::Win32::Graphics::Gdi::{ChangeDisplaySettingsExW, DISP_CHANGE_SUCCESSFUL};
    let name = wide_device_name(device);
    let restored = unsafe { ChangeDisplaySettingsExW(name.as_ptr(), std::ptr::null(), std::ptr::null_mut(), 0, std::ptr::null()) };
    if restored != DISP_CHANGE_SUCCESSFUL {
        return Err(format!("display {device} was not restored from the registry (DISP_CHANGE {restored})"));
    }
    Ok(())
}

/// 세션 끝 정리 · `--restore-displays` 가 부른다. 되돌릴 것만 고르는 판정은 `display_layout::display_modes_to_restore`.
pub(crate) fn restore_windows_display_modes(entries: &[gpv_remote_core::display_restore_file::DisplayRestoreEntry]) {
    for entry in crate::display_layout::display_modes_to_restore(entries, windows_display_mode_options) {
        match restore_windows_display_mode_from_registry(&entry.device) {
            Ok(()) => {
                let now = windows_display_mode_options(&entry.device).map(|options| options.current);
                agent_log!("display {} was restored from the registry: now {now:?}, before the session {}x{}", entry.device, entry.width, entry.height);
            }
            Err(problem) => agent_log!("{problem}"),
        }
    }
}

/// 이 프로세스가 좌표를 물리 픽셀로 받게 한다. 선언하지 않으면 배율 150% 인 4K 모니터가 2560×1440 으로 보고돼 뷰어에 보낸
/// 크기 · 캡쳐한 크기(Desktop Duplication 은 언제나 물리 픽셀이다) · 입력 좌표가 서로 어긋난다. 창이나 좌표를 다루는 API 보다
/// 먼저 불러야 한다 — 한 번 정해진 뒤에는 바꾸지 못한다.
pub(crate) fn declare_per_monitor_dpi_awareness() {
    use windows_sys::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

    static DECLARED: std::sync::Once = std::sync::Once::new();
    DECLARED.call_once(|| {
        if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } == 0 {
            let error = std::io::Error::last_os_error();
            agent_log!("per-monitor DPI awareness was not declared, so display sizes and input coordinates may be scaled: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_backend::DisplayChangeCapture;
    use crate::display_layout::{current_display_id, display_output_for_id, plan_display_change, remote_displays_from_outputs};
    use gpv_remote_core::wire::RemoteDisplay;

    fn output_at(left: i32, top: i32, width: u32, height: u32) -> DxgiDisplayOutput {
        DxgiDisplayOutput { adapter_index: 0, output_index: 0, desktop_rect: DesktopPixelRect { left, top, width, height }, device_name: [0; 32] }
    }

    #[test]
    fn the_display_at_the_desktop_origin_is_the_primary_one() {
        // 주 모니터가 첫 출력이라는 보장은 없다. 원점의 왼쪽 · 위쪽 모니터는 좌표가 음수다(이 개발기의 내장 패널이 그렇다)
        let outputs = [output_at(-2560, 966, 2560, 1600), output_at(0, 0, 3840, 2160), output_at(3840, 11, 3840, 2160)];
        assert_eq!(
            remote_displays_from_outputs(&outputs),
            [
                RemoteDisplay { id: 0, width: 2560, height: 1600, primary: false, modes: Vec::new() },
                RemoteDisplay { id: 1, width: 3840, height: 2160, primary: true, modes: Vec::new() },
                RemoteDisplay { id: 2, width: 3840, height: 2160, primary: false, modes: Vec::new() },
            ]
        );
        assert!(remote_displays_from_outputs::<DxgiDisplayOutput>(&[]).is_empty());
    }

    #[test]
    fn a_display_that_is_gone_falls_back_to_the_primary_one() {
        let outputs = [output_at(-2560, 966, 2560, 1600), output_at(0, 0, 3840, 2160)];
        assert_eq!(display_output_for_id(&outputs, 0), Some(&outputs[0]));
        assert_eq!(display_output_for_id(&outputs, 1), Some(&outputs[1]));
        assert_eq!(display_output_for_id(&outputs, 7), Some(&outputs[1]));
        // 원점에 아무것도 없는 목록(열거가 중간에 끊겼다)에서도 잡을 것이 있으면 잡는다
        assert_eq!(display_output_for_id(&outputs[..1], 7), Some(&outputs[0]));
        assert_eq!(display_output_for_id::<DxgiDisplayOutput>(&[], 0), None);
    }

    /// `\\.\DISPLAY<n>` 이고 어댑터 0 의 출력 `output_index`.
    fn display(n: u16, output_index: u32, left: i32, top: i32, width: u32, height: u32) -> DxgiDisplayOutput {
        let mut device_name = [0u16; 32];
        for (slot, unit) in device_name.iter_mut().zip(r"\\.\DISPLAY".encode_utf16().chain([u16::from(b'0') + n])) {
            *slot = unit;
        }
        DxgiDisplayOutput { output_index, device_name, ..output_at(left, top, width, height) }
    }

    /// 이 개발기의 실제 변화(5 → 3)를 줄인 모양: 주 4K · 왼쪽 내장 패널 · 오른쪽 4K.
    fn three_displays() -> [DxgiDisplayOutput; 3] {
        [display(4, 0, 0, 0, 3840, 2160), display(1, 1, -2560, 966, 2560, 1600), display(2, 2, 3840, 11, 3840, 2160)]
    }

    fn plan(offered: &[DxgiDisplayOutput], now: &[DxgiDisplayOutput], captured: Option<usize>) -> Option<DisplayChangeCapture> {
        let change = plan_display_change(offered, now, captured.map(|index| &offered[index]))?;
        assert_eq!(change.displays, remote_displays_from_outputs(now));
        Some(change.capture)
    }

    #[test]
    fn a_layout_change_is_judged_by_which_display_was_being_captured() {
        use DisplayChangeCapture::{Keep, Move, NoTarget, Restart};
        let before = three_displays();
        // 그대로면 할 일이 없다
        assert_eq!(plan(&before, &before, Some(0)), None);
        assert_eq!(plan(&before, &before, None), None);

        // 출력이 줄었다(내장 패널을 뽑았다): 주 모니터는 자리도 출력 번호도 그대로라 목록만 다시 보낸다
        let fewer = [before[0], display(2, 1, 3840, 11, 3840, 2160)];
        assert_eq!(plan(&before, &fewer, Some(0)), Some(Keep { display_id: 0 }));
        // 오른쪽 4K 를 잡고 있었다면 그것이 1번 · DXGI 출력 1 이 됐다 — 새 인자로 다시 띄운다
        assert_eq!(plan(&before, &fewer, Some(2)), Some(Restart { display_id: 1 }));
        // 잡던 내장 패널이 사라졌다 — 주 모니터로 옮긴다
        assert_eq!(plan(&before, &fewer, Some(1)), Some(Move { display_id: 0 }));

        // 해상도가 바뀌었다(같은 이름 · 같은 출력, 크기만 다르다)
        let resized = [display(4, 0, 0, 0, 2560, 1440), before[1], display(2, 2, 2560, 11, 3840, 2160)];
        assert_eq!(plan(&before, &resized, Some(0)), Some(Restart { display_id: 0 }));
        // 다른 모니터의 자리만 밀렸다 — 잡던 것의 캡쳐 인자는 그대로다(포인터 기준은 백엔드가 새 배치로 다시 잰다)
        assert_eq!(plan(&before, &resized, Some(2)), Some(Keep { display_id: 2 }));

        // 주 모니터를 오른쪽 4K 로 바꿨다: 좌표의 원점이 옮겨 가고 목록의 primary 가 바뀐다
        let new_primary = [display(4, 0, -3840, -11, 3840, 2160), display(1, 1, -6400, 955, 2560, 1600), display(2, 2, 0, 0, 3840, 2160)];
        assert_eq!(plan(&before, &new_primary, Some(0)), Some(Keep { display_id: 0 }));
        let displays = plan_display_change(&before, &new_primary, Some(&before[0])).unwrap().displays;
        assert_eq!(displays.iter().map(|display| display.primary).collect::<Vec<_>>(), [false, false, true]);

        // 열거 순서만 바뀌었다: 번호만 따라가고 캡쳐는 그대로
        let reordered = [before[2], before[0], before[1]];
        assert_eq!(plan(&before, &reordered, Some(0)), Some(Keep { display_id: 1 }));
        assert_eq!(plan(&before, &reordered, Some(2)), Some(Keep { display_id: 0 }));

        // 아직 잡지 않았으면 목록만 · 출력이 하나도 안 남았으면 잡을 곳이 없다
        assert_eq!(plan(&before, &fewer, None), Some(NoTarget));
        assert_eq!(plan(&before, &[], Some(0)), Some(NoTarget));
        // 원점에 아무것도 없는 목록(열거가 끊겼다)이면 첫 출력으로 옮긴다
        assert_eq!(plan(&before, &[before[1]], Some(2)), Some(Move { display_id: 0 }));
    }

    #[test]
    fn a_display_number_from_the_last_offered_list_follows_its_display() {
        let before = three_displays();
        let fewer = [before[0], display(2, 1, 3840, 11, 3840, 2160)];
        // net 이 옛 목록의 2번(오른쪽 4K)으로 CaptureStart 를 보냈는데 그 사이 내장 패널이 빠졌다
        assert_eq!(current_display_id(&before, &fewer, 2), 1);
        assert_eq!(current_display_id(&before, &fewer, 0), 0);
        // 사라진 디스플레이는 주 모니터로 — 같은 자리(1번)에 온 오른쪽 4K 를 잡지 않는다
        assert_eq!(current_display_id(&before, &fewer, 1), 0);
        // 알린 적 없는 번호는 그대로 둔다 — `display_output_for_id` 가 주 모니터로 돌린다
        assert_eq!(current_display_id(&before, &fewer, 9), 9);
        assert_eq!(display_output_for_id(&fewer, current_display_id(&before, &fewer, 9)), Some(&fewer[0]));
    }

    /// 실제 DXGI 를 센다 — 화면을 잡지 않고 읽기만 한다. 출력이 없는 기계(헤드리스 빌드 서버)에서는 잴 것이 없다.
    #[test]
    fn the_real_desktop_has_exactly_one_primary_display() {
        declare_per_monitor_dpi_awareness();
        let started = std::time::Instant::now();
        let outputs = enumerate_dxgi_display_outputs();
        // 세션 시작과 캡쳐 시작마다 주 스레드에서 센다 — 얼마나 드는지 남긴다
        println!("  {} display outputs on this machine, enumerated in {:?}", outputs.len(), started.elapsed());
        // 세션 동안은 1초마다 다시 센다(§11.3 구성 변경 감지) — 두 번째부터의 값이 그 비용이다
        let again = std::time::Instant::now();
        let outputs_again = enumerate_dxgi_display_outputs();
        println!("  enumerated again in {:?}", again.elapsed());
        assert_eq!(outputs_again, outputs, "the display layout changed while the test ran");
        for output in &outputs {
            println!("    adapter {} output {}: {:?}", output.adapter_index, output.output_index, output.desktop_rect);
        }
        if outputs.is_empty() {
            println!("SKIPPED the_real_desktop_has_exactly_one_primary_display: this machine has no display output attached to the desktop");
            return;
        }
        assert_eq!(outputs.iter().filter(|output| output.is_primary()).count(), 1, "{outputs:?}");
        let mut seen = std::collections::HashSet::new();
        assert!(outputs.iter().all(|output| seen.insert((output.adapter_index, output.output_index))), "{outputs:?}");
    }

    /// 실제 모드 목록을 센다 — `EnumDisplaySettingsW` 로 읽기만 한다(해상도를 바꾸는 함수는 테스트에서 부르지 않는다).
    #[test]
    fn the_real_displays_offer_their_current_mode_in_their_mode_menu() {
        declare_per_monitor_dpi_awareness();
        for output in enumerate_dxgi_display_outputs() {
            let device = display_device_name_text(&output.device_name);
            let options = windows_display_mode_options(&device).unwrap_or_else(|| panic!("display {device} has no readable current mode"));
            println!("    {device}: now {:?}, {} modes {:?}", options.current, options.menu.len(), options.menu.first());
            if options.menu.is_empty() {
                continue;
            }
            assert!(options.menu.contains(&options.current), "{device}: {options:?}");
            // DXGI(물리 픽셀)와 디스플레이 설정이 같은 크기를 말해야 뷰어의 메뉴가 지금 값을 가리킨다
            assert_eq!((options.current.width, options.current.height), output.size(), "{device}");
        }
        assert!(windows_display_mode_options(r"\\.\NO-SUCH-DISPLAY").is_none());
    }

    #[test]
    fn the_process_is_per_monitor_dpi_aware_once_declared() {
        use windows_sys::Win32::UI::HiDpi::{AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
        declare_per_monitor_dpi_awareness();
        // 이 스레드는 따로 정한 것이 없어 프로세스의 값을 따른다
        let aware = unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        assert_ne!(aware, 0, "this process still sees virtualized (scaled) coordinates");
    }
}
