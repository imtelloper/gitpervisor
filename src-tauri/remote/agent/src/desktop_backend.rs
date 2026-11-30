//! 도우미가 OS 에 하는 일(디스플레이 열거 · 입력 주입 · 세션 배너 · 잠금)의 호출 지점.
//!
//! 백엔드는 trait 가 아니라 enum 이다 — OS 마다 하나이고 한 빌드에 사는 것은 많아야 둘(실제 + 가짜)이다. 실제 백엔드는
//! Windows 와 Linux X11 에 있다: 디스플레이 열거 · 캡쳐 · 입력 주입 · 세션 배너. 잠금은 무인 접속(M2)의 몫이라 그 분기는 하지 않은
//! 일을 로그에 말하기만 한다(M1 의 세션은 전부 유인이고 유인 세션의 정리는 잠그지 않는다 — 설계서 §9.1 의 `session_lock.rs`).
//! 그 밖(macOS · Wayland 세션 · X 서버에 붙지 못한 Linux)의 가짜가 아닌 실행은 `Unavailable` 이다 — 되는 척하지 않고 빈 디스플레이
//! 목록 · 빈 후보 목록 · "잠기지 않음"을 돌려준다.

use gpv_remote_core::wire::{RemoteDisplay, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteSessionEndReason};

use crate::capture_supervisor::CaptureChildSpec;
use crate::control_reach::DesktopControlReach;

/// 뷰어가 선언한 상자(`CaptureStart.max_width`/`max_height`). 기본 상자보다 크게 선언해도 기본 상자까지만 쓴다(`capture_args`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(windows, target_os = "linux", feature = "fake-agent")), allow(dead_code))]
pub(crate) struct ViewerCaptureBox {
    pub(crate) max_width: u32,
    pub(crate) max_height: u32,
}

