//! 도우미가 OS 에 하는 일(디스플레이 열거 · 입력 주입 · 화면 유지 · 잠금)의 호출 지점.
//!
//! 백엔드는 trait 가 아니라 enum 이다 — OS 마다 하나(Linux 는 X11 · Wayland 둘)이고 한 빌드에 사는 것은 실제 + 가짜다. 실제 백엔드는
//! Windows · Linux X11 · Linux Wayland(포털) · macOS 에 있다: 디스플레이 열거 · 캡쳐 · 입력 주입 · 화면 유지 · 잠그기(뷰어의 [잠그기] ·
//! "끝나면 잠그기" — 원격 도입 설계서 §8-K, OS 호출은 `desktop_lock.rs`). M1 의 세션은 전부 유인이라 끝날 때 잠그는 것은 뷰어가 토글을
//! 켰을 때뿐이다. 그 밖(X 서버에 붙지 못한 X11 세션의 Linux)의 가짜가 아닌 실행은 `Unavailable` 이다 — 되는 척하지 않고 빈
//! 디스플레이 목록 · 빈 후보 목록 · "잠기지 않음"을 돌려준다.

use gpv_remote_core::display_restore_file::DisplayRestoreEntry;
use gpv_remote_core::wire::{RemoteDisplay, RemoteDisplayMode, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteSessionEndReason};

use crate::capture_supervisor::CaptureChildSpec;
use crate::control_reach::DesktopControlReach;

/// 뷰어가 선언한 상자(`CaptureStart.max_width`/`max_height`). 기본 상자보다 크게 선언해도 기본 상자까지만 쓴다(`capture_args`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewerCaptureBox {
    pub(crate) max_width: u32,
    pub(crate) max_height: u32,
}

/// 세션 도중 바뀐 모니터 구성(§11.3)과 그에 따라 캡쳐에 할 일. 판정은 `display_layout::plan_display_change`.
// 구성 변화를 재는 백엔드는 Windows · X11 · macOS 다(가짜는 테스트만 만든다).
#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayChange {
    pub(crate) displays: Vec<RemoteDisplay>,
    pub(crate) capture: DisplayChangeCapture,
}

#[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayChangeCapture {
    /// 잡을 디스플레이가 없다(아직 잡지 않았거나 남은 출력이 없다) — 목록만 알린다.
    NoTarget,
    /// 잡던 디스플레이의 캡쳐 인자가 그대로다 — 목록과 (자리가 바뀌었을 수 있는) 번호만 알린다.
    Keep { display_id: u32 },
    /// 잡던 디스플레이가 남아 있지만 캡쳐 인자(크기 · DXGI 출력 자리 · X11 루트 창의 자리)가 바뀌었다 — 그 번호로 캡쳐를 다시 띄운다.
    Restart { display_id: u32 },
    /// 잡던 디스플레이가 사라졌다 — 주 모니터로 옮겨 다시 띄운다.
    Move { display_id: u32 },
}

impl DisplayChangeCapture {
    /// net 이 다음 `CaptureStart` 와 스트림 머리에 실을 번호.
    pub(crate) fn display_id(self) -> Option<u32> {
        match self {
            Self::NoTarget => None,
            Self::Keep { display_id } | Self::Restart { display_id } | Self::Move { display_id } => Some(display_id),
        }
    }

    /// 뷰어에 알릴 것 — 잡던 디스플레이가 남아 있으면 같은 화면이 계속 보이니 알리지 않는다.
    pub(crate) fn viewer_notice(self) -> Option<RemoteHostNoticeKind> {
        match self {
            Self::Move { .. } => Some(RemoteHostNoticeKind::DisplayMoved),
            Self::NoTarget | Self::Keep { .. } | Self::Restart { .. } => None,
        }
    }

    /// 돌던 캡쳐를 새 인자로 다시 띄워야 하면 그 번호.
    pub(crate) fn restart_display_id(self) -> Option<u32> {
        match self {
            Self::NoTarget | Self::Keep { .. } => None,
            Self::Restart { display_id } | Self::Move { display_id } => Some(display_id),
        }
    }
}

/// `set_display_mode` 가 바꾼 것 — net 이 복구 파일에 `device` 의 `from` 을 적는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayModeSet {
    pub(crate) device: String,
    pub(crate) from: RemoteDisplayMode,
    pub(crate) to: RemoteDisplayMode,
}

/// 가짜 모니터의 해상도 메뉴 — 처음 해상도가 첫 값이다.
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_DISPLAY_MODES: [RemoteDisplayMode; 2] =
    [RemoteDisplayMode { width: crate::capture_args::FAKE_CAPTURE_WIDTH, height: crate::capture_args::FAKE_CAPTURE_HEIGHT }, RemoteDisplayMode { width: 640, height: 360 }];
#[cfg(feature = "fake-agent")]
pub(crate) const FAKE_DISPLAY_DEVICE: &str = "FAKE-DISPLAY-0";

/// 출력마다 해상도 메뉴를 붙인다(Windows 의 `displays` · `display_change`). 읽지 못한 모니터는 메뉴 없이 간다.
#[cfg(windows)]
fn with_windows_display_modes(mut displays: Vec<RemoteDisplay>, outputs: &[crate::displays_windows::DxgiDisplayOutput]) -> Vec<RemoteDisplay> {
    for (display, output) in displays.iter_mut().zip(outputs) {
        let device = crate::displays_windows::display_device_name_text(&output.device_name);
        display.modes = crate::displays_windows::windows_display_mode_options(&device).map(|options| options.menu).unwrap_or_default();
    }
    displays
}

/// `--restore-displays <파일>` 모드가 부른다 — 세션 백엔드를 만들지 않는다(입력 · 화면 유지를 건드릴 일이 없다).
pub(crate) fn restore_display_modes_on_this_os(entries: &[DisplayRestoreEntry]) {
    #[cfg(windows)]
    crate::displays_windows::restore_windows_display_modes(entries);
    // 환경 변수의 DISPLAY 로 붙는다(원격 도입 설계서 §10-Q). Wayland 세션은 해상도를 바꾸지 않으니 붙지 않는 것으로 끝난다.
    #[cfg(target_os = "linux")]
    {
        let env = |name: &str| std::env::var(name).ok();
        let display = crate::desktop_x11::x11_display_for_session(env("DISPLAY").as_deref(), env("WAYLAND_DISPLAY").as_deref(), env("XDG_SESSION_TYPE").as_deref());
        match display.and_then(|display| crate::displays_x11::X11DisplayConnection::open(&display)) {
            Ok(x) => crate::displays_x11::restore_x11_display_modes(&x, entries),
            Err(reason) => agent_log!("{} display modes were not restored: {reason}", entries.len()),
        }
    }
    #[cfg(target_os = "macos")]
    crate::displays_macos::restore_macos_display_modes(entries);
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    agent_log!("{} display modes were not restored: this OS never changes them", entries.len());
}

