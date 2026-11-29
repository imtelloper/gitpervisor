//! Windows 의 디스플레이 열거(DXGI)와 프로세스 DPI 인식 선언(설계서 §6.8).
//!
//! ddagrab 의 `output_idx` 는 DXGI 어댑터 안의 출력 번호다. 해상도로도 설정 앱의 디스플레이 번호로도 맞출 수 없다 — 이 개발기는
//! 출력 5개 중 둘이 3840×2160 이고 순서가 설정 앱과 다르다(`commands/record.rs` 의 `dxgi_output_index` 가 남긴 교훈). 그래서
//! DXGI 를 직접 센다. 그 함수는 어댑터 0 만 보지만 여기는 전부 본다: 캡쳐 인자가 어댑터를 고를 수 있다(`capture_args`).

use gpv_remote_core::pointer::DesktopPixelRect;
use gpv_remote_core::wire::RemoteDisplay;

/// 데스크톱에 붙어 있는 DXGI 출력 하나.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DxgiDisplayOutput {
    pub(crate) adapter_index: u32,
    /// 인코더 후보를 거르는 값(`capture_args::windows_capture_encoders_for_adapter`).
    pub(crate) adapter_vendor_id: u32,
    /// 그 어댑터 안에서의 번호 = ddagrab `output_idx`.
    pub(crate) output_index: u32,
    /// 가상 데스크톱 위의 자리 — 물리 픽셀(`declare_per_monitor_dpi_awareness` 뒤에 센 것이어야 한다). 입력 좌표 환산
    /// (`gpv_remote_core::pointer`)이 이 사각형을 받는다.
    pub(crate) desktop_rect: DesktopPixelRect,
}

impl DxgiDisplayOutput {
    /// Windows 는 주 모니터의 왼쪽 위를 가상 데스크톱의 원점에 둔다.
    pub(crate) fn is_primary(&self) -> bool {
        self.desktop_rect.left == 0 && self.desktop_rect.top == 0
    }
}

/// 뷰어에 보내는 목록. `id` 는 열거한 목록에서의 자리다 — 모니터를 꽂고 뽑으면 같은 번호가 다른 출력을 가리킬 수 있다
/// (M1 은 주 모니터만 잡는다. 전환은 M2 — 그때 `Displays` 를 다시 보내는 것과 같이 다룬다, §11.3).
pub(crate) fn remote_displays_from_dxgi_outputs(outputs: &[DxgiDisplayOutput]) -> Vec<RemoteDisplay> {
    outputs
        .iter()
        .enumerate()
        .map(|(id, output)| RemoteDisplay { id: id as u32, width: output.desktop_rect.width, height: output.desktop_rect.height, primary: output.is_primary() })
        .collect()
}

/// `CaptureStart.display_id` 가 가리키는 출력. 그 번호가 사라졌으면 주 모니터로 돌아간다(§11.3). None = 잡을 출력이 없다.
pub(crate) fn dxgi_output_for_display(outputs: &[DxgiDisplayOutput], display_id: u32) -> Option<&DxgiDisplayOutput> {
    outputs.get(display_id as usize).or_else(|| outputs.iter().find(|output| output.is_primary())).or(outputs.first())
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
        let adapter_vendor_id = match unsafe { adapter.GetDesc1() } {
            Ok(description) => description.VendorId,
            Err(error) => {
                // 모르는 제조사(0)의 후보는 x264 하나다 — 화면은 잡힌다.
                agent_log!("display adapter {adapter_index} did not describe itself, so its GPU encoder is not tried: {error}");
                0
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
            outputs.push(DxgiDisplayOutput { adapter_index, adapter_vendor_id, output_index, desktop_rect });
        }
    }
    outputs
}

/// 이 프로세스가 좌표를 물리 픽셀로 받게 한다. 선언하지 않으면 배율 150% 인 4K 모니터가 2560×1440 으로 보고돼 뷰어에 보낸
/// 크기 · 캡쳐한 크기(ddagrab 은 언제나 물리 픽셀이다) · 입력 좌표 · 배너 위치가 서로 어긋난다. 창이나 좌표를 다루는 API 보다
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

    fn output_at(left: i32, top: i32, width: u32, height: u32) -> DxgiDisplayOutput {
        DxgiDisplayOutput { adapter_index: 0, adapter_vendor_id: 0x10DE, output_index: 0, desktop_rect: DesktopPixelRect { left, top, width, height } }
    }

    #[test]
    fn the_display_at_the_desktop_origin_is_the_primary_one() {
        // 주 모니터가 첫 출력이라는 보장은 없다. 원점의 왼쪽 · 위쪽 모니터는 좌표가 음수다(이 개발기의 내장 패널이 그렇다)
        let outputs = [output_at(-2560, 966, 2560, 1600), output_at(0, 0, 3840, 2160), output_at(3840, 11, 3840, 2160)];
        assert_eq!(
            remote_displays_from_dxgi_outputs(&outputs),
            [
                RemoteDisplay { id: 0, width: 2560, height: 1600, primary: false },
                RemoteDisplay { id: 1, width: 3840, height: 2160, primary: true },
                RemoteDisplay { id: 2, width: 3840, height: 2160, primary: false },
            ]
        );
        assert!(remote_displays_from_dxgi_outputs(&[]).is_empty());
    }

    #[test]
    fn a_display_that_is_gone_falls_back_to_the_primary_one() {
        let outputs = [output_at(-2560, 966, 2560, 1600), output_at(0, 0, 3840, 2160)];
        assert_eq!(dxgi_output_for_display(&outputs, 0), Some(&outputs[0]));
        assert_eq!(dxgi_output_for_display(&outputs, 1), Some(&outputs[1]));
        assert_eq!(dxgi_output_for_display(&outputs, 7), Some(&outputs[1]));
        // 원점에 아무것도 없는 목록(열거가 중간에 끊겼다)에서도 잡을 것이 있으면 잡는다
        assert_eq!(dxgi_output_for_display(&outputs[..1], 7), Some(&outputs[0]));
        assert_eq!(dxgi_output_for_display(&[], 0), None);
    }

    /// 실제 DXGI 를 센다 — 화면을 잡지 않고 읽기만 한다. 출력이 없는 기계(헤드리스 빌드 서버)에서는 잴 것이 없다.
    #[test]
    fn the_real_desktop_has_exactly_one_primary_display() {
        declare_per_monitor_dpi_awareness();
        let started = std::time::Instant::now();
        let outputs = enumerate_dxgi_display_outputs();
        // 세션 시작과 캡쳐 시작마다 주 스레드에서 센다 — 얼마나 드는지 남긴다
        println!("  {} display outputs on this machine, enumerated in {:?}", outputs.len(), started.elapsed());
        for output in &outputs {
            println!("    adapter {} (vendor {:#06x}) output {}: {:?}", output.adapter_index, output.adapter_vendor_id, output.output_index, output.desktop_rect);
        }
        if outputs.is_empty() {
            println!("SKIPPED the_real_desktop_has_exactly_one_primary_display: this machine has no display output attached to the desktop");
            return;
        }
        assert_eq!(outputs.iter().filter(|output| output.is_primary()).count(), 1, "{outputs:?}");
        let mut seen = std::collections::HashSet::new();
        assert!(outputs.iter().all(|output| seen.insert((output.adapter_index, output.output_index))), "{outputs:?}");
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