/// 세션 도중 바뀐 모니터 구성(§11.3)과 그에 따라 캡쳐에 할 일. 판정은 `display_layout::plan_display_change`.
// 구성 변화를 재는 백엔드는 Windows 와 X11 이다(가짜는 테스트만 만든다).
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayChange {
    pub(crate) displays: Vec<RemoteDisplay>,
    pub(crate) capture: DisplayChangeCapture,
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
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

pub(crate) enum DesktopBackend {
    /// 이 OS·빌드에 실제 백엔드가 아직 없다 — 화면은 잡히지 않고 입력은 버려진다.
    // Windows 빌드는 이 변형을 만들지 않는다(테스트만 쓴다).
    #[cfg_attr(windows, allow(dead_code))]
    Unavailable,
    #[cfg(windows)]
    Windows(WindowsDesktop),
    #[cfg(target_os = "linux")]
    X11(crate::desktop_x11::X11Desktop),
    #[cfg(feature = "fake-agent")]
    Fake(FakeDesktop),
}

// 가짜가 없는 빌드에서는 남는 분기들이 인자 일부를 쓰지 않는다(Unavailable 은 전부, Windows · X11 은 배너에 싣지 않는 무인 여부 ·
// 종료 사유) — 모든 OS 의 실제 백엔드가 그 인자를 쓰게 되면 지운다.
#[cfg_attr(not(feature = "fake-agent"), allow(unused_variables))]
impl DesktopBackend {
    /// 가짜가 아닌 실행이 쓰는 백엔드. `on_banner_disconnect_clicked` 는 세션 배너의 [끊기]가 눌릴 때 배너의 창 스레드에서
    /// 불린다 — 주 루프에 이벤트를 넣기만 해야 한다.
    // 배너를 그리는 백엔드는 Windows 와 X11 이다.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))]
    pub(crate) fn for_this_os(on_banner_disconnect_clicked: impl Fn() + Send + Sync + 'static) -> Self {
        #[cfg(windows)]
        {
            Self::Windows(WindowsDesktop::new(std::sync::Arc::new(on_banner_disconnect_clicked)))
        }
        #[cfg(target_os = "linux")]
        {
            let env = |name: &str| std::env::var(name).ok();
            let display = crate::desktop_x11::x11_display_for_session(env("DISPLAY").as_deref(), env("WAYLAND_DISPLAY").as_deref(), env("XDG_SESSION_TYPE").as_deref());
            match display.and_then(|display| crate::desktop_x11::X11Desktop::connect(&display, std::sync::Arc::new(on_banner_disconnect_clicked))) {
                Ok(desktop) => Self::X11(desktop),
                Err(reason) => {
                    agent_log!("no desktop backend: {reason}");
                    Self::Unavailable
                }
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            Self::Unavailable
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
                crate::display_layout::remote_displays_from_outputs(&desktop.offered)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.displays(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => {
                vec![RemoteDisplay { id: 0, width: crate::capture_args::FAKE_CAPTURE_WIDTH, height: crate::capture_args::FAKE_CAPTURE_HEIGHT, primary: true }]
            }
        }
    }

    /// 그 디스플레이를 그 품질 단으로, 뷰어 상자 안으로 잡는 캡쳐 자식의 인코더 후보를 시도 순서대로(§6.2). 비어 있으면 띄울 캡쳐가 없다.
    /// 이 호출부터 포인터 좌표는 그 디스플레이 안의 자리로 읽힌다 — 뷰어가 보는 화면과 포인터가 가는 화면이 같아야 한다.
    // 디스플레이 번호와 품질 단을 쓰는 백엔드는 Windows 와 X11 이다(가짜는 둘 다 없다).
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))]
    pub(crate) fn capture_child_specs(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<CaptureChildSpec> {
        match self {
            Self::Unavailable => Vec::new(),
            #[cfg(windows)]
            Self::Windows(desktop) => {
                use crate::display_layout::{current_display_id, display_output_for_id};
                let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
                let display_id = current_display_id(&desktop.offered, &outputs, display_id);
                desktop.input.aim_pointer_at(crate::inject_windows::windows_pointer_target(&outputs, display_id));
                desktop.captured = display_output_for_id(&outputs, display_id).copied();
                windows_capture_child_specs(&outputs, display_id, rung, viewer_box)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.capture_child_specs(display_id, rung, viewer_box),
            // 가짜는 디스플레이가 하나이고 품질 단이 없다 — 뷰어 상자는 지킨다(넘으면 뷰어 net 이 끊는다).
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => vec![CaptureChildSpec { encoder_name: crate::capture_args::FAKE_CAPTURE_ENCODER_NAME, args: crate::capture_args::fake_capture_child_args(viewer_box) }],
        }
    }

    /// 마지막으로 알린 뒤 모니터 구성이 바뀌었는가(§11.3) — 세션 동안 1초마다 불린다. 바뀌었으면 포인터 기준을 새 배치로 옮기고
    /// 할 일을 돌려준다(목록을 알리고 캡쳐를 다시 띄우는 것은 세션 가드).
    pub(crate) fn display_change(&mut self) -> Option<DisplayChange> {
        match self {
            Self::Unavailable => None,
            // 꽂고 뽑기 · 해상도 · 주 모니터를 바꿀 때 오는 창 메시지(WM_DISPLAYCHANGE)는 배너 창에만 오고 테스트 백엔드에는 창이 없다.
            // DXGI 를 다시 세는 값(이 개발기 출력 5개, 디버그 빌드 0.7~2.4ms)이 1초 틱에 싸고, 캡쳐가 쓰는 바로 그 목록이라 놓치는 변화가 없다.
            #[cfg(windows)]
            Self::Windows(desktop) => {
                let outputs = crate::displays_windows::enumerate_dxgi_display_outputs();
                let change = crate::display_layout::plan_display_change(&desktop.offered, &outputs, desktop.captured.as_ref())?;
                let display_id = change.capture.display_id();
                desktop.input.aim_pointer_at(display_id.and_then(|id| crate::inject_windows::windows_pointer_target(&outputs, id)));
                desktop.captured = display_id.and_then(|id| outputs.get(id as usize).copied());
                desktop.offered = outputs;
                Some(change)
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.display_change(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.display_change.take(),
        }
    }

    /// 세션 표시를 올린다. 내리는 것은 `lower_session_banner` 뿐이고 그것은 세션 종료 정리에서만 불린다 —
    /// net 이 세션 도중 표시를 끌 길이 없다(§5.4).
    pub(crate) fn raise_session_banner(&mut self, label: &str, permission: RemotePermission, unattended: bool) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => desktop.raise_session_banner(label, permission),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.raise_session_banner(label, permission),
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
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "releaseAll", "released": up_events }).to_string()),
        }
    }

    /// 세션 시작과 그 뒤 1초마다: 잠금 없는 화면 보호기가 떠 있으면 걷고, 세션 동안 화면이 꺼지거나 화면 보호기로 넘어가지 않게 한다
    /// (§13-Q46 · Q39 ②). 그 위에서는 화면도 못 잡고 입력도 화면 보호기로 간다 — 원격 PC 앞에 사람이 없어도 접속이 되어야 한다.
    /// 배너를 띄우지 않는 테스트 백엔드는 지금 쓰고 있는 PC 의 화면 보호기를 건드리지 않는다.
    pub(crate) fn keep_screen_awake(&mut self) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if desktop.on_banner_disconnect_clicked.is_none() {
                    return;
                }
                crate::screen_saver_windows::close_unlocked_screen_saver();
                if desktop.display_kept_on.is_none() {
                    match crate::screen_saver_windows::DisplayKeptOn::request() {
                        Ok(kept) => desktop.display_kept_on = Some(kept),
                        // 다음 확인 때 다시 건다 — 그동안 화면 보호기가 뜨면 위에서 걷는다.
                        Err(error) => agent_log!("the display could not be kept on for the session: {error}"),
                    }
                }
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.keep_screen_awake(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(_) => {}
        }
    }

    /// 캡쳐 감독 루프가 "인코더 탓이 아닌 끝남"을 가르는 데 쓰는 질의(§13-Q46). 입력 데스크톱이 따로 없는 백엔드는 언제나 false.
    pub(crate) fn capture_desktop_probe(&self) -> fn() -> bool {
        match self {
            #[cfg(windows)]
            Self::Windows(_) => crate::screen_saver_windows::input_desktop_is_elsewhere,
            _ => || false,
        }
    }

    /// 지금 원격 입력이 닿는가(§7.5). 잴 수단이 없는 백엔드는 닿는다고 답한다 — 뷰어에 알릴 것이 없다.
    pub(crate) fn control_reach(&self) -> DesktopControlReach {
        match self {
            Self::Unavailable => DesktopControlReach::Reachable,
            #[cfg(windows)]
            Self::Windows(desktop) => crate::control_reach_windows::observe_windows_control_reach(desktop.own_integrity_rid),
            // X 서버에는 승격 창(UIPI)도 보안 데스크톱도 없다 — XTEST 입력은 어느 창에나 닿는다. 화면 보호기 · 잠금 화면은 그 프로그램이
            // 키보드 · 포인터를 잡은(grab) 창일 뿐이라 입력이 그 창으로 가는데, 그것을 "닿지 않음"으로 가를 표준 질의가 없다.
            #[cfg(target_os = "linux")]
            Self::X11(_) => DesktopControlReach::Reachable,
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.control_reach,
        }
    }

    pub(crate) fn lower_session_banner(&mut self, reason: RemoteSessionEndReason) {
        match self {
            Self::Unavailable => {}
            #[cfg(windows)]
            Self::Windows(desktop) => {
                if let Some(banner) = desktop.banner.take() {
                    banner.lower();
                    agent_log!("the session banner was lowered");
                }
                // 화면 유지 요청은 세션과 수명이 같다 — 세션 정리에서 언제나 도는 이 단계에서 같이 놓는다.
                desktop.display_kept_on = None;
            }
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.lower_session_banner(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.append_line(serde_json::json!({ "marker": "sessionEnd", "reason": reason }).to_string()),
        }
    }

    /// 세션 표시를 지키지 못했는가(§5.4 배너 감시). 숨겨지고 옮겨지고 덮인 배너는 여기서 되돌려 놓고, 되돌려지지 않거나 애초에
    /// 올리지 못했으면 true 다 — 세션 가드가 세션을 끊는다(T7). 세션 시작 직후와 그 뒤 1초마다 불린다.
    pub(crate) fn session_banner_is_lost(&mut self) -> bool {
        match self {
            // 표시를 그릴 수단이 없는 백엔드는 화면도 잡지 않고 입력도 넣지 않는다 — 지킬 표시가 없다.
            Self::Unavailable => false,
            #[cfg(windows)]
            Self::Windows(desktop) => desktop.session_banner_is_lost(),
            #[cfg(target_os = "linux")]
            Self::X11(desktop) => desktop.session_banner_is_lost(),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.session_banner_lost,
        }
    }

    pub(crate) fn lock_desktop(&mut self) {
        match self {
            Self::Unavailable => agent_log!("the desktop was not locked: this build has no way to lock it"),
            // 잠금은 무인 접속(M2)과 같이 들어온다. M1 의 net 은 유인 세션만 열고, 유인 세션의 정리는 여기까지 오지 않는다.
            #[cfg(windows)]
            Self::Windows(_) => agent_log!("the desktop was not locked: this build does not lock it yet"),
            #[cfg(target_os = "linux")]
            Self::X11(_) => agent_log!("the desktop was not locked: this build does not lock it yet"),
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => {
                fake.lock_requested = true;
                fake.append_line(serde_json::json!({ "marker": "lockRequested" }).to_string());
            }
        }
    }

    /// 잠근 뒤 실제로 잠겼는지(§5.5) — `SessionEnded { locked }` 에 실린다.
    pub(crate) fn desktop_is_locked(&mut self) -> bool {
        match self {
            Self::Unavailable => false,
            // 잠그지 않았으니 잠겼다고 하지 않는다.
            #[cfg(windows)]
            Self::Windows(_) => false,
            #[cfg(target_os = "linux")]
            Self::X11(_) => false,
            #[cfg(feature = "fake-agent")]
            Self::Fake(fake) => fake.lock_requested,
        }
    }
}