pub(crate) enum DesktopBackend {
    /// 이 OS·빌드에 실제 백엔드가 아직 없다 — 화면은 잡히지 않고 입력은 버려진다.
    // Windows · macOS 빌드는 이 변형을 만들지 않는다(테스트만 쓴다).
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
    Unavailable,
    #[cfg(windows)]
    Windows(WindowsDesktop),
    #[cfg(target_os = "linux")]
    X11(crate::desktop_x11::X11Desktop),
    #[cfg(target_os = "linux")]
    Wayland(crate::desktop_wayland::WaylandDesktop),
    #[cfg(target_os = "macos")]
    MacOs(crate::desktop_macos::MacDesktop),
    #[cfg(feature = "fake-agent")]
    Fake(FakeDesktop),
}

// 가짜가 없는 빌드에서는 남는 분기들이 인자 일부를 쓰지 않는다(세션 시작 · 끝의 상대 이름 · 권한 · 무인 여부 · 종료 사유는 가짜의
// 기록에만 실린다) — 실제 백엔드가 그 인자를 쓰게 되면 지운다.
#[cfg_attr(not(feature = "fake-agent"), allow(unused_variables))]
impl DesktopBackend {
    /// 가짜가 아닌 실행이 쓰는 백엔드. `session_end_queued` = 주 루프가 아직 꺼내지 않은 세션의 끝이 있는가 — 주 스레드를 오래
    /// 막는 백엔드(Wayland 의 동의 창 대기)가 그 사이에 끝난 세션을 알아채는 데 쓴다.
    // 그 표시를 쓰는 백엔드는 Wayland 뿐이다.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub(crate) fn for_this_os(session_end_queued: impl Fn() -> bool + Send + 'static) -> Self {
        #[cfg(windows)]
        {
            Self::Windows(WindowsDesktop::new())
        }
        #[cfg(target_os = "linux")]
        {
            let env = |name: &str| std::env::var(name).ok();
            if crate::desktop_wayland::linux_session_is_wayland(env("WAYLAND_DISPLAY").as_deref(), env("XDG_SESSION_TYPE").as_deref()) {
                return Self::Wayland(crate::desktop_wayland::WaylandDesktop::new(Box::new(session_end_queued)));
            }
            let display = crate::desktop_x11::x11_display_for_session(env("DISPLAY").as_deref(), env("WAYLAND_DISPLAY").as_deref(), env("XDG_SESSION_TYPE").as_deref());
            match display.and_then(|display| crate::desktop_x11::X11Desktop::connect(&display)) {
                Ok(desktop) => Self::X11(desktop),
                Err(reason) => {
                    agent_log!("no desktop backend: {reason}");
                    Self::Unavailable
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOs(crate::desktop_macos::MacDesktop::new())
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            Self::Unavailable
        }
    }

    /// 세션에 OS 권한이 빠졌는가(macOS 의 화면 기록 · 손쉬운 사용) — 세션 가드가 `HostNotice { permissionNeeded }` 를 보낸다. 빠졌으면
    /// OS 의 허용 창도 띄운다. 권한을 따로 받지 않는 OS 는 언제나 false.
    pub(crate) fn missing_permission(&mut self, permission: RemotePermission) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.missing_permission(permission),
            // 동의 창의 원격 조작 스위치를 켜지 않은 제어 세션.
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.missing_permission(permission),
            _ => false,
        }
    }

    /// 호스트 화면에 화면 공유 동의 창이 떠 있어 디스플레이 목록이 사용자가 누른 뒤에야 나오는가(Wayland 포털). 세션 가드가
    /// `HostNotice { needsLocalConsent }` 를 보낸다.
    pub(crate) fn awaiting_local_consent(&mut self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.awaiting_local_consent(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.awaiting_local_consent,
            _ => false,
        }
    }

    /// 호스트 앞의 사용자가 공유를 멈췄는가(동의 창 취소 · GNOME 상단 표시줄의 공유 중지) — 세션 가드가 세션을 `hostStopped` 로 끝낸다.
    /// 호스트에 그런 단추가 없는 백엔드는 언제나 false.
    pub(crate) fn host_stopped_sharing(&self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.host_stopped_sharing(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.host_stopped_sharing,
            _ => false,
        }
    }

    /// 호스트 앞의 사용자가 화면 공유 동의 창에 기한 안에 답하지 않았는가(Wayland 포털 — `displays` 가 정한다). 세션 가드가 세션을
    /// `hostConsentTimedOut` 으로 끝낸다. 동의 창이 없는 백엔드는 언제나 false.
    pub(crate) fn host_consent_timed_out(&self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.host_consent_timed_out(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.host_consent_timed_out,
            _ => false,
        }
    }

    /// 세션 시작에 뷰어에 알릴 목록. 비어 있으면 잡을 화면이 없다 — 세션 가드가 `HostNotice { noDisplay }` 를 보낸다.
    pub(crate) fn displays(&mut self) -> Vec<RemoteDisplay> {
        match self {
            Self::Unavailable => Vec::new(),
            #[cfg(windows)]
            Self::Windows(desktop) => {
                desktop.offered = crate::displays_windows::enumerate_dxgi_display_outputs();
                desktop.captured = None;
                with_windows_display_modes(crate::display_layout::remote_displays_from_outputs(&desktop.offered), &desktop.offered)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.displays(),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.displays(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.displays(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.displays(),
        }
    }

    /// 모니터 고르기 카드의 축소 화면을 찍을 모니터들(`capture_snapshot::snapshot_requests`). 비어 있으면 찍을 것이 없다 — Wayland 는
    /// 포털 동의로 고른 모니터 하나만 잡을 수 있고 그것은 지금 영상이다.
    pub(crate) fn snapshot_requests(&self) -> Vec<(u32, crate::native_capture::NativeCaptureArgs)> {
        match self {
            #[cfg(windows)]
            Self::Windows(desktop) => crate::capture_snapshot::snapshot_requests(&desktop.offered, desktop.captured.as_ref(), |output| {
                let source = crate::native_capture::NativeCaptureSource::Dxgi { adapter_index: output.adapter_index, output_index: output.output_index };
                (source, output.desktop_rect.width, output.desktop_rect.height)
            }),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.snapshot_requests(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.snapshot_requests(),
            _ => Vec::new(),
        }
    }

    /// 그 디스플레이를 그 품질 단으로, 뷰어 상자 안으로 잡는 캡쳐 자식의 인코더 후보를 시도 순서대로(§6.2). 비어 있으면 띄울 캡쳐가 없다.
    /// 이 호출부터 포인터 좌표는 그 디스플레이 안의 자리로 읽힌다 — 뷰어가 보는 화면과 포인터가 가는 화면이 같아야 한다.
    /// `screen_codec` = 뷰어가 gsc1 을 풀 수 있다(`CaptureStart.screen_codec`) — gsc 후보를 맨 앞에 둔다.
    // 품질 단은 H.264 후보가 있는 백엔드(Windows · macOS · Windows 의 가짜)만 쓴다 — Linux 의 후보는 gsc 뿐이다.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_variables))]
    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        match self {
            Self::Unavailable => Vec::new(),
            #[cfg(windows)]
            Self::Windows(desktop) => {
                use crate::display_layout::{current_display_id, display_output_for_id};
                let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
                let display_id = current_display_id(&desktop.offered, &outputs, display_id);
                desktop.input.aim_pointer_at(crate::inject_windows::windows_pointer_target(&outputs, display_id));
                desktop.captured = display_output_for_id(&outputs, display_id).copied();
                windows_capture_child_specs(&outputs, display_id, rung, viewer_box, screen_codec)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.capture_child_specs(display_id, viewer_box, screen_codec),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.capture_child_specs(display_id, viewer_box, screen_codec),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.capture_child_specs(display_id, rung, viewer_box, screen_codec),
            // 가짜는 모니터마다 같은 시험 무늬이고 품질 단이 없다 — 뷰어 상자는 지킨다(넘으면 뷰어 net 이 끊는다). 장면 벤치만 단을 따른다.
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => crate::capture_args::fake_capture_child_specs(viewer_box, rung, screen_codec),
        }
    }

    /// 보조 화면(모니터를 새 창으로)의 인코더 후보 — `capture_child_specs` 와 달리 주 화면의 캡쳐 대상 · 포인터 기준을 건드리지 않는다.
    /// 번호는 마지막으로 알린 목록의 것이다. 비어 있으면 그 모니터를 따로 잡을 수 없다(Wayland 는 포털이 고른 하나뿐).
    /// `screen_codec` = 뷰어가 보조 화면도 gsc1 로 받는다(`ViewCaptureStart.screen_codec`) — 주 화면과 같이 gsc 후보를 맨 앞에 둔다. 당김은
    /// 화면 번호를 단 `ScreenRequest` 가 그 화면 감독의 자식 stdin 으로 간다(`SessionGuard::screen_capture_for_view`).
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(unused_variables))]
    pub(crate) fn view_capture_child_specs(&self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
        match self {
            #[cfg(windows)]
            Self::Windows(desktop) => windows_capture_child_specs(&desktop.offered, display_id, rung, viewer_box, screen_codec),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.view_capture_child_specs(display_id, viewer_box, screen_codec),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.view_capture_child_specs(display_id, rung, viewer_box, screen_codec),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) if display_id < fake.display_count => crate::capture_args::fake_capture_child_specs(viewer_box, rung, screen_codec),
            _ => Vec::new(),
        }
    }

    /// 이 뒤의 포인터 좌표를 그 디스플레이(마지막으로 알린 목록의 번호) 안의 자리로 읽는다 — 보조 화면 창과 주 화면 창의 입력이 오갈 때.
    #[cfg_attr(not(any(windows, target_os = "linux", target_os = "macos")), allow(unused_variables))]
    pub(crate) fn aim_pointer_at_display(&mut self, display_id: u32) {
        match self {
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if let Some(target) = crate::inject_windows::windows_pointer_target(&desktop.offered, display_id) {
                    desktop.input.aim_pointer_at(Some(target));
                }
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.aim_pointer_at_display(display_id),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.aim_pointer_at_display(display_id),
            _ => {}
        }
    }

    /// 마지막으로 알린 뒤 모니터 구성이 바뀌었는가(§11.3) — 세션 동안 1초마다 불린다. 바뀌었으면 포인터 기준을 새 배치로 옮기고
    /// 할 일을 돌려준다(목록을 알리고 캡쳐를 다시 띄우는 것은 세션 가드).
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        match self {
            Self::Unavailable => None,
            // 꽂고 뽑기 · 해상도 · 주 모니터를 바꿀 때 오는 창 메시지(WM_DISPLAYCHANGE)는 최상위 창에만 오는데 도우미에는 창이 없다.
            // DXGI 를 다시 세는 값(이 개발기 출력 5개, 디버그 빌드 0.7~2.4ms)이 1초 틱에 싸고, 캡쳐가 쓰는 바로 그 목록이라 놓치는 변화가 없다.
            #[cfg(windows)]
            Self::Windows(desktop) => {
                let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
                let mut change = crate::display_layout::plan_display_change(&desktop.offered, &outputs, desktop.captured.as_ref())?;
                let display_id = change.capture.display_id();
                desktop.input.aim_pointer_at(display_id.and_then(|id| crate::inject_windows::windows_pointer_target(&outputs, id)));
                desktop.captured = display_id.and_then(|id| outputs.get(id as usize).copied());
                change.displays = with_windows_display_modes(change.displays, &outputs);
                desktop.offered = outputs;
                Some(change)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.display_change(),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.display_change(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.display_change(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.display_change.take(),
        }
    }

    /// 세션이 열렸다. Windows 의 제어 세션은 권한 입력 중계를 부른다(부록 D-6). 화면 유지는 `keep_screen_awake` 가 건다.
    /// 가짜는 기록에 남긴다. 짝은 세션 종료 정리의 `finish_desktop_session` 이다.
    pub(crate) fn start_desktop_session(&mut self, label: &str, permission: RemotePermission, unattended: bool) {
        match self {
            Self::Unavailable => {}
            // 테스트 백엔드(`wakes_the_screen` 이 false)는 예약 작업을 부르지도 파이프를 만들지도 않는다.
            #[cfg(windows)]
            Self::Windows(desktop) => {
                // `--logon-child` 는 자신이 SYSTEM 이라 중계가 필요 없고, 예약 작업을 부를 사용자도 없다(remote-logon-screen §4.2)
                if permission == RemotePermission::Control && desktop.wakes_the_screen && !desktop.logon_child {
                    let relay = match crate::input_relay_windows::this_process_session_id() {
                        Ok(session_id) => crate::input_relay_windows::ElevatedInputRelayLink::request(session_id),
                        Err(error) => {
                            agent_log!("the elevated input relay was not requested: this process's Windows session could not be read: {error}");
                            None
                        }
                    };
                    desktop.input.attach_elevated_relay(relay);
                }
            }
            #[cfg(target_os = "linux")]
            Self::X11(_) => {}
            #[cfg(target_os = "linux")]
            Self::Wayland(_) => {}
            #[cfg(target_os = "macos")]
            Self::MacOs(_) => {}
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.lock_requested = false;
                fake.append_line(serde_json::json!({ "marker": "sessionStart", "label": label, "permission": permission, "unattended": unattended }).to_string());
            }
        }
    }

    pub(crate) fn inject(&mut self, events: &[RemoteInputEvent]) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => desktop.input.inject(events),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.inject(events),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.inject(events),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.inject(events),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                for event in events {
                    match serde_json::to_string(event) {
                        Ok(line) => fake.append_line(line),
                        Err(error) => agent_log!("an input event was not recorded in the fake input log: {error}"),
                    }
                }
            }
        }
    }

    /// 눌린 키 장부가 낸 up 이벤트를 주입한다(`ReleaseAll` · 세션 종료 정리의 첫 단계).
    pub(crate) fn release_inputs(&mut self, up_events: &[RemoteInputEvent]) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if !up_events.is_empty() {
                    agent_log!("releasing {} held keys and mouse buttons", up_events.len());
                }
                desktop.input.inject(up_events);
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.release_inputs(up_events),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.release_inputs(up_events),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.release_inputs(up_events),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "releaseAll", "released": up_events }).to_string()),
        }
    }

    /// 세션 시작과 그 뒤 1초마다: 잠금 없는 화면 보호기가 떠 있으면 걷고, 세션 동안 화면이 꺼지거나 화면 보호기로 넘어가지 않게 한다
    /// (§13-Q46 · Q39 ②). 그 위에서는 화면도 못 잡고 입력도 화면 보호기로 간다 — 원격 PC 앞에 사람이 없어도 접속이 되어야 한다.
    /// 테스트 백엔드(`wakes_the_screen` 이 false)는 지금 쓰고 있는 PC 의 화면 보호기 · 전원 요청을 건드리지 않는다.
    pub(crate) fn keep_screen_awake(&mut self) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if !desktop.wakes_the_screen {
                    return;
                }
                crate::screen_saver_windows::close_unlocked_screen_saver();
                if desktop.display_kept_on.is_none() {
                    match crate::screen_saver_windows::DisplayKeptOn::request() {
                        Ok(kept) => {
                            desktop.display_kept_on = Some(kept);
                            // 세션마다 한 번(요청을 건 직후) — 요청이 걸린 뒤에 켜야 켠 화면이 다시 꺼지지 않는다.
                            crate::screen_saver_windows::wake_sleeping_display();
                        }
                        // 다음 확인 때 다시 건다 — 그동안 화면 보호기가 뜨면 위에서 걷는다.
                        Err(error) => agent_log!("the display could not be kept on for the session: {error}"),
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.keep_screen_awake(),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.keep_screen_awake(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.keep_screen_awake(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => {}
        }
    }

    /// 제어 세션의 클립보드 동기화가 쓸 클립보드(§7.7). None = 이 백엔드에서는 하지 않는다: `Unavailable`(화면도 입력도 없는 세션이다),
    /// XWayland 가 없는 Wayland 세션과 테스트 백엔드(`wakes_the_screen` 이 false — 지금 쓰고 있는 PC 의 클립보드를 건드리지 않는다).
    pub(crate) fn host_clipboard_access(&self) -> Option<crate::host_clipboard::HostClipboardAccess> {
        match self {
            Self::Unavailable => None,
            #[cfg(windows)]
            Self::Windows(desktop) => desktop.wakes_the_screen.then_some(crate::host_clipboard::HostClipboardAccess::Os),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.wakes_the_screen.then_some(crate::host_clipboard::HostClipboardAccess::Os),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.host_clipboard_access(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.wakes_the_screen.then_some(crate::host_clipboard::HostClipboardAccess::Os),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => match crate::host_clipboard::FakeHostClipboard::open(&fake.input_log_path, fake.host_clipboard_copy.clone()) {
                Ok(clipboard) => Some(crate::host_clipboard::HostClipboardAccess::Fake(clipboard)),
                Err(error) => {
                    agent_log!("fake input log {} could not be opened for the fake clipboard: {error}", fake.input_log_path.display());
                    None
                }
            },
        }
    }

    /// 캡쳐 감독 루프가 "인코더 탓이 아닌 끝남"을 가르는 데 쓰는 질의(§13-Q46). 입력 데스크톱이 따로 없는 백엔드는 언제나 false.
    pub(crate) fn capture_desktop_probe(&self) -> fn() -> bool {
        match self {
            // `--logon-child` 의 캡쳐는 SYSTEM 이 입력 데스크톱에 띄운다 — 데스크톱 전환으로 끝난 실행은 원본 탓(종료 코드)으로 다시 띄운다(검토 I5)
            #[cfg(windows)]
            Self::Windows(desktop) if desktop.logon_child => || false,
            #[cfg(windows)]
            Self::Windows(_) => crate::capture_dxgi_windows::dxgi_screen_is_unavailable,
            _ => || false,
        }
    }

    /// 지금 원격 입력이 닿는가(§7.5). 잴 수단이 없는 백엔드는 닿는다고 답한다 — 뷰어에 알릴 것이 없다.
    pub(crate) fn control_reach(&self) -> DesktopControlReach {
        match self {
            Self::Unavailable => DesktopControlReach::Reachable,
            #[cfg(windows)]
            Self::Windows(desktop) => crate::control_reach_windows::observe_windows_control_reach(
                desktop.own_integrity_rid,
                desktop.input.elevated_relay_connected(),
                desktop.input.elevated_relay_follows_input_desktop(),
            ),
            // X 서버에는 승격 창(UIPI)도 보안 데스크톱도 없다 — XTEST 입력은 어느 창에나 닿는다. 화면 보호기 · 잠금 화면은 그 프로그램이
            // 키보드 · 포인터를 잡은(grab) 창일 뿐이라 입력이 그 창으로 가는데, 그것을 "닿지 않음"으로 가를 표준 질의가 없다.
            #[cfg(target_os = "linux")]
            Self::X11(_) => DesktopControlReach::Reachable,
            // 포털 입력은 컴포지터가 실제 장치처럼 넣는다 — 승격 창 같은 "닿지 않는 창"이 없다. 입력을 허락받지 못한 것은 세션 시작에 한 번
            // 알린다(`missing_permission`). 잠금 화면 위에서 어떻게 되는지는 아직 재지 않았다.
            #[cfg(target_os = "linux")]
            Self::Wayland(_) => DesktopControlReach::Reachable,
            // 손쉬운 사용 권한이 없는 것은 세션 시작에 한 번 알린다(`missing_permission`). 잠금 화면 · 보안 입력(암호 칸)을 가를
            // 질의는 아직 재지 않았다.
            #[cfg(target_os = "macos")]
            Self::MacOs(_) => DesktopControlReach::Reachable,
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.control_reach,
        }
    }

    /// 승격 창 알림을 뷰어에 보내는 순간 로그에 남길 근거(전경 창 프로세스). 그 알림을 내는 백엔드만 Some.
    pub(crate) fn elevated_window_evidence(&self) -> Option<String> {
        match self {
            #[cfg(windows)]
            Self::Windows(_) => Some(crate::control_reach_windows::describe_foreground_window_process()),
            _ => None,
        }
    }

    /// 세션 종료 정리의 한 단계(눌린 키 해제 · 캡쳐 정지 뒤).
    pub(crate) fn finish_desktop_session(&mut self, reason: RemoteSessionEndReason) {
        match self {
            Self::Unavailable => {}
            // 화면 유지 요청과 권한 입력 중계는 세션과 수명이 같다 — 세션 정리에서 언제나 도는 이 단계에서 놓는다. 눌린 키 해제는
            // 앞 단계(`release_inputs`)에서 아직 붙어 있는 중계로 나갔다 — 승격 창에 눌린 키도 떼어진다.
            #[cfg(windows)]
            Self::Windows(desktop) => {
                desktop.display_kept_on = None;
                desktop.input.attach_elevated_relay(None);
            }
            // X 서버의 화면 보호기는 1초마다 유휴 시간을 되돌릴 뿐이라 놓을 것이 없다.
            #[cfg(target_os = "linux")]
            Self::X11(_) => {}
            // 포털 세션은 접속 세션과 수명이 같다 — 닫아야 호스트의 "화면 공유 중" 표시가 내려간다.
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.finish_desktop_session(),
            // 화면 유지 요청은 세션과 수명이 같다.
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.finish_desktop_session(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "sessionEnd", "reason": reason }).to_string()),
        }
    }

    /// 뷰어가 고른 해상도로 바꾼다(원격 도입 설계서 §8-N). `display_id` = 마지막으로 알린 목록의 번호 — 알린 적 없는 번호 · 그 사이
    /// 사라진 모니터는 거절한다(주 모니터로 돌리지 않는다). 값은 방금 다시 센 그 모니터의 목록에 있어야 한다. 바꿀 길이 없는 백엔드는
    /// 언제나 Err — 그 백엔드는 메뉴를 싣지 않아 뷰어가 청하지도 않는다.
    pub(crate) fn set_display_mode(&mut self, display_id: u32, wanted: RemoteDisplayMode) -> Result<DisplayModeSet, String> {
        match self {
            #[cfg(windows)]
            Self::Windows(desktop) => {
                use crate::display_layout::{plan_display_mode_request, DisplayModeRequestPlan, LayoutDisplayOutput};
                let offered = desktop.offered.get(display_id as usize).ok_or_else(|| format!("display {display_id} was never offered"))?;
                let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
                let output = outputs.iter().find(|output| output.is_same_display(offered)).ok_or_else(|| format!("display {display_id} is gone"))?;
                let device = crate::displays_windows::display_device_name_text(&output.device_name);
                let options = crate::displays_windows::windows_display_mode_options(&device).ok_or_else(|| format!("display {device} has no readable mode"))?;
                match plan_display_mode_request(&options, wanted) {
                    DisplayModeRequestPlan::Apply => {}
                    DisplayModeRequestPlan::AlreadyCurrent => return Err(format!("display {device} already runs at {}x{}", wanted.width, wanted.height)),
                    DisplayModeRequestPlan::NotOffered => return Err(format!("display {device} does not offer {}x{}", wanted.width, wanted.height)),
                }
                if !desktop.wakes_the_screen {
                    return Err("the test backend never changes this PC's display mode".to_string());
                }
                crate::displays_windows::change_windows_display_mode(&device, wanted)?;
                Ok(DisplayModeSet { device, from: options.current, to: wanted })
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.set_display_mode(display_id, wanted),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.set_display_mode(display_id, wanted),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.set_display_mode(display_id, wanted),
            _ => Err("this desktop backend cannot change display modes".to_string()),
        }
    }

    /// 세션이 바꾼 해상도를 되돌린다 — 세션 끝 정리의 한 단계(`RestoreDisplayModes`). 바꾼 것이 없으면 아무것도 하지 않는다.
    /// 테스트 백엔드(`recording_inputs`)는 OS 를 부르지 않는다.
    pub(crate) fn restore_display_modes(&mut self, entries: &[DisplayRestoreEntry]) {
        if entries.is_empty() {
            return;
        }
        match self {
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if desktop.wakes_the_screen {
                    restore_display_modes_on_this_os(entries);
                } else {
                    agent_log!("display modes were not restored: the test backend never changes this PC's display mode");
                }
            }
            // 세션이 쓰던 X 연결로 되돌린다 — 테스트 백엔드는 X 서버를 건드리지 않는다.
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.restore_display_modes(entries),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.restore_display_modes(entries),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.restore_display_modes(entries),
            _ => restore_display_modes_on_this_os(entries),
        }
    }

    /// 이 백엔드가 데스크톱을 잠글 수 있는가(설계서 §8-K) — 세션 시작에 net 으로 가 `HelloAck.can_lock` 이 된다. false 면 뷰어가
    /// [잠그기] · "끝나면 잠그기"를 그리지 않는다.
    pub(crate) fn can_lock(&self) -> bool {
        match self {
            Self::Unavailable => false,
            #[cfg(windows)]
            Self::Windows(_) => true,
            #[cfg(target_os = "linux")]
            Self::X11(_) | Self::Wayland(_) => crate::desktop_lock::linux_can_lock(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.can_lock(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => true,
        }
    }

    /// 세션 끝 정리(무인 세션 · "끝나면 잠그기")와 뷰어의 [잠그기]가 부른다. 테스트 백엔드(`recording_inputs`)는 OS 를 부르지 않는다 —
    /// `cargo test` 가 이 PC 를 잠그지 않게.
    pub(crate) fn lock_desktop(&mut self) {
        match self {
            Self::Unavailable => agent_log!("the desktop was not locked: this build has no way to lock it"),
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if desktop.logon_child {
                    // 주입이 이 스레드를 Winlogon 에 붙여 뒀을 수 있다 — `LockWorkStation` 은 기본 데스크톱에 붙은 SYSTEM 스레드에서 쟀다(P0 8).
                    // 새 스레드는 프로세스의 처음 데스크톱(서비스가 준 `winsta0\default`)에 붙는다
                    if std::thread::spawn(crate::desktop_lock::lock_windows_workstation).join().is_err() {
                        agent_log!("the desktop was not locked: the locking thread panicked");
                    }
                } else if desktop.wakes_the_screen {
                    crate::desktop_lock::lock_windows_workstation();
                } else {
                    agent_log!("the desktop was not locked: the test backend never locks this PC");
                }
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.lock_desktop(),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.lock_desktop(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.lock_desktop(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.lock_requested = true;
                fake.append_line(serde_json::json!({ "marker": "lockRequested" }).to_string());
            }
        }
    }

    /// 잠근 뒤 실제로 잠겼는지(§5.5) — `SessionEnded { locked }` 에 실린다. 잠금은 비동기라 `DESKTOP_LOCK_CONFIRM_TIMEOUT`(2초)까지 본다.
    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        match self {
            Self::Unavailable => false,
            #[cfg(windows)]
            Self::Windows(desktop) => {
                desktop.wakes_the_screen
                    && crate::desktop_lock::desktop_locked_within(crate::desktop_lock::DESKTOP_LOCK_CONFIRM_TIMEOUT, crate::capture_dxgi_windows::windows_session_is_locked, std::thread::sleep)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.desktop_is_locked(),
            #[cfg(target_os = "linux")]
            Self::Wayland(desktop) => desktop.desktop_is_locked(),
            #[cfg(target_os = "macos")]
            Self::MacOs(desktop) => desktop.desktop_is_locked(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.lock_requested,
        }
    }
}

/// Windows 의 실제 백엔드.
#[cfg(windows)]
pub(crate) struct WindowsDesktop {
    input: crate::inject_windows::WindowsInputInjector,
    /// 전경 창의 무결성 수준과 견줄 이 프로세스의 값(§7.5).
    own_integrity_rid: u32,
    /// 세션 동안 화면 보호기를 걷고 화면 유지를 요청하는가(`keep_screen_awake`). 출하 경로(`new`)는 언제나 true, 테스트의
    /// `recording_inputs` 만 false 다 — `cargo test` 가 지금 쓰고 있는 PC 의 화면 보호기 · 전원 요청 · 클립보드를 건드리지 않고
    /// **이 PC 를 잠그지 않게** 한다(`lock_desktop`).
    wakes_the_screen: bool,
    /// 뷰어(net)에 마지막으로 알린 목록 — net 이 쓰는 디스플레이 번호는 이 목록의 자리다(§11.3).
    offered: Vec<crate::displays_windows::DxgiDisplayOutput>,
    /// 지금 캡쳐 · 포인터가 가리키는 출력. None = 이 세션에서 아직 잡지 않았다.
    captured: Option<crate::displays_windows::DxgiDisplayOutput>,
    /// 세션 동안만 Some — 화면이 꺼지거나 화면 보호기로 넘어가지 않게 거는 전원 요청(`keep_screen_awake`).
    display_kept_on: Option<crate::screen_saver_windows::DisplayKeptOn>,
    /// `--logon-child`(SYSTEM, `for_logon_child`) — 권한 입력 중계를 부르지 않고 캡쳐 · 주입 · 잠금이 입력 데스크톱을 직접 다룬다.
    logon_child: bool,
}

#[cfg(windows)]
impl WindowsDesktop {
    /// 다른 스레드가 생기기 전에 만든다 — DPI 인식은 프로세스가 좌표를 처음 다루기 전에 선언해야 한다.
    pub(crate) fn new() -> Self {
        Self::with_input_injector(crate::inject_windows::WindowsInputInjector::sending_to_os(), true)
    }

    /// `--logon-child` 의 백엔드(remote-logon-screen §4.2): 주입은 입력 데스크톱을 따라가고 SAS 는 세션 0 자식으로 낸다.
    pub(crate) fn for_logon_child() -> Self {
        Self { logon_child: true, ..Self::with_input_injector(crate::inject_windows::WindowsInputInjector::sending_to_os_as_logon_child(), true) }
    }

    /// 넣을 입력을 `recorded` 에 모으기만 하고 화면 보호기 · 전원 요청을 건드리지 않는 백엔드 — 테스트가 실제 키보드 · 마우스 ·
    /// 화면을 건드리지 않고 세션을 Windows 변환까지 돌린다. 디스플레이 열거와 `control_reach` 는 실제 OS 를 읽는다(읽기만 한다).
    #[cfg(test)]
    pub(crate) fn recording_inputs(recorded: std::sync::Arc<std::sync::Mutex<Vec<crate::inject_windows::WindowsInjectedInput>>>) -> Self {
        Self::with_input_injector(crate::inject_windows::WindowsInputInjector::recording(recorded), false)
    }

    fn with_input_injector(input: crate::inject_windows::WindowsInputInjector, wakes_the_screen: bool) -> Self {
        crate::displays_windows::declare_per_monitor_dpi_awareness();
        let own_integrity_rid = crate::control_reach_windows::this_process_integrity_rid().unwrap_or_else(|error| {
            // 시작 검사(`run_remote_agent`)가 같은 값을 읽고 통과한 뒤다. 그래도 못 읽으면 일반 사용자 프로세스의 수준으로 견준다 —
            // 틀려도 어긋나는 것은 뷰어에 보내는 알림뿐이다.
            agent_log!("the integrity level of this process could not be read, so elevated windows are judged against a medium level: {error}");
            crate::control_reach_windows::MEDIUM_INTEGRITY_RID
        });
        Self { input, own_integrity_rid, wakes_the_screen, offered: Vec::new(), captured: None, display_kept_on: None, logon_child: false }
    }
}

/// 고른 출력의 후보를 시도 순서대로. 출력이 하나도 없으면 빈 목록이다 — 세션 가드가 `noDisplay` 를 알린다.
#[cfg(windows)]
fn windows_capture_child_specs(outputs: &[crate::displays_windows::DxgiDisplayOutput], display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: bool) -> Vec<CaptureChildSpec> {
    use crate::capture_args::{screen_codec_capture_child_spec, windows_capture_child_specs_for_source, WindowsCaptureSource};
    use crate::native_capture::NativeCaptureSource;
    let Some(output) = crate::display_layout::display_output_for_id(outputs, display_id) else { return Vec::new() };
    let source = WindowsCaptureSource { adapter_index: output.adapter_index, output_index: output.output_index, width: output.desktop_rect.width, height: output.desktop_rect.height };
    let dxgi = NativeCaptureSource::Dxgi { adapter_index: source.adapter_index, output_index: source.output_index };
    let screen_codec = screen_codec.then(|| screen_codec_capture_child_spec(dxgi, source.width, source.height, viewer_box));
    screen_codec.into_iter().chain(windows_capture_child_specs_for_source(&source, rung, viewer_box)).collect()
}

/// 가짜 모드(e2e 용): 입력을 주입하지 않고 파일에 JSON Lines 로 적는다. 받은 입력 이벤트는 와이어 모양 그대로 한 줄씩,
/// 도우미가 한 일은 `{"marker": …}` 줄로 남는다.
#[cfg(feature = "fake-agent")]
pub(crate) struct FakeDesktop {
    input_log_path: std::path::PathBuf,
    input_log: std::fs::File,
    lock_requested: bool,
    /// `control_reach` 의 답. 가짜에는 승격 창도 보안 화면도 없어 늘 "닿는다"다 — 주 루프의 알림 배선을 재는 테스트만 바꾼다.
    pub(crate) control_reach: DesktopControlReach,
    /// `display_change` 의 답(한 번 꺼내면 비워진다). 가짜의 모니터 구성은 바뀔 일이 없다 — 세션 가드의 배선을 재는 테스트만 넣는다.
    pub(crate) display_change: Option<DisplayChange>,
    /// 제어 세션이 시작된 뒤 호스트에서 이것을 복사한 것처럼 보인다(호스트 → 뷰어 클립보드 시험). 프로세스 시험 · e2e 는
    /// `crate::FAKE_AGENT_HOST_CLIPBOARD_ENV` 로 준다.
    pub(crate) host_clipboard_copy: Option<String>,
    /// `awaiting_local_consent` 의 답. 가짜에는 동의 창이 없다 — 세션 가드의 알림 배선을 재는 테스트만 켠다.
    pub(crate) awaiting_local_consent: bool,
    /// `host_stopped_sharing` 의 답. 세션 가드의 배선을 재는 테스트만 켠다.
    pub(crate) host_stopped_sharing: bool,
    /// `host_consent_timed_out` 의 답. 세션 가드의 배선을 재는 테스트만 켠다.
    pub(crate) host_consent_timed_out: bool,
    /// 가짜 모니터의 지금 해상도(`FAKE_DISPLAY_MODES` 중 하나). 캡쳐(시험 무늬)는 이 값과 상관없이 같은 크기다.
    display_mode: RemoteDisplayMode,
    /// 모니터 수(`capture_args::fake_display_count`) — 번호 0(주) · 1. 해상도를 바꾸는 것은 0 번뿐이다.
    pub(crate) display_count: u32,
}

#[cfg(feature = "fake-agent")]
impl FakeDesktop {
    pub(crate) fn open(input_log_path: &std::path::Path) -> std::io::Result<Self> {
        // 이어 쓴다 — 도우미는 세션마다 새로 뜨고 e2e 는 한 파일에서 여러 세션을 읽는다.
        let input_log = std::fs::OpenOptions::new().create(true).append(true).open(input_log_path)?;
        Ok(Self {
            input_log_path: input_log_path.to_path_buf(),
            input_log,
            lock_requested: false,
            control_reach: DesktopControlReach::Reachable,
            display_change: None,
            host_clipboard_copy: std::env::var(crate::FAKE_AGENT_HOST_CLIPBOARD_ENV).ok(),
            awaiting_local_consent: false,
            host_stopped_sharing: false,
            host_consent_timed_out: false,
            display_mode: FAKE_DISPLAY_MODES[0],
            display_count: crate::capture_args::fake_display_count(),
        })
    }

    fn displays(&self) -> Vec<RemoteDisplay> {
        (0..self.display_count)
            .map(|id| {
                let mode = if id == 0 { self.display_mode } else { FAKE_DISPLAY_MODES[0] };
                RemoteDisplay { id, width: mode.width, height: mode.height, primary: id == 0, modes: FAKE_DISPLAY_MODES.to_vec() }
            })
            .collect()
    }

    /// 가짜는 화면을 바꾸지 않고 기록만 한다 — 바뀐 구성은 실제처럼 `display_change` 로 나간다(캡쳐를 다시 띄운다).
    fn set_display_mode(&mut self, display_id: u32, wanted: RemoteDisplayMode) -> Result<DisplayModeSet, String> {
        if display_id != 0 {
            return Err(format!("display {display_id} was never offered"));
        }
        if !FAKE_DISPLAY_MODES.contains(&wanted) || wanted == self.display_mode {
            return Err(format!("the fake display does not change to {}x{}", wanted.width, wanted.height));
        }
        let from = std::mem::replace(&mut self.display_mode, wanted);
        self.append_line(serde_json::json!({ "marker": "displayModeSet", "width": wanted.width, "height": wanted.height }).to_string());
        self.display_change = Some(DisplayChange { displays: self.displays(), capture: DisplayChangeCapture::Restart { display_id: 0 } });
        Ok(DisplayModeSet { device: FAKE_DISPLAY_DEVICE.to_string(), from, to: wanted })
    }

    /// 실제 백엔드의 "지금 값 · 메뉴와 견주기"(`display_modes_to_restore`)는 하지 않는다 — `--restore-displays` 로 새로 뜬 가짜는 지금 값을
    /// 모른다. 받은 항목을 그대로 적는다.
    pub(crate) fn restore_display_modes(&mut self, entries: &[DisplayRestoreEntry]) {
        if let Some(entry) = entries.iter().find(|entry| entry.device == FAKE_DISPLAY_DEVICE) {
            self.display_mode = entry.mode();
        }
        self.append_line(serde_json::json!({ "marker": "displaysRestored", "displays": entries }).to_string());
    }

    /// 한 줄 = write 한 번. `File` 에는 사용자 공간 버퍼가 없어 이것이 곧 flush 다 — e2e 가 줄이 적히는 즉시 읽는다.
    fn append_line(&mut self, mut line: String) {
        use std::io::Write;
        line.push('\n');
        if let Err(error) = self.input_log.write_all(line.as_bytes()) {
            agent_log!("fake input log {} was not written: {error}", self.input_log_path.display());
        }
    }
}

#[cfg(all(test, feature = "fake-agent"))]
mod fake_tests {
    use super::*;
    use crate::test_support::TempFakeInputLog;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    /// 가짜 모니터 둘(`GPV_REMOTE_FAKE_DISPLAY_COUNT=2`)이면 둘째 모니터를 보조 화면으로 열 수 있고, 뷰어가 보조 화면도 gsc1 로 받으면 gsc 가
    /// 앞이다(주 화면과 같은 순서). 없는 번호는 후보가 없다.
    #[test]
    fn extra_view_candidates_lead_with_the_screen_codec_only_when_asked() {
        let input_log = TempFakeInputLog::new("fake-two-displays");
        let mut backend = DesktopBackend::Fake(FakeDesktop::open(&input_log.0).unwrap());
        let names = |specs: Vec<CaptureChildSpec>| specs.into_iter().map(|spec| spec.encoder_name).collect::<Vec<_>>();
        // 기본은 모니터 하나 — 기존 시험 · e2e 가 그것을 전제한다
        assert_eq!(backend.displays().iter().map(|display| display.id).collect::<Vec<_>>(), [0]);
        assert!(backend.view_capture_child_specs(1, 0, DEFAULT_BOX, true).is_empty());

        let DesktopBackend::Fake(fake) = &mut backend else { unreachable!() };
        fake.display_count = 2;
        let displays = backend.displays();
        assert_eq!(displays.iter().map(|display| (display.id, display.primary)).collect::<Vec<_>>(), [(0, true), (1, false)]);
        // H.264 후보는 Windows 의 가짜에만 있다(소프트웨어 MFT — 그 OS 의 호스트를 본뜬다)
        let h264: &[&str] = if cfg!(windows) { &["h264_mf_sw"] } else { &[] };
        assert_eq!(names(backend.view_capture_child_specs(1, 0, DEFAULT_BOX, true)), [&["gsc"][..], h264].concat());
        assert_eq!(names(backend.view_capture_child_specs(1, 0, DEFAULT_BOX, false)), h264);
        assert!(backend.view_capture_child_specs(2, 0, DEFAULT_BOX, true).is_empty());
        // 주 화면과 같은 후보다
        assert_eq!(names(backend.capture_child_specs(0, 0, DEFAULT_BOX, true)), [&["gsc"][..], h264].concat());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::displays_windows::DxgiDisplayOutput;
    use gpv_remote_core::pointer::DesktopPixelRect;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn capture_candidates_capture_the_chosen_displays_output() {
        let output = |adapter_index, output_index, left| DxgiDisplayOutput {
            adapter_index,
            output_index,
            desktop_rect: DesktopPixelRect { left, top: 0, width: 1920, height: 1080 },
            device_name: [0; 32],
        };
        // 내장 패널은 Intel 이, 외장 모니터 둘은 NVIDIA 가 구동하는 노트북
        let outputs = [output(0, 0, -1920), output(1, 0, 0), output(1, 1, 1920)];
        let names_and_source = |display_id| -> Vec<(&'static str, String)> {
            windows_capture_child_specs(&outputs, display_id, 0, DEFAULT_BOX, false)
                .into_iter()
                .map(|spec| (spec.encoder_name, spec.args.windows(2).find(|pair| pair[0] == "--source").map(|pair| pair[1].clone()).unwrap_or_default()))
                .collect()
        };
        // 제조사와 상관없이 하드웨어 MFT → 소프트웨어 MFT — MFT 는 자식이 캡쳐 어댑터의 LUID 로 고른다
        assert_eq!(names_and_source(0), [("h264_mf", "dxgi:0:0".to_string()), ("h264_mf_sw", "dxgi:0:0".to_string())]);
        assert_eq!(names_and_source(2), [("h264_mf", "dxgi:1:1".to_string()), ("h264_mf_sw", "dxgi:1:1".to_string())]);
        // 사라진 번호는 주 모니터(원점의 출력)로 돌아간다
        assert_eq!(names_and_source(9), names_and_source(1));
        assert!(windows_capture_child_specs(&[], 0, 0, DEFAULT_BOX, false).is_empty());
        assert!(windows_capture_child_specs(&[], 0, 0, DEFAULT_BOX, true).is_empty());
        // 뷰어가 gsc1 을 풀 수 있으면 gsc 가 맨 앞이고, 그 뒤는 H.264 후보 그대로다(gsc 가 실패하면 내려간다)
        let with_screen_codec: Vec<_> = windows_capture_child_specs(&outputs, 2, 1, DEFAULT_BOX, true).into_iter().map(|spec| (spec.encoder_name, spec.args.join(" "))).collect();
        let without: Vec<_> = windows_capture_child_specs(&outputs, 2, 1, DEFAULT_BOX, false).into_iter().map(|spec| (spec.encoder_name, spec.args.join(" "))).collect();
        assert_eq!(with_screen_codec[0], ("gsc", "--capture --source dxgi:1:1 --encoder gsc --size 1920x1080 --fps 60 --max-kbps 8000".to_string()));
        assert_eq!(with_screen_codec[1..], without);
    }

    /// 해상도 바꾸기(§8-N)는 새 길을 내지 않는다 — 1초 감시(`display_change`)가 같은 모니터의 크기 변화를 보고 캡쳐를 새 크기로 다시 띄운다.
    #[test]
    fn a_resolution_change_restarts_the_capture_at_the_new_size() {
        use crate::display_layout::plan_display_change;
        let output = |width, height| DxgiDisplayOutput { adapter_index: 0, output_index: 0, desktop_rect: DesktopPixelRect { left: 0, top: 0, width, height }, device_name: [7; 32] };
        let (before, after) = ([output(1024, 768)], [output(1600, 900)]);
        let change = plan_display_change(&before, &after, Some(&before[0])).unwrap();
        assert_eq!(change.capture, DisplayChangeCapture::Restart { display_id: 0 });
        assert_eq!((change.displays[0].width, change.displays[0].height), (1600, 900));
        let sizes = |outputs: &[DxgiDisplayOutput]| -> Vec<String> {
            windows_capture_child_specs(outputs, 0, 0, DEFAULT_BOX, false).into_iter().map(|spec| spec.args.windows(2).find(|pair| pair[0] == "--size").map(|pair| pair[1].clone()).unwrap_or_default()).collect()
        };
        assert_eq!(sizes(&before), ["1024x768", "1024x768"]);
        assert_eq!(sizes(&after), ["1600x900", "1600x900"]);
    }
}