/// 배너의 [끊기]가 눌리면 배너의 창 스레드가 부르는 것.
#[cfg(windows)]
type BannerDisconnectClicked = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Windows 의 실제 백엔드.
#[cfg(windows)]
pub(crate) struct WindowsDesktop {
    input: crate::inject_windows::WindowsInputInjector,
    /// 전경 창의 무결성 수준과 견줄 이 프로세스의 값(§7.5).
    own_integrity_rid: u32,
    /// None = 세션 배너를 띄우지 않는 백엔드. 테스트의 `recording_inputs` 뿐이다 — `cargo test` 가 돌 때마다 지금 쓰고 있는
    /// PC 의 화면에 창이 뜨지 않게 한다. 출하 경로(`new`)는 언제나 Some 이다.
    on_banner_disconnect_clicked: Option<BannerDisconnectClicked>,
    /// 떠 있는 배너. 세션 중인데 None 이면 올리지 못한 것이다(`session_banner_is_lost`).
    banner: Option<crate::banner_windows::SessionBannerWindow>,
    /// 뷰어(net)에 마지막으로 알린 목록 — net 이 쓰는 디스플레이 번호는 이 목록의 자리다(§11.3).
    offered: Vec<crate::displays_windows::DxgiDisplayOutput>,
    /// 지금 캡쳐 · 포인터가 가리키는 출력. None = 이 세션에서 아직 잡지 않았다.
    captured: Option<crate::displays_windows::DxgiDisplayOutput>,
    /// 세션 동안만 Some — 화면이 꺼지거나 화면 보호기로 넘어가지 않게 거는 전원 요청(`keep_screen_awake`).
    display_kept_on: Option<crate::screen_saver_windows::DisplayKeptOn>,
}

#[cfg(windows)]
impl WindowsDesktop {
    /// 다른 스레드나 창이 생기기 전에 만든다 — DPI 인식은 프로세스가 좌표를 처음 다루기 전에 선언해야 한다.
    pub(crate) fn new(on_banner_disconnect_clicked: BannerDisconnectClicked) -> Self {
        Self::with_input_injector(crate::inject_windows::WindowsInputInjector::sending_to_os(), Some(on_banner_disconnect_clicked))
    }

    /// 넣을 입력을 `recorded` 에 모으기만 하고 배너를 띄우지 않는 백엔드 — 테스트가 실제 키보드 · 마우스 · 화면을 건드리지 않고
    /// 세션을 Windows 변환까지 돌린다. 디스플레이 열거와 `control_reach` 는 실제 OS 를 읽는다(읽기만 한다).
    #[cfg(test)]
    pub(crate) fn recording_inputs(recorded: std::sync::Arc<std::sync::Mutex<Vec<crate::inject_windows::WindowsInjectedInput>>>) -> Self {
        Self::with_input_injector(crate::inject_windows::WindowsInputInjector::recording(recorded), None)
    }

    /// 입력은 기록으로만 가고 **배너는 실제로 뜬다** — 실제 창을 띄우는 #[ignore] 시험만 쓴다.
    #[cfg(test)]
    pub(crate) fn recording_inputs_and_showing_the_banner(
        recorded: std::sync::Arc<std::sync::Mutex<Vec<crate::inject_windows::WindowsInjectedInput>>>,
        on_banner_disconnect_clicked: BannerDisconnectClicked,
    ) -> Self {
        Self::with_input_injector(crate::inject_windows::WindowsInputInjector::recording(recorded), Some(on_banner_disconnect_clicked))
    }

    #[cfg(test)]
    pub(crate) fn session_banner(&self) -> Option<&crate::banner_windows::SessionBannerWindow> {
        self.banner.as_ref()
    }

    fn raise_session_banner(&mut self, peer_name: &str, permission: RemotePermission) {
        let Some(on_banner_disconnect_clicked) = &self.on_banner_disconnect_clicked else { return };
        // 앞 세션의 배너는 그 세션의 종료 정리가 내렸다. 남아 있다면 그 단계가 패닉으로 끊긴 것이다 — 두 장을 겹쳐 두지 않는다.
        if let Some(left_over) = self.banner.take() {
            left_over.lower();
        }
        match crate::banner_windows::SessionBannerWindow::raise(peer_name, permission, std::sync::Arc::clone(on_banner_disconnect_clicked)) {
            Ok(banner) => {
                agent_log!("the session banner is up");
                self.banner = Some(banner);
            }
            // 세션 가드가 바로 이어 `session_banner_is_lost` 를 묻고 세션을 끝낸다 — 표시 없이 가는 세션은 없다.
            Err(error) => agent_log!("the session banner was not shown: {error}"),
        }
    }

    fn session_banner_is_lost(&mut self) -> bool {
        if self.on_banner_disconnect_clicked.is_none() {
            return false;
        }
        match &mut self.banner {
            Some(banner) => banner.watch(),
            None => true,
        }
    }

    fn with_input_injector(input: crate::inject_windows::WindowsInputInjector, on_banner_disconnect_clicked: Option<BannerDisconnectClicked>) -> Self {
        crate::displays_windows::declare_per_monitor_dpi_awareness();
        let own_integrity_rid = crate::control_reach_windows::this_process_integrity_rid().unwrap_or_else(|error| {
            // 시작 검사(`run_remote_agent`)가 같은 값을 읽고 통과한 뒤다. 그래도 못 읽으면 일반 사용자 프로세스의 수준으로 견준다 —
            // 틀려도 어긋나는 것은 뷰어에 보내는 알림뿐이다.
            agent_log!("the integrity level of this process could not be read, so elevated windows are judged against a medium level: {error}");
            crate::control_reach_windows::MEDIUM_INTEGRITY_RID
        });
        Self { input, own_integrity_rid, on_banner_disconnect_clicked, banner: None, offered: Vec::new(), captured: None, display_kept_on: None }
    }
}

/// 고른 출력의 어댑터가 정하는 후보 순서대로. 출력이 하나도 없으면 빈 목록이다 — 세션 가드가 `noDisplay` 를 알린다.
#[cfg(windows)]
fn windows_capture_child_specs(outputs: &[crate::displays_windows::DxgiDisplayOutput], display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Vec<CaptureChildSpec> {
    use crate::capture_args::{windows_capture_child_args, windows_capture_encoders_for_adapter, WindowsCaptureSource};
    let Some(output) = crate::display_layout::display_output_for_id(outputs, display_id) else { return Vec::new() };
    let source = WindowsCaptureSource { adapter_index: output.adapter_index, output_index: output.output_index, width: output.desktop_rect.width, height: output.desktop_rect.height };
    windows_capture_encoders_for_adapter(output.adapter_vendor_id)
        .iter()
        .map(|encoder| CaptureChildSpec { encoder_name: encoder.encoder_name(), args: windows_capture_child_args(*encoder, &source, rung, viewer_box) })
        .collect()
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
    /// `session_banner_is_lost` 의 답. 가짜의 세션 표시는 기록 파일의 줄이라 잃을 일이 없다 — 세션 가드의 배선을 재는 테스트만 바꾼다.
    pub(crate) session_banner_lost: bool,
    /// `display_change` 의 답(한 번 꺼내면 비워진다). 가짜의 디스플레이는 하나라 바뀔 일이 없다 — 세션 가드의 배선을 재는 테스트만 넣는다.
    pub(crate) display_change: Option<DisplayChange>,
}

#[cfg(feature = "fake-agent")]
impl FakeDesktop {
    pub(crate) fn open(input_log_path: &std::path::Path) -> std::io::Result<Self> {
        // 이어 쓴다 — 도우미는 세션마다 새로 뜨고 e2e 는 한 파일에서 여러 세션을 읽는다.
        let input_log = std::fs::OpenOptions::new().create(true).append(true).open(input_log_path)?;
        Ok(Self { input_log_path: input_log_path.to_path_buf(), input_log, lock_requested: false, control_reach: DesktopControlReach::Reachable, session_banner_lost: false, display_change: None })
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::displays_windows::DxgiDisplayOutput;
    use gpv_remote_core::pointer::DesktopPixelRect;

    const DEFAULT_BOX: ViewerCaptureBox = ViewerCaptureBox { max_width: 3840, max_height: 2160 };

    #[test]
    fn capture_candidates_follow_the_chosen_displays_adapter() {
        let output = |adapter_index, adapter_vendor_id, output_index, left| DxgiDisplayOutput {
            adapter_index,
            adapter_vendor_id,
            output_index,
            desktop_rect: DesktopPixelRect { left, top: 0, width: 1920, height: 1080 },
            device_name: [0; 32],
        };
        // 내장 패널은 Intel 이, 외장 모니터 둘은 NVIDIA 가 구동하는 노트북
        let outputs = [output(0, 0x8086, 0, -1920), output(1, 0x10DE, 0, 0), output(1, 0x10DE, 1, 1920)];
        let names_and_grab = |display_id| -> Vec<(&'static str, String)> {
            windows_capture_child_specs(&outputs, display_id, 0, DEFAULT_BOX)
                .into_iter()
                .map(|spec| (spec.encoder_name, spec.args.iter().find(|arg| arg.contains("ddagrab=")).cloned().unwrap_or_default()))
                .collect()
        };
        let on_intel = names_and_grab(0);
        assert_eq!(on_intel.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["h264_qsv", "libx264"]);
        assert!(on_intel.iter().all(|(_, grab)| grab.starts_with("ddagrab=output_idx=0:")), "{on_intel:?}");
        let on_nvidia = names_and_grab(2);
        assert_eq!(on_nvidia.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["h264_nvenc", "libx264"]);
        assert!(on_nvidia.iter().all(|(_, grab)| grab.starts_with("ddagrab=output_idx=1:")), "{on_nvidia:?}");
        // 그 어댑터의 장치를 고르는 인자가 같이 간다
        assert!(windows_capture_child_specs(&outputs, 2, 0, DEFAULT_BOX).iter().all(|spec| spec.args.iter().any(|arg| arg == "d3d11va=dda:1")));
        // 사라진 번호는 주 모니터(원점의 출력)로 돌아간다
        assert_eq!(names_and_grab(9), names_and_grab(1));
        assert!(windows_capture_child_specs(&[], 0, 0, DEFAULT_BOX).is_empty());
    }
}
