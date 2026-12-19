//! 세션 상태와 종료 정리(설계서 §11.1). 눌린 키 장부 · "무인이면 끝날 때 잠근다"를 net 이 아니라
//! 도우미가 갖는다 — net 은 인터넷 바이트를 파싱하는, 가장 죽기 쉬운 프로세스라서 net 이 죽은 뒤에도 수식키가
//! 풀리고 호스트가 잠겨야 한다.
//!
//! 주 스레드만 이 타입을 만진다. 정리를 부르는 계기(net 의 `SessionEnd` · 링크 끊김 · 종료 신호 · 패닉 · 캡쳐 포기)가
//! 전부 주 루프의 이벤트로 들어오므로 정리는 한 번에 하나만 돈다.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpv_remote_core::display_restore_file::{with_first_display_mode, DisplayRestoreEntry};
use gpv_remote_core::local_frame::{AgentToNetMessage, NetToAgentMessage};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::pressed_keys::PressedKeyLedger;
use gpv_remote_core::wire::{
    clipboard_text_is_sendable, remote_extra_view_is_valid, retain_injectable_input_events, RemoteDisplayMode, REMOTE_EXTRA_VIEWS_MAX, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission,
    RemoteSessionEndReason,
};

use crate::capture_args::{capture_spec_with_peak_boost, capture_spec_with_video_cursor};
use crate::capture_supervisor::{CaptureRequest, CaptureSupervisor};
use crate::control_reach::{ControlReachNotices, DesktopControlReach, CONTROL_REACH_PROBE_INTERVAL_MS};
use crate::desktop_backend::{DesktopBackend, DisplayChange, ViewerCaptureBox};
use crate::host_clipboard::HostClipboardSync;
use crate::logon_child::{logon_child_locks_at_session_end, LogonChildDesktopReach, LogonChildGate};
use crate::NetFrameWriter;

/// 세션을 끝내는 계기. 무엇이든 같은 정리(`session_teardown_steps`)가 돈다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEndTrigger {
    NetRequested(RemoteSessionEndReason),
    /// stdin EOF · 읽지 못하는 프레임.
    NetLinkLost,
    TerminationSignal,
    Panic,
    /// 마지막 인코더 후보까지 연속 실패했다(§6.9) — 도우미가 스스로 끝내고 `SessionEnded` 를 보낸다.
    CaptureGaveUp,
    /// 세션 도중에 온 `SessionStart`.
    ReplacedByNewSession,
    /// 호스트 앞의 사용자가 공유를 멈췄다(Wayland 동의 창 취소 · 상단 표시줄의 공유 중지).
    HostStoppedSharing,
    /// 호스트의 화면 공유 동의 창(Wayland)에 기한 안에 아무도 답하지 않았다.
    HostConsentTimedOut,
}

impl SessionEndTrigger {
    fn session_end_reason(self) -> RemoteSessionEndReason {
        match self {
            Self::NetRequested(reason) => reason,
            Self::NetLinkLost => RemoteSessionEndReason::ConnectionLost,
            Self::TerminationSignal => RemoteSessionEndReason::HostShutdown,
            Self::Panic => RemoteSessionEndReason::Unknown,
            Self::CaptureGaveUp => RemoteSessionEndReason::CaptureFailed,
            Self::ReplacedByNewSession => RemoteSessionEndReason::Preempted,
            Self::HostStoppedSharing => RemoteSessionEndReason::HostStopped,
            Self::HostConsentTimedOut => RemoteSessionEndReason::HostConsentTimedOut,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionTeardownStep {
    ReleaseHeldInputs,
    StopCapture,
    /// 세션이 바꾼 모니터 해상도를 되돌린다(원격 도입 설계서 §8-N). 바꾼 것이 없으면 아무것도 하지 않는다.
    RestoreDisplayModes,
    FinishDesktopSession,
    LockDesktop,
    ConfirmDesktopLocked,
}

/// §11.1 의 정리 순서. 캡쳐가 멎은 뒤에 해상도를 되돌리고(돌던 캡쳐가 크기 변화에 걸려 다시 뜨지 않게) 데스크톱 쪽 세션을 닫는다
/// (세션 동안의 화면 유지 요청을 놓는다). `lock` = 무인 세션이거나 뷰어가 "끝나면 잠그기"를 켰다(`ActiveSession` 의 `unattended || lock_on_end`).
/// 그 밖의 유인 세션은 잠그지 않는다 — 사람이 앞에 앉아 쓰고 있는 PC 다.
pub(crate) fn session_teardown_steps(lock: bool) -> &'static [SessionTeardownStep] {
    use SessionTeardownStep::{ConfirmDesktopLocked, FinishDesktopSession, LockDesktop, ReleaseHeldInputs, RestoreDisplayModes, StopCapture};
    const LOCKING: &[SessionTeardownStep] = &[ReleaseHeldInputs, StopCapture, RestoreDisplayModes, FinishDesktopSession, LockDesktop, ConfirmDesktopLocked];
    const STEPS_BEFORE_LOCKING: usize = 4;
    if lock {
        LOCKING
    } else {
        &LOCKING[..STEPS_BEFORE_LOCKING]
    }
}

struct ActiveSession {
    permission: RemotePermission,
    unattended: bool,
    /// 뷰어가 "끝나면 잠그기"를 켰다(net 의 `LockOnEnd`, session-6). 끝나는 계기와 상관없이 정리가 이 값을 본다 — net 이 죽어도 잠근다.
    lock_on_end: bool,
    pressed: PressedKeyLedger,
    /// 돌고 있는 캡쳐(`CaptureStop` 이 비운다). 요청 번호는 감독 루프의 포기 통보가 옛 것인지 가르고, 단 · 상자는 모니터 구성이
    /// 바뀌어 도우미가 스스로 다시 띄울 때(§11.3) 그대로 쓴다.
    capture: Option<SessionCapture>,
    /// 입력이 닿지 않는 상태(승격 창 · 보안 화면)를 뷰어에 어디까지 알렸는가(§7.5).
    control_reach: ControlReachNotices,
    /// 다음에 데스크톱을 잴 때: 화면 유지 · 모니터 구성(§11.3) · 입력 도달 여부(§7.5)가 같은 1초 틱을 쓴다.
    next_desktop_probe: Instant,
    /// 제어 세션에만 있다(§7.7) — 보기 전용 세션은 호스트 클립보드를 읽지도 쓰지도 않는다.
    clipboard: Option<HostClipboardSync>,
    /// 이 세션이 해상도를 바꾼 모니터와 그 **처음** 해상도(§8-N) — 끝 정리가 되돌린다. 보기 전용으로 낮춰진 뒤에도 남는다.
    display_originals: Vec<DisplayRestoreEntry>,
    /// 주 화면이 마지막으로 잡은 디스플레이(net 의 번호) — 입력을 주 화면으로 되돌릴 때 포인터 기준.
    main_display_id: Option<u32>,
    /// 돌고 있는 보조 화면(모니터를 새 창으로).
    views: Vec<SessionViewCapture>,
    /// 지금 포인터 좌표가 어느 화면 기준인가(`InputView`) — 0 = 주 화면.
    input_view: u8,
}

#[derive(Debug, Clone, Copy)]
struct SessionViewCapture {
    view: u8,
    display_id: u32,
    request_id: u64,
}

/// 보조 화면 감독을 띄우는 것 — 처음 쓰는 번호에서 한 번. 테스트의 가드에는 없다(보조 화면은 곧바로 `ViewEnded`).
pub(crate) type ViewCaptureSpawner = Box<dyn Fn(u8) -> std::io::Result<CaptureSupervisor>>;

#[derive(Debug, Clone, Copy)]
struct SessionCapture {
    request_id: u64,
    rung: u8,
    boost: bool,
    /// 영상에 커서를 그리는가(`CaptureStart.cursor`) — 모니터가 바뀌어 다시 띄울 때도 그대로 싣는다.
    cursor: bool,
    viewer_box: ViewerCaptureBox,
    /// gsc 후보의 자리(`CaptureStart.screen_codec` · `screen_codec_last`) — 다시 띄울 때도 같은 자리에 둔다.
    screen_codec: ScreenCodecCandidate,
    /// Cisco OpenH264 를 쓸 수 없어 그 후보를 뺐다 — 남은 후보(Windows 의 하드웨어 · 소프트웨어 MFT)까지 다 실패하면 세션을 끝내지 않고
    /// 그 사유를 알린다. 그때는 띄울 후보가 하나도 남지 않았고, 코덱을 받으면 다음 캡쳐부터 OpenH264 가 후보에 든다.
    openh264_left_out: bool,
}

pub(crate) struct SessionGuard {
    backend: DesktopBackend,
    capture: CaptureSupervisor,
    /// 캡쳐 자식으로 띄울 도우미 자신(`current_exe()`). None 이면 시작할 때 못 읽었다 — 캡쳐는 뜨지 못하고 captureFailed 로 끝난다.
    capture_program: Option<PathBuf>,
    net: NetFrameWriter,
    active: Option<ActiveSession>,
    /// `--logon-child`(remote-logon-screen §4.2 · §4.5) 의 규칙 — Winlogon 한정 · 잠금 규칙 · 클립보드와 해상도 바꾸기 없음.
    logon_child: Option<LogonChildGate>,
    /// 축소 화면 스레드가 돌고 있다 — 겹친 요청은 버린다(net 의 3초 간격을 넘는 느린 원본에서도 자식이 쌓이지 않는다).
    thumbnails_running: Arc<AtomicBool>,
    spawn_view_capture: Option<ViewCaptureSpawner>,
    /// 보조 화면 번호(1..)마다 감독 하나 — 처음 쓸 때 띄우고 프로세스와 같이 산다(감독 스레드는 끝나지 않는다).
    view_captures: Vec<Option<CaptureSupervisor>>,
}

impl SessionGuard {
    pub(crate) fn new(backend: DesktopBackend, capture: CaptureSupervisor, capture_program: Option<PathBuf>, net: NetFrameWriter) -> Self {
        Self {
            backend,
            capture,
            capture_program,
            net,
            active: None,
            logon_child: None,
            thumbnails_running: Arc::new(AtomicBool::new(false)),
            spawn_view_capture: None,
            view_captures: (0..REMOTE_EXTRA_VIEWS_MAX).map(|_| None).collect(),
        }
    }

    pub(crate) fn with_view_captures(mut self, spawn: ViewCaptureSpawner) -> Self {
        self.spawn_view_capture = Some(spawn);
        self
    }

    pub(crate) fn with_logon_child(mut self, logon_child: Option<LogonChildGate>) -> Self {
        self.logon_child = logon_child;
        self
    }

    pub(crate) fn on_net_message(&mut self, message: NetToAgentMessage) {
        match message {
            NetToAgentMessage::SessionStart { label, permission, unattended } => self.start_session(&label, permission, unattended),
            NetToAgentMessage::CaptureStart { display_id, rung, max_width, max_height, boost, cursor, screen_codec, screen_codec_last } => {
                self.start_capture(display_id, rung, boost, cursor, ViewerCaptureBox { max_width, max_height }, ScreenCodecCandidate::of_capture_start(screen_codec, screen_codec_last))
            }
            // 지금 자식이 gsc 가 아니면(H.264 로 내려갔으면) 쓸 곳이 없어 버려진다 — net 은 실행 머리로 그것을 안다.
            NetToAgentMessage::ScreenRequest { view, drawn, up_to, viewer_ms } => {
                if let Some(capture) = self.screen_capture_for_view(view) {
                    capture.request_screen_frames(drawn, up_to, viewer_ms);
                }
            }
            NetToAgentMessage::ScreenReset { view } => {
                if let Some(capture) = self.screen_capture_for_view(view) {
                    capture.reset_screen();
                }
            }
            NetToAgentMessage::CaptureStop => {
                self.capture.stop_and_wait();
                if let Some(session) = &mut self.active {
                    session.capture = None;
                }
            }
            NetToAgentMessage::Inject { events } => self.inject(events.into_inner()),
            NetToAgentMessage::ReleaseAll => self.release_held_inputs(),
            // 잠금 해제는 무인 접속(M2)의 일이다.
            NetToAgentMessage::Unlock => agent_log!("Unlock was ignored: this build cannot unlock the desktop"),
            NetToAgentMessage::SessionEnd { reason } => self.end_session(SessionEndTrigger::NetRequested(reason)),
            NetToAgentMessage::ClipboardText { text } => self.apply_clipboard_text(text.into_inner()),
            NetToAgentMessage::LockDesktop => self.lock_now(),
            NetToAgentMessage::LockOnEnd { on } => self.set_lock_on_end(on),
            NetToAgentMessage::SetDisplayMode { display_id, width, height } => self.set_display_mode(display_id, RemoteDisplayMode { width, height }),
            NetToAgentMessage::DisplayThumbnails => self.send_display_thumbnails(),
            NetToAgentMessage::ViewCaptureStart { view, display_id, rung, max_width, max_height, screen_codec, screen_codec_last } => {
                self.start_view_capture(view, display_id, rung, ViewerCaptureBox { max_width, max_height }, ScreenCodecCandidate::of_capture_start(screen_codec, screen_codec_last))
            }
            NetToAgentMessage::ViewCaptureStop { view } => self.stop_view_capture(view, false),
            NetToAgentMessage::InputView { view } => {
                if let Some(session) = &mut self.active {
                    session.input_view = view;
                }
                self.aim_input();
            }
        }
    }

    /// 화면 당김(`ScreenRequest` · `ScreenReset`)이 갈 감독 — 0 = 주 화면, 1.. = 이 세션에서 지금 도는 보조 화면. 닫힌 번호 · 범위 밖은 None:
    /// 보조 화면 감독은 창을 닫아도 프로세스와 같이 살아 있어, 감독이 있다는 것만으로는 그 화면이 돈다는 뜻이 아니다.
    fn screen_capture_for_view(&self, view: u8) -> Option<&CaptureSupervisor> {
        if view == 0 {
            return Some(&self.capture);
        }
        let running = self.active.as_ref()?.views.iter().any(|running| running.view == view);
        if !running {
            return None;
        }
        self.view_captures.get(usize::from(view - 1))?.as_ref()
    }

    /// 보조 화면(모니터를 새 창으로)을 띄운다. 띄우지 못하면 `ViewEnded` — net 이 뷰어 창에 알린다.
    /// `screen_codec` = 뷰어가 보조 화면도 gsc1 로 받으면 gsc 후보의 자리(주 화면과 같은 규칙).
    fn start_view_capture(&mut self, view: u8, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox, screen_codec: ScreenCodecCandidate) {
        let ended = |net: &NetFrameWriter, why: &str| {
            agent_log!("view {view} on display {display_id} was not started: {why}");
            net.send_message(&AgentToNetMessage::ViewEnded { view });
        };
        if !remote_extra_view_is_valid(view) {
            return ended(&self.net, "the view number is out of range");
        }
        // 로그온 화면: 주인 확인 전의 사용자 데스크톱을 따로 보여 주지 않는다(remote-logon-screen §4.2)
        if self.logon_child.is_some() || self.active.is_none() {
            return ended(&self.net, "no session, or the logon screen");
        }
        // 커서는 늘 영상에 그린다 — 뷰어 포인터는 주 화면 창의 것이다
        let candidates: Vec<_> = self.backend.view_capture_child_specs(display_id, rung, viewer_box, screen_codec != ScreenCodecCandidate::Absent).into_iter().map(|spec| capture_spec_with_video_cursor(spec, true)).collect();
        let candidates = screen_codec.place(candidates);
        let openh264 = crate::h264_openh264::cisco_openh264_library_for_this_process().map(drop).map_err(|unusable| unusable.to_string());
        let candidates = match view_encoder_candidates(candidates, openh264) {
            Ok(candidates) => candidates,
            Err(notice) => {
                if let Some(notice) = notice {
                    self.net.send_message(&AgentToNetMessage::Notice(notice));
                }
                return ended(&self.net, "no encoder candidate is left");
            }
        };
        let slot = usize::from(view - 1);
        if self.view_captures[slot].is_none() {
            let Some(spawn) = &self.spawn_view_capture else { return ended(&self.net, "this agent does not run extra views") };
            match spawn(view) {
                Ok(supervisor) => self.view_captures[slot] = Some(supervisor),
                Err(error) => return ended(&self.net, &format!("its capture supervisor did not start: {error}")),
            }
        }
        let Some(supervisor) = &mut self.view_captures[slot] else { return };
        let request_id = supervisor.start(CaptureRequest { program: self.capture_program.clone(), candidates });
        let Some(session) = &mut self.active else { return };
        session.views.retain(|running| running.view != view);
        session.views.push(SessionViewCapture { view, display_id, request_id });
        agent_log!("view {view} captures display {display_id}");
        if session.input_view == view {
            self.aim_input();
        }
    }

    /// `notify` = 뷰어 창에 끝을 알린다(도우미가 스스로 거둔 것). 뷰어가 닫은 것(`ViewCaptureStop`)에는 알리지 않는다.
    fn stop_view_capture(&mut self, view: u8, notify: bool) {
        let Some(session) = &mut self.active else { return };
        let Some(at) = session.views.iter().position(|running| running.view == view) else { return };
        session.views.remove(at);
        if session.input_view == view {
            session.input_view = 0;
        }
        if let Some(Some(supervisor)) = self.view_captures.get(usize::from(view.saturating_sub(1))) {
            supervisor.stop_and_wait();
        }
        if notify {
            self.net.send_message(&AgentToNetMessage::ViewEnded { view });
        }
        self.aim_input();
    }

    fn stop_all_view_captures(&mut self, notify: bool) {
        let views: Vec<u8> = self.active.as_ref().map(|session| session.views.iter().map(|running| running.view).collect()).unwrap_or_default();
        for view in views {
            self.stop_view_capture(view, notify);
        }
    }

    pub(crate) fn on_view_capture_gave_up(&mut self, view: u8, request_id: u64) {
        let Some(session) = &self.active else { return };
        if !session.views.iter().any(|running| running.view == view && running.request_id == request_id) {
            return;
        }
        agent_log!("view {view} gave up its capture: every encoder candidate failed");
        self.stop_view_capture(view, true);
    }

    /// 포인터 좌표의 기준을 지금 입력 화면(`input_view`)의 모니터로 맞춘다.
    fn aim_input(&mut self) {
        let Some(session) = &self.active else { return };
        let display_id = match session.views.iter().find(|running| running.view == session.input_view) {
            Some(running) => Some(running.display_id),
            None => session.main_display_id,
        };
        if let Some(display_id) = display_id {
            self.backend.aim_pointer_at_display(display_id);
        }
    }

    /// 잡지 않는 모니터마다 축소 화면 한 장. 자식을 차례로 띄우므로 주 루프를 붙잡지 않게 스레드에서 돈다 — 그사이 세션이 끝나도 net 이
    /// 세션 밖의 답을 버린다.
    fn send_display_thumbnails(&mut self) {
        // 로그온 화면: 주인 확인 전의 사용자 데스크톱을 미리 보여 주지 않는다(remote-logon-screen §4.2)
        if self.logon_child.is_some() {
            agent_log!("DisplayThumbnails on the logon screen was dropped");
            return;
        }
        if self.active.is_none() {
            agent_log!("DisplayThumbnails without a session was dropped");
            return;
        }
        let Some(program) = self.capture_program.clone() else { return };
        // 보조 화면이 잡는 모니터는 그 창이 이미 보여 준다 — 같은 출력을 한 번 더 복제하지 않는다
        let viewed: Vec<u32> = self.active.as_ref().map(|session| session.views.iter().map(|running| running.display_id).collect()).unwrap_or_default();
        let requests: Vec<_> = self.backend.snapshot_requests().into_iter().filter(|(display_id, _)| !viewed.contains(display_id)).collect();
        if requests.is_empty() || self.thumbnails_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let (net, running) = (self.net.clone(), self.thumbnails_running.clone());
        let spawned = std::thread::Builder::new().name("display-thumbnails".into()).spawn(move || {
            for (display_id, request) in requests {
                let image = crate::capture_snapshot::take_display_thumbnail(&program, &request);
                net.send_message(&AgentToNetMessage::DisplayThumbnail { display_id, image });
            }
            running.store(false, Ordering::SeqCst);
        });
        if let Err(error) = spawned {
            agent_log!("the display thumbnail thread did not start: {error}");
            self.thumbnails_running.store(false, Ordering::SeqCst);
        }
    }

    /// net 이 이미 걸렀지만 한 번 더 본다 — 보기 전용 세션의 뷰어가 남의 화면 해상도를 바꾸지 못한다. 바꾼 뒤의 목록 · 캡쳐 재시작은
    /// 1초 감시와 같은 길(`display_change`)로 곧바로 한 번 돈다.
    fn set_display_mode(&mut self, display_id: u32, wanted: RemoteDisplayMode) {
        // 로그온 화면에서는 해상도를 바꾸지 않는다 — net 도 막지만(remote-logon-screen §4.6) 한 번 더
        if self.logon_child.is_some() {
            agent_log!("SetDisplayMode on the logon screen was dropped");
            return;
        }
        let Some(session) = &mut self.active else {
            agent_log!("SetDisplayMode without a session was dropped");
            return;
        };
        if session.permission != RemotePermission::Control {
            agent_log!("SetDisplayMode outside a control session was dropped");
            return;
        }
        match self.backend.set_display_mode(display_id, wanted) {
            Ok(set) => {
                agent_log!("display {} changed from {}x{} to {}x{}", set.device, set.from.width, set.from.height, set.to.width, set.to.height);
                if !with_first_display_mode(&mut session.display_originals, &set.device, set.from) {
                    agent_log!("display {} cannot be restored at the end of the session: its name or mode is unusable", set.device);
                }
                self.net.send_message(&AgentToNetMessage::DisplayModeChanged { display_id, device: set.device, from: set.from, to: set.to });
                if let Some(change) = self.backend.display_change() {
                    self.follow_display_change(change);
                }
            }
            Err(problem) => {
                agent_log!("the display mode was not changed: {problem}");
                self.send_notice(RemoteHostNoticeKind::DisplayModeFailed);
            }
        }
    }

    /// net 이 이미 걸렀지만 한 번 더 본다(입력과 같은 이유) — 보기 전용 세션의 뷰어가 남의 PC 를 잠그지 못한다. 잠긴 것을 기다리지 않는다
    /// (주 루프를 붙잡지 않는다) — 잠긴 화면은 뷰어가 영상으로 본다.
    fn lock_now(&mut self) {
        match &self.active {
            Some(session) if session.permission == RemotePermission::Control => self.backend.lock_desktop(),
            _ => agent_log!("LockDesktop outside a control session was dropped"),
        }
    }

    fn set_lock_on_end(&mut self, on: bool) {
        // `--logon-child` 의 잠금은 처음부터 켜져 있고 끄는 요청은 받지 않는다 — net 은 덜 믿는다(remote-logon-screen §4.5)
        if self.logon_child.is_some() && !on {
            agent_log!("LockOnEnd {{ on: false }} was ignored: the logon child decides the lock by itself");
            return;
        }
        match &mut self.active {
            Some(session) if session.permission == RemotePermission::Control => {
                agent_log!("lock at the end of this session: {on}");
                session.lock_on_end = on;
            }
            _ => agent_log!("LockOnEnd outside a control session was dropped"),
        }
    }

    /// net 이 이미 걸렀지만 한 번 더 본다(입력과 같은 이유) — 세션 밖 · 보기 전용 세션에서는 클립보드에 손대지 않는다.
    fn apply_clipboard_text(&mut self, text: String) {
        let Some(session) = &self.active else {
            agent_log!("a {}-byte clipboard text without a session was dropped", text.len());
            return;
        };
        if session.permission != RemotePermission::Control || !clipboard_text_is_sendable(&text) {
            agent_log!("a {}-byte clipboard text was dropped (view-only session, empty or over the limit)", text.len());
            return;
        }
        match &session.clipboard {
            Some(clipboard) => clipboard.apply(text),
            None => agent_log!("a {}-byte clipboard text was dropped: this host has no clipboard sync", text.len()),
        }
    }

    fn start_session(&mut self, label: &str, permission: RemotePermission, unattended: bool) {
        // 옛 세션을 덮어쓰지 않고 정리한다 — 덮어쓰면 옛 세션의 눌린 키와 "무인이면 잠금"이 같이 사라진다.
        self.end_session(SessionEndTrigger::ReplacedByNewSession);
        self.backend.start_desktop_session(&sanitize_peer_text(label, PEER_TEXT_MAX_CHARS), permission, unattended);
        let clipboard = match permission {
            // 로그온 화면에서는 클립보드에 손대지 않는다(remote-logon-screen §4.2 "안 하는 것")
            RemotePermission::Control if self.logon_child.is_none() => self.backend.host_clipboard_access().and_then(|access| HostClipboardSync::start(access, self.net.clone())),
            RemotePermission::Control => None,
            RemotePermission::View => None,
        };
        self.active = Some(ActiveSession {
            permission,
            unattended,
            lock_on_end: self.logon_child.is_some(),
            pressed: PressedKeyLedger::new(),
            capture: None,
            control_reach: ControlReachNotices::new(),
            next_desktop_probe: Instant::now() + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS),
            clipboard,
            display_originals: Vec::new(),
            main_display_id: None,
            views: Vec::new(),
            input_view: 0,
        });
        // 캡쳐가 뜨기 전에 — 화면 보호기 위에서는 첫 실행이 바로 끝난다.
        self.backend.keep_screen_awake();
        // 동의 창이 떠 있으면 목록은 호스트 사용자가 누른 뒤에야 나온다 — net 은 3초 뒤 빈 목록으로 HelloAck 를 보내는데, 이 알림이 그
        // notices 에 실려 뷰어가 화면이 왜 안 오는지 안다.
        if self.backend.awaiting_local_consent() {
            self.send_notice(RemoteHostNoticeKind::NeedsLocalConsent);
        }
        // 목록보다 먼저 — net 은 목록을 받으면 곧바로 HelloAck 를 보낸다
        self.net.send_message(&AgentToNetMessage::LockSupport { can_lock: self.backend.can_lock() });
        let displays = self.backend.displays();
        // 화면 없이 세션을 이어 두면 뷰어는 noDisplay 를 보며 기다릴 뿐이다 — 사유를 알리고 끝낸다(정리가 동의 창도 거둔다).
        if self.backend.host_consent_timed_out() {
            self.end_session(SessionEndTrigger::HostConsentTimedOut);
            return;
        }
        let no_display = displays.is_empty();
        self.net.send_message(&AgentToNetMessage::Displays { displays, capture_display_id: None });
        if no_display {
            self.send_notice(RemoteHostNoticeKind::NoDisplay);
        }
        // macOS: 화면 기록이 없으면 창이 빠진 바탕화면만 보이고, 손쉬운 사용이 없으면 입력이 조용히 버려진다 — 세션은 그대로 열고 알린다.
        if self.backend.missing_permission(permission) {
            self.send_notice(RemoteHostNoticeKind::PermissionNeeded);
        }
    }

    fn start_capture(&mut self, display_id: u32, rung: u8, boost: bool, cursor: bool, viewer_box: ViewerCaptureBox, screen_codec: ScreenCodecCandidate) {
        match self.capture_request_for_session(display_id, rung, boost, cursor, viewer_box, screen_codec) {
            Ok((request, openh264_left_out)) => {
                let request_id = self.capture.start(request);
                if let Some(session) = &mut self.active {
                    session.capture = Some(SessionCapture { request_id, rung, boost, cursor, viewer_box, screen_codec, openh264_left_out });
                    session.main_display_id = Some(display_id);
                }
                // 캡쳐 인자를 만들며 포인터 기준이 주 화면으로 갔다 — 보조 화면 창에서 입력 중이었으면 되돌린다
                self.aim_input();
            }
            Err(notice) => {
                if let Some(notice) = notice {
                    self.net.send_message(&AgentToNetMessage::Notice(notice));
                }
                // 뜨지 않은 캡쳐도 끝을 알린다 — net 이 오지 않을 프레임을 기다리지 않게.
                self.net.send_message(&AgentToNetMessage::CaptureExited { code: None });
            }
        }
    }

    /// Ok = (요청, OpenH264 후보를 뺐는가). Err = 캡쳐를 띄우지 않는 이유(뷰어에 알릴 것이 있으면 Some).
    fn capture_request_for_session(&mut self, display_id: u32, rung: u8, boost: bool, cursor: bool, viewer_box: ViewerCaptureBox, screen_codec: ScreenCodecCandidate) -> Result<(CaptureRequest, bool), Option<RemoteHostNotice>> {
        if self.active.is_none() {
            // 세션 없이는 화면을 잡지 않는다.
            agent_log!("CaptureStart without a session was refused");
            return Err(None);
        }
        let candidates: Vec<_> = self
            .backend
            .capture_child_specs(display_id, rung, viewer_box, screen_codec != ScreenCodecCandidate::Absent)
            .into_iter()
            .map(|spec| capture_spec_with_video_cursor(capture_spec_with_peak_boost(spec, rung, boost), cursor))
            .collect();
        let candidates = screen_codec.place(candidates);
        // 라이브러리 파일은 목록을 만들 때마다 본다 — 메인 앱이 세션 도중에 받아도 다음 캡쳐부터 쓰인다.
        let openh264 = crate::h264_openh264::cisco_openh264_library_for_this_process().map(drop).map_err(|unusable| unusable.to_string());
        let (candidates, openh264_left_out) = encoder_candidates_for_this_host(candidates, openh264).map_err(Some)?;
        Ok((CaptureRequest { program: self.capture_program.clone(), candidates }, openh264_left_out))
    }

    fn send_notice(&self, kind: RemoteHostNoticeKind) {
        self.net.send_message(&AgentToNetMessage::Notice(RemoteHostNotice { kind, detail: None }));
    }

    fn inject(&mut self, events: Vec<RemoteInputEvent>) {
        let Some(session) = &mut self.active else {
            agent_log!("{} input events without a session were dropped", events.len());
            return;
        };
        // net 이 이미 걸렀지만 한 번 더 본다 — 상대가 net 뿐이라 싸다(§7.6).
        if session.permission != RemotePermission::Control {
            agent_log!("{} input events for a view-only session were dropped", events.len());
            return;
        }
        // 로그온 화면: 주인 확인 전의 사용자 데스크톱에는 아무것도 넣지 않는다(remote-logon-screen §4.2) — 장부에도 적지 않는다. 그 전에 눌린
        // 키는 세션 정리가 뗀다. 알림은 1초 감시(`note_logon_child_reach`)가 한 번 보낸다
        if self.logon_child.as_ref().is_some_and(|gate| (gate.desktop_reach)() == LogonChildDesktopReach::HeldForOwner) {
            return;
        }
        let (events, dropped) = retain_injectable_input_events(events);
        if dropped > 0 {
            agent_log!("{dropped} input events that cannot be injected were dropped");
        }
        // SAS 는 Windows 호스트만 낸다(권한 입력 중계의 SendSAS) — 다른 OS 의 변환기는 아무것도 넣지 않고 넘긴다.
        if !cfg!(windows) && events.contains(&RemoteInputEvent::SecureAttention) {
            agent_log!("Ctrl+Alt+Del (SecureAttention) from the viewer was ignored: only a Windows host can raise it");
        }
        // 주입보다 먼저 적는다 — 주입 도중에 죽어도 정리가 뗄 키를 안다.
        for event in &events {
            session.pressed.observe(event);
        }
        self.backend.inject(&events);
    }

    fn release_held_inputs(&mut self) {
        if let Some(session) = &mut self.active {
            self.backend.release_inputs(&session.pressed.release_all());
        }
    }

    /// 주 루프가 늦어도 이때는 깨어나 `probe_desktop_if_due` 를 불러야 한다. 세션이 없으면 잴 것이 없다.
    pub(crate) fn desktop_probe_due_at(&self) -> Option<Instant> {
        self.active.as_ref().map(|session| session.next_desktop_probe)
    }

    /// 세션 동안 `CONTROL_REACH_PROBE_INTERVAL_MS` 에 한 번: 화면 보호기를 걷고, 모니터 구성이 바뀌었으면 따라가고,
    /// 입력이 닿는지 재서 달라졌으면 뷰어에 알린다.
    pub(crate) fn probe_desktop_if_due(&mut self, now: Instant) {
        let Some(session) = &mut self.active else { return };
        if now < session.next_desktop_probe {
            return;
        }
        session.next_desktop_probe = now + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);
        self.backend.keep_screen_awake();
        if self.backend.host_stopped_sharing() {
            self.end_session(SessionEndTrigger::HostStoppedSharing);
            return;
        }
        if let Some(change) = self.backend.display_change() {
            self.follow_display_change(change);
        }
        let observed = self.backend.control_reach();
        self.note_control_reach(observed);
        self.note_logon_child_reach();
    }

    /// `--logon-child`: 입력 데스크톱이 주인 확인 전의 사용자 데스크톱으로 넘어가면 뷰어에 "넘겨받는 중"을 한 번 알린다(§4.2). 그동안 영상은
    /// 캡쳐 감독이 띄우지 않고(`logon_child_windows::start_logon_capture_child`) 입력은 `inject` 가 버린다.
    fn note_logon_child_reach(&mut self) {
        let Some(gate) = &mut self.logon_child else { return };
        let holding = (gate.desktop_reach)() == LogonChildDesktopReach::HeldForOwner;
        if holding == gate.holding {
            return;
        }
        gate.holding = holding;
        if holding {
            agent_log!("the input desktop is a user's the logon service has not confirmed as the owner: video is held and input is dropped");
            self.send_notice(RemoteHostNoticeKind::HandingOver);
        } else {
            agent_log!("the input desktop is reachable again");
        }
    }

    /// 모니터 구성이 바뀌었다(§11.3): net 에 새 목록과 잡던 디스플레이의 새 번호를 알리고(net 이 뷰어에 넘긴다), 돌던 캡쳐가
    /// 옛 인자로 남으면 새 인자로 다시 띄운다. 목록이 캡쳐보다 먼저 나간다 — net 이 새 실행의 머리에 새 번호를 싣게.
    fn follow_display_change(&mut self, change: DisplayChange) {
        agent_log!("the display layout changed: {} displays now, capture {:?}", change.displays.len(), change.capture);
        let no_display = change.displays.is_empty();
        self.net.send_message(&AgentToNetMessage::Displays { displays: change.displays, capture_display_id: change.capture.display_id() });
        if no_display {
            self.send_notice(RemoteHostNoticeKind::NoDisplay);
        }
        // 보던 화면이 말없이 다른 모니터로 바뀌면 뷰어는 원격 PC 가 이상해진 줄 안다(§13 Q42 → (b) 알린다)
        if let Some(kind) = change.capture.viewer_notice() {
            self.send_notice(kind);
        }
        if let Some(session) = &mut self.active {
            session.main_display_id = change.capture.display_id();
        }
        // 보조 화면은 번호가 바뀐 모니터를 쫓지 않고 닫는다 — 창이 "끝났다"를 보이고 사용자가 다시 연다
        self.stop_all_view_captures(true);
        // 멈춰 있는 캡쳐는 net 이 다음 `CaptureStart` 에 새 번호를 실어 띄운다
        let (Some(display_id), Some(running)) = (change.capture.restart_display_id(), self.active.as_ref().and_then(|session| session.capture)) else { return };
        self.start_capture(display_id, running.rung, running.boost, running.cursor, running.viewer_box, running.screen_codec);
    }

    fn note_control_reach(&mut self, observed: DesktopControlReach) {
        let Some(session) = &mut self.active else { return };
        if let Some(kind) = session.control_reach.observe(observed, session.permission) {
            if kind == RemoteHostNoticeKind::ElevatedWindow {
                if let Some(evidence) = self.backend.elevated_window_evidence() {
                    agent_log!("telling the viewer an elevated window is in front: {evidence}");
                }
            }
            self.send_notice(kind);
        }
    }

    pub(crate) fn on_capture_gave_up(&mut self, request_id: u64) {
        let Some(session) = &mut self.active else { return };
        let Some(capture) = session.capture.filter(|capture| capture.request_id == request_id) else { return };
        // OpenH264 를 뺀 채 남은 후보(하드웨어 · 소프트웨어 MFT)까지 실패했다 — captureFailed 로 끝내면 뷰어는 "캡쳐 실패"만 안다. 캡쳐가 하나도 없는
        // 경우(`encoder_candidates_for_this_host`)와 같이 세션을 두고 사유를 알린다(디스플레이가 없을 때와 같은 꼴).
        if capture.openh264_left_out {
            session.capture = None;
            agent_log!("capture gave up without the OpenH264 candidate; telling the viewer the host needs the Cisco OpenH264 codec");
            self.net.send_message(&AgentToNetMessage::Notice(openh264_missing_notice()));
            return;
        }
        self.end_session(SessionEndTrigger::CaptureGaveUp);
    }

    /// 세션 종료 정리. 세션이 없으면 아무 일도 하지 않는다.
    pub(crate) fn end_session(&mut self, trigger: SessionEndTrigger) {
        // 꺼내는 것이 "한 번만"을 만든다 — 계기가 겹쳐도(SessionEnd 직후의 stdin EOF 등) 둘째부터는 할 일이 없다.
        let Some(mut session) = self.active.take() else { return };
        // 먼저 세운다 — 기다리지 않는다(읽기 도중인 스레드는 그 읽기가 끝난 뒤 스스로 끝나고, 그 뒤로는 보내지 않는다)
        drop(session.clipboard.take());
        let reason = trigger.session_end_reason();
        let mut locked = false;
        let lock = match &self.logon_child {
            Some(gate) => logon_child_locks_at_session_end(reason, (gate.handed_over)(), (gate.user_desktop_unlocked)()),
            None => session.unattended || session.lock_on_end,
        };
        for step in session_teardown_steps(lock).iter().copied() {
            // 한 단계가 패닉해도 다음 단계로 간다 — 앞 단계의 버그가 잠금을 건너뛰게 두지 않는다.
            let ran = catch_unwind(AssertUnwindSafe(|| match step {
                SessionTeardownStep::ReleaseHeldInputs => self.backend.release_inputs(&session.pressed.release_all()),
                SessionTeardownStep::StopCapture => {
                    self.capture.stop_and_wait();
                    for running in session.views.drain(..) {
                        if let Some(Some(supervisor)) = self.view_captures.get(usize::from(running.view.saturating_sub(1))) {
                            supervisor.stop_and_wait();
                        }
                    }
                }
                SessionTeardownStep::RestoreDisplayModes => self.backend.restore_display_modes(&session.display_originals),
                SessionTeardownStep::FinishDesktopSession => self.backend.finish_desktop_session(reason),
                SessionTeardownStep::LockDesktop => self.backend.lock_desktop(),
                SessionTeardownStep::ConfirmDesktopLocked => locked = self.backend.desktop_is_locked(),
            }));
            if ran.is_err() {
                agent_log!("session teardown step {step:?} panicked; the remaining steps still run");
            }
        }
        self.net.send_message(&AgentToNetMessage::SessionEnded { locked, reason });
    }
}

/// gsc 후보의 자리. 백엔드는 gsc 를 맨 앞에 둔다(`capture_child_specs`) — `Last` 는 그것을 H.264 후보들 뒤로 옮긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenCodecCandidate {
    /// 뷰어가 gsc1 을 알리지 않았다(또는 이 호스트에서 gsc 가 안 떴다) — H.264 후보만.
    Absent,
    First,
    /// [동영상 모드] — H.264 후보가 다 실패한 호스트에서도 화면이 이어진다.
    Last,
}

impl ScreenCodecCandidate {
    fn of_capture_start(screen_codec: bool, screen_codec_last: bool) -> Self {
        match (screen_codec, screen_codec_last) {
            (true, _) => Self::First,
            (false, true) => Self::Last,
            (false, false) => Self::Absent,
        }
    }

    fn place(self, mut candidates: Vec<crate::capture_supervisor::CaptureChildSpec>) -> Vec<crate::capture_supervisor::CaptureChildSpec> {
        if self == Self::Last {
            let screen_codec_name = crate::native_capture::NativeCaptureEncoder::ScreenCodec.name();
            // 안정 정렬이라 H.264 후보끼리의 순서는 그대로다
            candidates.sort_by_key(|spec| spec.encoder_name == screen_codec_name);
        }
        candidates
    }
}

/// 뷰어에 "이 PC 에는 쓸 수 있는 H.264 인코더가 없다 — 호스트의 설정 › 원격에서 OpenH264 코덱을 받아야 한다"를 알린다. 새 알림 종류를
/// 만들지 않고 "캡쳐 도구가 없다"(`captureToolMissing` — 옛 ffmpeg 시절의 것)에 인코더 이름을 싣는다: 옛 뷰어도 읽고(업데이트 안내로),
/// 새 뷰어는 `detail` 로 코덱 안내를 고른다.
fn openh264_missing_notice() -> RemoteHostNotice {
    RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureToolMissing, detail: Some(crate::native_capture::NativeCaptureEncoder::OpenH264.name().to_string()) }
}

/// OpenH264 를 쓸 수 없으면(`openh264` = 그 사유) 그 후보를 뺀다. Ok = (남은 후보, 코덱 안내를 띄울 수 있는가). Err = 띄울 후보가 없다 — 처음부터
/// 없으면 디스플레이가 없는 것이고, OpenH264 를 빼서 없어졌으면 인코더가 없는 것이다. gsc 후보가 남았으면 안내하지 않는다(계약 §3) — 그 뷰어는
/// OpenH264 없이 볼 수 있고, 다 실패했다면 코덱을 받아도 풀리지 않는 일이다.
fn encoder_candidates_for_this_host(candidates: Vec<crate::capture_supervisor::CaptureChildSpec>, openh264: Result<(), String>) -> Result<(Vec<crate::capture_supervisor::CaptureChildSpec>, bool), RemoteHostNotice> {
    if candidates.is_empty() {
        return Err(RemoteHostNotice { kind: RemoteHostNoticeKind::NoDisplay, detail: None });
    }
    let Err(unusable) = openh264 else { return Ok((candidates, false)) };
    let openh264_name = crate::native_capture::NativeCaptureEncoder::OpenH264.name();
    let before = candidates.len();
    let candidates: Vec<_> = candidates.into_iter().filter(|spec| spec.encoder_name != openh264_name).collect();
    let left_out = candidates.len() != before;
    if left_out {
        agent_log!("the OpenH264 encoder candidate was left out: {unusable}");
    }
    if candidates.is_empty() {
        return Err(openh264_missing_notice());
    }
    let screen_codec_name = crate::native_capture::NativeCaptureEncoder::ScreenCodec.name();
    let has_screen_codec = candidates.iter().any(|spec| spec.encoder_name == screen_codec_name);
    Ok((candidates, left_out && !has_screen_codec))
}

/// 보조 화면의 후보 — gsc 후보가 있으면 OpenH264 가 없어도 뜬다(주 화면과 같은 규칙). Err(Some) = 주 창에도 알릴 사유다: 보조 화면을 H.264 로만
/// 받는 뷰어(v0.29.0)에서는 주 화면이 gsc 로 잘 나와도 보조 화면은 OpenH264 가 없으면 못 뜨는데, `ViewEnded` 만으로는 보조 창이 엉뚱한
/// 사유(모니터 구성 변경)를 보인다. 후보가 처음부터 없는 것(NoDisplay)은 그 모니터만의 일이라 세션 전체의 알림으로 올리지 않는다.
fn view_encoder_candidates(candidates: Vec<crate::capture_supervisor::CaptureChildSpec>, openh264: Result<(), String>) -> Result<Vec<crate::capture_supervisor::CaptureChildSpec>, Option<RemoteHostNotice>> {
    match encoder_candidates_for_this_host(candidates, openh264) {
        Ok((candidates, _)) => Ok(candidates),
        Err(notice) if notice.kind == RemoteHostNoticeKind::NoDisplay => Err(None),
        Err(notice) => Err(Some(notice)),
    }
}

#[cfg(all(test, feature = "fake-agent"))]
mod tests {
    use super::*;
    use crate::desktop_backend::FakeDesktop;
    use crate::test_support::{memory_net_writer, written_net_frames, TempFakeInputLog, WrittenNetFrame};
    use gpv_remote_core::redacted::Redacted;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// `capture_program` = 가짜 백엔드가 띄울 실행 파일(도우미 자신 자리). 띄우지 못하면 캡쳐 감독이 포기한다 — 여기서는 그 통보를 버린다.
    fn fake_guard(input_log: &TempFakeInputLog, capture_program: Option<PathBuf>) -> (SessionGuard, Arc<Mutex<Vec<u8>>>) {
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        (SessionGuard::new(DesktopBackend::Fake(FakeDesktop::open(&input_log.0).unwrap()), capture, capture_program, net), written)
    }

    fn session_start(permission: RemotePermission, unattended: bool) -> NetToAgentMessage {
        NetToAgentMessage::SessionStart { label: "desk".into(), permission, unattended }
    }

    fn inject(events: Vec<RemoteInputEvent>) -> NetToAgentMessage {
        NetToAgentMessage::Inject { events: Redacted::new(events) }
    }

    fn key_down(code: &str) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down: true, repeat: false }
    }

    fn markers(input_log: &TempFakeInputLog) -> Vec<String> {
        input_log.lines().iter().filter_map(|line| line.get("marker").and_then(|marker| marker.as_str()).map(str::to_string)).collect()
    }

    #[test]
    fn teardown_steps_keep_the_design_order_and_only_unattended_sessions_lock() {
        use SessionTeardownStep::{ConfirmDesktopLocked, FinishDesktopSession, LockDesktop, ReleaseHeldInputs, RestoreDisplayModes, StopCapture};
        assert_eq!(session_teardown_steps(true), [ReleaseHeldInputs, StopCapture, RestoreDisplayModes, FinishDesktopSession, LockDesktop, ConfirmDesktopLocked]);
        assert_eq!(session_teardown_steps(false), [ReleaseHeldInputs, StopCapture, RestoreDisplayModes, FinishDesktopSession]);
    }

    #[test]
    fn every_trigger_runs_the_same_teardown_exactly_once() {
        let triggers = [
            (SessionEndTrigger::NetRequested(RemoteSessionEndReason::ViewerLeft), "viewerLeft"),
            (SessionEndTrigger::NetLinkLost, "connectionLost"),
            (SessionEndTrigger::TerminationSignal, "hostShutdown"),
            (SessionEndTrigger::Panic, "unknown"),
            (SessionEndTrigger::HostStoppedSharing, "hostStopped"),
            (SessionEndTrigger::HostConsentTimedOut, "hostConsentTimedOut"),
        ];
        for (index, (trigger, expected_reason)) in triggers.into_iter().enumerate() {
            let input_log = TempFakeInputLog::new(&format!("teardown-{index}"));
            let (mut guard, written) = fake_guard(&input_log, None);
            guard.on_net_message(session_start(RemotePermission::Control, true));
            guard.on_net_message(inject(vec![key_down("ControlLeft"), key_down("ShiftLeft"), RemoteInputEvent::Button { n: 0, down: true }]));

            guard.end_session(trigger);
            let lines = input_log.lines();
            assert_eq!(
                lines[4..],
                [
                    // 나중에 눌린 것부터, 버튼 먼저
                    json!({ "marker": "releaseAll", "released": [
                        { "t": "button", "n": 0, "down": false },
                        { "t": "key", "code": "ShiftLeft", "down": false, "repeat": false },
                        { "t": "key", "code": "ControlLeft", "down": false, "repeat": false },
                    ] }),
                    json!({ "marker": "sessionEnd", "reason": expected_reason }),
                    json!({ "marker": "lockRequested" }),
                ],
                "{trigger:?}"
            );
            let frames = written_net_frames(&written);
            assert_eq!(frames.last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: true, reason: serde_json::from_value(json!(expected_reason)).unwrap() })), "{trigger:?}");

            // 계기가 겹쳐도 정리는 한 번이다 — 기록도 SessionEnded 도 늘지 않는다
            guard.end_session(SessionEndTrigger::NetLinkLost);
            guard.end_session(SessionEndTrigger::Panic);
            assert_eq!(input_log.lines().len(), lines.len(), "{trigger:?}");
            assert_eq!(written_net_frames(&written).len(), frames.len(), "{trigger:?}");
        }
    }

    fn fake_backend(guard: &mut SessionGuard) -> &mut FakeDesktop {
        let DesktopBackend::Fake(fake) = &mut guard.backend else { panic!("these tests run on the fake backend") };
        fake
    }

    #[test]
    fn a_host_that_stops_sharing_ends_the_session_at_the_next_probe() {
        let input_log = TempFakeInputLog::new("host-stopped-sharing");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, false));
        let due = guard.desktop_probe_due_at().expect("a session schedules a probe");
        guard.probe_desktop_if_due(due);
        assert!(guard.active.is_some(), "a probe without the flag keeps the session");
        fake_backend(&mut guard).host_stopped_sharing = true;
        guard.probe_desktop_if_due(due + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS));
        assert!(guard.active.is_none());
        assert_eq!(input_log.lines().last(), Some(&json!({ "marker": "sessionEnd", "reason": "hostStopped" })));
        let ended = |written: &Mutex<Vec<u8>>| written_net_frames(written).into_iter().filter(|frame| matches!(frame, WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { .. }))).collect::<Vec<_>>();
        assert_eq!(ended(&written), [WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostStopped })]);
        // 세션이 없으면 더 잴 것도 끝낼 것도 없다
        guard.probe_desktop_if_due(due + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS * 5));
        assert_eq!(ended(&written).len(), 1);
    }

    #[test]
    fn a_consent_dialog_on_the_host_is_announced_before_the_display_list() {
        let input_log = TempFakeInputLog::new("needs-local-consent");
        let (mut guard, written) = fake_guard(&input_log, None);
        let said = |written: &Mutex<Vec<u8>>| {
            written_net_frames(written)
                .into_iter()
                .filter_map(|frame| match frame {
                    WrittenNetFrame::Message(AgentToNetMessage::Notice(notice)) => Some(format!("{:?}", notice.kind)),
                    WrittenNetFrame::Message(AgentToNetMessage::Displays { .. }) => Some("Displays".to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        guard.on_net_message(session_start(RemotePermission::View, false));
        assert_eq!(said(&written), ["Displays"], "no dialog, no notice");
        fake_backend(&mut guard).awaiting_local_consent = true;
        guard.on_net_message(session_start(RemotePermission::View, false));
        assert_eq!(said(&written)[1..], ["NeedsLocalConsent", "Displays"]);
    }

    #[test]
    fn a_consent_dialog_no_one_answers_ends_the_session_without_a_display_list() {
        let input_log = TempFakeInputLog::new("consent-timed-out");
        let (mut guard, written) = fake_guard(&input_log, None);
        let fake = fake_backend(&mut guard);
        fake.awaiting_local_consent = true;
        fake.host_consent_timed_out = true;
        guard.on_net_message(session_start(RemotePermission::View, false));
        assert!(guard.active.is_none());
        assert_eq!(input_log.lines().last(), Some(&json!({ "marker": "sessionEnd", "reason": "hostConsentTimedOut" })));
        // 동의 창 알림 뒤에 곧바로 끝 — 목록도 noDisplay 도 보내지 않는다
        assert_eq!(
            written_net_frames(&written),
            [
                WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::NeedsLocalConsent, detail: None })),
                WrittenNetFrame::Message(AgentToNetMessage::LockSupport { can_lock: true }),
                WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostConsentTimedOut }),
            ]
        );
    }

    #[test]
    fn an_attended_session_is_never_locked() {
        let input_log = TempFakeInputLog::new("attended");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, false));
        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd"]);
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ConnectionLost })));
    }

    #[test]
    fn lock_on_end_locks_an_attended_control_session_however_it_ends() {
        let triggers = [
            SessionEndTrigger::NetRequested(RemoteSessionEndReason::Idle),
            SessionEndTrigger::NetRequested(RemoteSessionEndReason::HostStopped),
            SessionEndTrigger::NetLinkLost,
            SessionEndTrigger::TerminationSignal,
            SessionEndTrigger::Panic,
            SessionEndTrigger::CaptureGaveUp,
            SessionEndTrigger::HostStoppedSharing,
            SessionEndTrigger::ReplacedByNewSession,
        ];
        for (index, trigger) in triggers.into_iter().enumerate() {
            let input_log = TempFakeInputLog::new(&format!("lock-on-end-{index}"));
            let (mut guard, written) = fake_guard(&input_log, None);
            guard.on_net_message(session_start(RemotePermission::Control, false));
            guard.on_net_message(NetToAgentMessage::LockOnEnd { on: true });
            guard.end_session(trigger);
            assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd", "lockRequested"], "{trigger:?}");
            assert!(matches!(written_net_frames(&written).last(), Some(WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: true, .. }))), "{trigger:?}");
        }
    }

    #[test]
    fn lock_on_end_turned_back_off_does_not_lock_and_view_only_sessions_cannot_lock() {
        let input_log = TempFakeInputLog::new("lock-on-end-off");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, false));
        guard.on_net_message(NetToAgentMessage::LockOnEnd { on: true });
        guard.on_net_message(NetToAgentMessage::LockOnEnd { on: false });
        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd"]);
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::ConnectionLost })));

        // 보기 전용 세션 · 세션 밖: net 이 걸렀어야 하는 것 — 도우미가 한 번 더 건다
        guard.on_net_message(NetToAgentMessage::LockDesktop);
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::LockDesktop);
        guard.on_net_message(NetToAgentMessage::LockOnEnd { on: true });
        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(markers(&input_log)[3..], ["sessionStart", "releaseAll", "sessionEnd"]);

        // 제어 세션의 [잠그기]는 곧바로 잠그고 세션은 그대로다 — 끝날 때는 토글을 켜지 않았으니 다시 잠그지 않는다
        guard.on_net_message(session_start(RemotePermission::Control, false));
        guard.on_net_message(NetToAgentMessage::LockDesktop);
        assert!(guard.active.is_some());
        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(markers(&input_log)[6..], ["sessionStart", "lockRequested", "releaseAll", "sessionEnd"]);
    }

    #[test]
    fn the_lock_support_is_announced_before_the_display_list() {
        let input_log = TempFakeInputLog::new("lock-support");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, false));
        let frames = written_net_frames(&written);
        assert_eq!(frames[0], WrittenNetFrame::Message(AgentToNetMessage::LockSupport { can_lock: true }));
        assert!(matches!(frames[1], WrittenNetFrame::Message(AgentToNetMessage::Displays { .. })));
        // 잠글 길이 없는 백엔드는 false 를 알린다 — 뷰어가 버튼을 그리지 않는다
        assert!(!DesktopBackend::Unavailable.can_lock());
    }

    #[test]
    fn input_reaches_the_backend_only_in_a_control_session() {
        let input_log = TempFakeInputLog::new("view-only");
        let (mut guard, _written) = fake_guard(&input_log, None);
        guard.on_net_message(inject(vec![key_down("KeyA")]));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(inject(vec![key_down("KeyB"), RemoteInputEvent::Move { x: 1, y: 2 }]));
        guard.on_net_message(NetToAgentMessage::ReleaseAll);
        guard.on_net_message(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::HostStopped });
        guard.on_net_message(inject(vec![key_down("KeyC")]));
        // 입력 이벤트 줄(marker 가 없는 줄)이 하나도 없다
        assert_eq!(markers(&input_log).len(), input_log.lines().len());
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "releaseAll", "sessionEnd"]);
    }

    /// `predicate` 가 참이 될 때까지(클립보드는 따로 도는 스레드의 일이라 곧바로 보이지 않는다). 폴링은 400ms 지만 느린 회차(병렬
    /// 테스트 · 빌드와 겹침)를 위해 넉넉히 기다린다 — 통과하는 회차는 기다리지 않는다.
    fn eventually(what: &str, mut predicate: impl FnMut() -> bool) {
        let give_up_at = Instant::now() + Duration::from_secs(10);
        while !predicate() {
            assert!(Instant::now() < give_up_at, "{what} did not happen within 10 s");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn clipboard_text(text: &str) -> NetToAgentMessage {
        NetToAgentMessage::ClipboardText { text: Redacted::new(text.to_string()) }
    }

    fn clipboard_lines(input_log: &TempFakeInputLog) -> Vec<serde_json::Value> {
        input_log.lines().into_iter().filter(|line| line.get("marker") == Some(&json!("clipboardText"))).collect()
    }

    fn clipboard_frames(written: &Mutex<Vec<u8>>) -> Vec<String> {
        written_net_frames(written)
            .into_iter()
            .filter_map(|frame| match frame {
                WrittenNetFrame::Message(AgentToNetMessage::ClipboardText { text }) => Some(text.into_inner()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_clipboard_is_left_alone_outside_a_control_session() {
        let input_log = TempFakeInputLog::new("clipboard-view-only");
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let mut fake = FakeDesktop::open(&input_log.0).unwrap();
        fake.host_clipboard_copy = Some("copied on the host".into());
        let mut guard = SessionGuard::new(DesktopBackend::Fake(fake), capture, None, net);

        guard.on_net_message(clipboard_text("before any session"));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(clipboard_text("in a view-only session"));
        // 폴링이 여러 번 돌 시간 — 제어 세션이라면 호스트의 복사가 이 안에 나갔다
        std::thread::sleep(Duration::from_millis(1_000));
        guard.on_net_message(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        guard.on_net_message(clipboard_text("after the session"));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(clipboard_lines(&input_log), Vec::<serde_json::Value>::new());
        assert_eq!(clipboard_frames(&written), Vec::<String>::new());
    }

    #[test]
    fn a_control_session_syncs_both_ways_without_echoing_back() {
        let input_log = TempFakeInputLog::new("clipboard-control");
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let mut fake = FakeDesktop::open(&input_log.0).unwrap();
        fake.host_clipboard_copy = Some("copied on the host".into());
        let mut guard = SessionGuard::new(DesktopBackend::Fake(fake), capture, None, net);
        guard.on_net_message(session_start(RemotePermission::Control, false));

        // 호스트 → 뷰어: 세션이 시작된 뒤의 복사가 한 번 나간다
        eventually("the host copy to reach net", || clipboard_frames(&written) == ["copied on the host"]);
        // 뷰어 → 호스트: 넣는다. 상한을 넘는 것은 넣지 않는다
        guard.on_net_message(clipboard_text(&"a".repeat(gpv_remote_core::wire::CLIPBOARD_TEXT_MAX_BYTES + 1)));
        guard.on_net_message(clipboard_text("from the viewer"));
        eventually("the viewer text to be applied", || clipboard_lines(&input_log) == [json!({ "marker": "clipboardText", "text": "from the viewer" })]);
        // 넣은 것이 다음 폴링에서 "바뀐 것"으로 보여도 되돌려 보내지 않는다
        std::thread::sleep(Duration::from_millis(1_000));
        assert_eq!(clipboard_frames(&written), ["copied on the host"]);

        // 세션이 끝난 뒤에 온 것은 넣지 않는다
        guard.on_net_message(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        guard.on_net_message(clipboard_text("too late"));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(clipboard_lines(&input_log).len(), 1);
    }

    #[test]
    fn a_second_session_start_tears_the_first_session_down_first() {
        let input_log = TempFakeInputLog::new("replaced");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, true));
        guard.on_net_message(session_start(RemotePermission::View, false));
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd", "lockRequested", "sessionStart"]);
        assert_eq!(input_log.lines()[2], json!({ "marker": "sessionEnd", "reason": "preempted" }));
        assert!(written_net_frames(&written).contains(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::Preempted })));
    }

    #[test]
    fn only_the_sessions_own_capture_request_can_end_it() {
        let input_log = TempFakeInputLog::new("capture-gave-up");
        // 가짜 백엔드의 후보는 OpenH264 하나다 — 라이브러리가 있어야 목록에 남는다
        crate::cisco_openh264_library_for_tests();
        // 없는 실행 파일이라 캡쳐는 뜨지 않지만 요청 번호는 세션에 남는다
        let missing_child = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-child");
        let (mut guard, written) = fake_guard(&input_log, Some(missing_child));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160, boost: false, cursor: true, screen_codec: false, screen_codec_last: false });
        guard.on_capture_gave_up(41);
        assert_eq!(markers(&input_log), ["sessionStart"]);
        guard.on_capture_gave_up(0);
        assert_eq!(input_log.lines().last(), Some(&json!({ "marker": "sessionEnd", "reason": "captureFailed" })));
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::CaptureFailed })));
    }

    #[test]
    fn a_display_change_is_announced_and_restarts_only_a_running_capture() {
        use crate::desktop_backend::DisplayChangeCapture::{Keep, Move, NoTarget, Restart};
        use gpv_remote_core::wire::RemoteDisplay;
        let input_log = TempFakeInputLog::new("display-change");
        crate::cisco_openh264_library_for_tests();
        let missing_child = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-child");
        let (mut guard, written) = fake_guard(&input_log, Some(missing_child));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 3, rung: 2, max_width: 1280, max_height: 720, boost: false, cursor: false, screen_codec: false, screen_codec_last: false });
        let one_display = vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true, modes: Vec::new() }];
        let mut due = guard.desktop_probe_due_at().expect("a session schedules a probe");
        let mut probe_with = |guard: &mut SessionGuard, capture| {
            let DesktopBackend::Fake(fake) = &mut guard.backend else { panic!("these tests run on the fake backend") };
            let displays = if capture == NoTarget { Vec::new() } else { one_display.clone() };
            fake.display_change = Some(DisplayChange { displays, capture });
            guard.probe_desktop_if_due(due);
            due += Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);
        };
        let running = |guard: &SessionGuard| guard.active.as_ref().and_then(|session| session.capture).map(|capture| (capture.request_id, capture.rung, capture.viewer_box));
        #[derive(Debug, PartialEq)]
        enum Said {
            Displays(usize, Option<u32>),
            Notice(RemoteHostNoticeKind),
        }
        let announced = || {
            written_net_frames(&written)
                .into_iter()
                .filter_map(|frame| match frame {
                    WrittenNetFrame::Message(AgentToNetMessage::Displays { displays, capture_display_id }) => Some(Said::Displays(displays.len(), capture_display_id)),
                    // 캡쳐 감독의 captureExited 는 제 스레드에서 아무 때나 끼어든다 — 이 경로가 내는 두 종류만 본다
                    WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind: kind @ (RemoteHostNoticeKind::NoDisplay | RemoteHostNoticeKind::DisplayMoved), .. })) => {
                        Some(Said::Notice(kind))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let viewer_box = ViewerCaptureBox { max_width: 1280, max_height: 720 };
        assert_eq!(running(&guard), Some((0, 2, viewer_box)));

        // 번호만 바뀌었다 — 알리기만 하고 캡쳐는 그대로, 같은 화면이 계속 보이니 알림은 없다
        probe_with(&mut guard, Keep { display_id: 0 });
        assert_eq!(announced()[1..], [Said::Displays(1, Some(0))]);
        assert_eq!(running(&guard), Some((0, 2, viewer_box)));
        // 잡던 디스플레이가 사라졌다 — 목록 · 옮겨 간 알림 뒤에 같은 단 · 같은 상자로 새 요청을 건다
        probe_with(&mut guard, Move { display_id: 0 });
        assert_eq!(announced()[2..], [Said::Displays(1, Some(0)), Said::Notice(RemoteHostNoticeKind::DisplayMoved)]);
        assert_eq!(running(&guard), Some((1, 2, viewer_box)));
        // 영상 커서를 숨긴 실행(§10-P)은 다시 띄워도 숨긴 채다
        assert_eq!(guard.active.as_ref().and_then(|session| session.capture).map(|capture| capture.cursor), Some(false));
        // 뷰어가 멈춰 둔 캡쳐는 다시 띄우지 않는다 — net 이 다음 CaptureStart 에 새 번호를 싣는다
        guard.on_net_message(NetToAgentMessage::CaptureStop);
        probe_with(&mut guard, Restart { display_id: 0 });
        assert_eq!(announced()[4..], [Said::Displays(1, Some(0))]);
        assert_eq!(running(&guard), None);
        // 멈춰 있어도 옮겨 갔으면 알린다 — Resume 하면 다른 화면이 나온다
        probe_with(&mut guard, Move { display_id: 0 });
        assert_eq!(announced()[5..], [Said::Displays(1, Some(0)), Said::Notice(RemoteHostNoticeKind::DisplayMoved)]);
        assert_eq!(running(&guard), None);
        // 출력이 하나도 안 남았다 — 빈 목록과 noDisplay
        probe_with(&mut guard, NoTarget);
        assert_eq!(announced()[7..], [Said::Displays(0, None), Said::Notice(RemoteHostNoticeKind::NoDisplay)]);
        // 세션은 그대로다
        assert!(guard.active.is_some());
        assert_eq!(markers(&input_log), ["sessionStart"]);
    }

    fn set_display_mode(display_id: u32, width: u32, height: u32) -> NetToAgentMessage {
        NetToAgentMessage::SetDisplayMode { display_id, width, height }
    }

    #[test]
    fn a_changed_display_mode_is_restored_to_the_first_mode_however_the_session_ends() {
        use crate::desktop_backend::FAKE_DISPLAY_DEVICE;
        use gpv_remote_core::wire::RemoteDisplayMode;
        let triggers = [
            SessionEndTrigger::NetRequested(RemoteSessionEndReason::ViewerLeft),
            SessionEndTrigger::NetRequested(RemoteSessionEndReason::Idle),
            SessionEndTrigger::NetLinkLost,
            SessionEndTrigger::TerminationSignal,
            SessionEndTrigger::Panic,
            SessionEndTrigger::CaptureGaveUp,
            SessionEndTrigger::HostStoppedSharing,
            SessionEndTrigger::ReplacedByNewSession,
        ];
        for (index, trigger) in triggers.into_iter().enumerate() {
            let input_log = TempFakeInputLog::new(&format!("display-mode-{index}"));
            let (mut guard, written) = fake_guard(&input_log, None);
            guard.on_net_message(session_start(RemotePermission::Control, false));
            // 두 번 바꿔도 되돌릴 곳은 세션 전의 해상도다
            guard.on_net_message(set_display_mode(0, 640, 360));
            guard.on_net_message(set_display_mode(0, 1280, 720));
            guard.on_net_message(set_display_mode(0, 640, 360));
            guard.end_session(trigger);
            assert_eq!(markers(&input_log)[..7], ["sessionStart", "displayModeSet", "displayModeSet", "displayModeSet", "releaseAll", "displaysRestored", "sessionEnd"], "{trigger:?}");
            assert_eq!(input_log.lines()[5]["displays"], json!([{ "device": FAKE_DISPLAY_DEVICE, "width": 1280, "height": 720 }]), "{trigger:?}");
            let frames = written_net_frames(&written);
            let changed: Vec<_> = frames.iter().filter_map(|frame| match frame {
                WrittenNetFrame::Message(AgentToNetMessage::DisplayModeChanged { display_id: 0, device, from, to }) if device == FAKE_DISPLAY_DEVICE => Some((*from, *to)),
                _ => None,
            }).collect();
            let mode = |width, height| RemoteDisplayMode { width, height };
            assert_eq!(changed, [(mode(1280, 720), mode(640, 360)), (mode(640, 360), mode(1280, 720)), (mode(1280, 720), mode(640, 360))]);
            // 바꾼 뒤의 목록은 1초 감시와 같은 길로 곧바로 나간다
            assert!(frames.iter().any(|frame| matches!(frame, WrittenNetFrame::Message(AgentToNetMessage::Displays { displays, capture_display_id: Some(0) }) if displays[0].width == 640)));
        }
    }

    #[test]
    fn a_display_mode_changes_only_in_a_control_session_and_only_to_an_offered_mode() {
        let input_log = TempFakeInputLog::new("display-mode-refused");
        let (mut guard, written) = fake_guard(&input_log, None);
        let failures = |written: &Mutex<Vec<u8>>| {
            written_net_frames(written).iter().filter(|frame| matches!(frame, WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::DisplayModeFailed, .. })))).count()
        };
        // 세션 밖 · 보기 전용 세션: net 이 걸렀어야 하는 것 — 알리지도 않고 버린다
        guard.on_net_message(set_display_mode(0, 640, 360));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(set_display_mode(0, 640, 360));
        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(failures(&written), 0);
        // 제어 세션이라도 목록에 없는 값 · 모르는 모니터 · 지금 값은 실패로 알린다
        guard.on_net_message(session_start(RemotePermission::Control, false));
        guard.on_net_message(set_display_mode(0, 1600, 900));
        guard.on_net_message(set_display_mode(4, 640, 360));
        guard.on_net_message(set_display_mode(0, 1280, 720));
        assert_eq!(failures(&written), 3);
        guard.end_session(SessionEndTrigger::NetLinkLost);
        // 바꾼 것이 없으니 되돌릴 것도 없다
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd", "sessionStart", "releaseAll", "sessionEnd"]);
    }

    /// 화면 당김은 그 화면 번호의 감독에게만 간다 — 실행 번호가 감독마다 0 부터라 보조 화면의 요청이 주 화면 자식에 닿으면 두 화면의 누계가
    /// 섞인다. 열지 않은 번호 · 범위 밖 · 닫은 번호의 당김은 버린다(감독은 닫은 뒤에도 살아 있다).
    #[test]
    fn screen_pulls_reach_the_supervisor_of_their_view() {
        use crate::screen_codec_capture::{screen_pull_request_message, screen_pull_reset_message};
        let input_log = TempFakeInputLog::new("screen-pulls-by-view");
        let (guard, _) = fake_guard(&input_log, None);
        let (view_net, _) = memory_net_writer();
        let mut guard = guard.with_view_captures(Box::new(move |view| CaptureSupervisor::spawn_view_thread(view_net.for_view(view), || false, |_| {})));
        fake_backend(&mut guard).display_count = 2;
        let request = |view, drawn| NetToAgentMessage::ScreenRequest { view, drawn, up_to: drawn + 3, viewer_ms: 0 };
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::ViewCaptureStart { view: 1, display_id: 1, rung: 0, max_width: 1920, max_height: 1080, screen_codec: true, screen_codec_last: false });
        assert!(guard.active.as_ref().is_some_and(|session| session.views.iter().any(|running| running.view == 1)), "view 1 did not start");
        let main = guard.capture.record_screen_requests_for_test();
        let view_1 = guard.view_captures[0].as_ref().unwrap().record_screen_requests_for_test();

        guard.on_net_message(request(1, 2));
        guard.on_net_message(NetToAgentMessage::ScreenReset { view: 0 });
        guard.on_net_message(request(2, 7));
        guard.on_net_message(NetToAgentMessage::ScreenReset { view: 4 });
        guard.on_net_message(request(0, 5));
        guard.on_net_message(NetToAgentMessage::ScreenReset { view: 1 });
        // 자식이 없는 감독(프로그램 없음)이라 닫아도 끼운 버퍼는 남는다 — 버려지는 것은 라우팅 탓이다
        guard.on_net_message(NetToAgentMessage::ViewCaptureStop { view: 1 });
        guard.on_net_message(request(1, 9));

        let recorded = |buffer: &Mutex<Vec<u8>>| buffer.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(recorded(&view_1), [screen_pull_request_message(2, 5, 0), screen_pull_reset_message()].concat());
        assert_eq!(recorded(&main), [screen_pull_reset_message(), screen_pull_request_message(5, 8, 0)].concat());
    }
}


#[cfg(test)]
mod control_reach_tests {
    use super::*;
    use crate::test_support::{memory_net_writer, written_net_frames, WrittenNetFrame};
    use std::sync::{Arc, Mutex};

    fn guard_without_a_desktop_backend() -> (SessionGuard, Arc<Mutex<Vec<u8>>>) {
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        (SessionGuard::new(DesktopBackend::Unavailable, capture, None, net), written)
    }

    fn notices(written: &Mutex<Vec<u8>>) -> Vec<RemoteHostNoticeKind> {
        written_net_frames(written)
            .into_iter()
            .filter_map(|frame| match frame {
                WrittenNetFrame::Message(AgentToNetMessage::Notice(notice)) => Some(notice.kind),
                _ => None,
            })
            .collect()
    }

    /// 띄울 수 없는 보조 화면은 뷰어 창이 기다리지 않게 곧바로 `ViewEnded` 다 — 세션 밖 · 범위 밖 번호 · 잡을 모니터 없음 모두.
    #[test]
    fn an_extra_view_that_cannot_start_ends_at_once() {
        let (mut guard, written) = guard_without_a_desktop_backend();
        let start = |view| NetToAgentMessage::ViewCaptureStart { view, display_id: 1, rung: 0, max_width: 1920, max_height: 1080, screen_codec: false, screen_codec_last: false };
        guard.on_net_message(start(1));
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false });
        guard.on_net_message(start(0));
        guard.on_net_message(start(4));
        guard.on_net_message(start(2));
        // 뷰어가 닫은 것에는 답하지 않는다
        guard.on_net_message(NetToAgentMessage::ViewCaptureStop { view: 2 });
        let ended: Vec<u8> = written_net_frames(&written)
            .into_iter()
            .filter_map(|frame| match frame {
                WrittenNetFrame::Message(AgentToNetMessage::ViewEnded { view }) => Some(view),
                _ => None,
            })
            .collect();
        assert_eq!(ended, [1, 0, 4, 2]);
        assert!(guard.active.as_ref().is_some_and(|session| session.views.is_empty()));
    }

    #[test]
    fn a_change_in_control_reach_is_sent_to_the_viewer_once() {
        use RemoteHostNoticeKind::{ControlRestored, ElevatedWindow, NoDisplay, SecureDesktop};
        let (mut guard, written) = guard_without_a_desktop_backend();
        // 세션이 없으면 알릴 상대가 없다
        guard.note_control_reach(DesktopControlReach::ElevatedWindowInFront);
        assert_eq!(notices(&written), []);

        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false });
        guard.note_control_reach(DesktopControlReach::ElevatedWindowInFront);
        guard.note_control_reach(DesktopControlReach::ElevatedWindowInFront);
        guard.note_control_reach(DesktopControlReach::SecureDesktop);
        guard.note_control_reach(DesktopControlReach::Reachable);
        guard.note_control_reach(DesktopControlReach::Reachable);
        // NoDisplay 는 이 백엔드에 디스플레이가 없어서 세션 시작이 보낸 것이다
        assert_eq!(notices(&written), [NoDisplay, ElevatedWindow, SecureDesktop, ControlRestored]);

        // 새 세션의 뷰어는 앞 세션이 들은 것을 모른다 — 같은 상태를 다시 알린다
        guard.note_control_reach(DesktopControlReach::SecureDesktop);
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::View, unattended: false });
        guard.note_control_reach(DesktopControlReach::SecureDesktop);
        assert_eq!(notices(&written)[4..], [SecureDesktop, NoDisplay, SecureDesktop]);
    }

    #[test]
    fn control_reach_is_probed_once_per_interval_and_only_during_a_session() {
        let interval = Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);
        let (mut guard, written) = guard_without_a_desktop_backend();
        assert_eq!(guard.desktop_probe_due_at(), None);
        guard.probe_desktop_if_due(Instant::now() + interval * 10);
        assert_eq!(guard.desktop_probe_due_at(), None);

        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: false });
        let first_due = guard.desktop_probe_due_at().expect("a session schedules a probe");
        assert!(first_due > Instant::now(), "the first probe is one interval after the session start");
        // 때가 되기 전에는 재지 않는다 — 입력이 올 때마다 불려도 기한이 밀리지 않는다
        guard.probe_desktop_if_due(first_due - Duration::from_millis(1));
        assert_eq!(guard.desktop_probe_due_at(), Some(first_due));
        guard.probe_desktop_if_due(first_due);
        assert_eq!(guard.desktop_probe_due_at(), Some(first_due + interval));
        // 이 백엔드는 잴 수단이 없어 "닿는다"고 답한다 — 보낸 알림이 없다(NoDisplay 는 세션 시작의 것)
        assert_eq!(notices(&written), [RemoteHostNoticeKind::NoDisplay]);

        guard.end_session(SessionEndTrigger::NetLinkLost);
        assert_eq!(guard.desktop_probe_due_at(), None);
    }
}

/// Windows 백엔드로 도는 세션. 넣을 입력은 기록으로만 간다 — 실제 키보드 · 마우스를 건드리지 않는다.
/// **세션은 전부 유인(unattended: false)으로 두고 `LockOnEnd` · `LockDesktop` 을 보내지 않는다**: 테스트 백엔드(`recording_inputs`)는
/// `LockWorkStation` 을 부르지 않지만, 그 가드가 깨지면 이 PC 가 실제로 잠긴다.
#[cfg(all(test, windows))]
mod windows_backend_tests {
    use super::*;
    use crate::desktop_backend::WindowsDesktop;
    use crate::inject_windows::WindowsInjectedInput;
    use crate::test_support::{memory_net_writer, written_net_frames, WrittenNetFrame};
    use gpv_remote_core::redacted::Redacted;
    use gpv_remote_core::wire::INPUT_EVENTS_PER_BATCH_MAX;
    use std::sync::{Arc, Mutex};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    };

    type RecordedWindowsInputs = Arc<Mutex<Vec<WindowsInjectedInput>>>;

    fn windows_guard() -> (SessionGuard, RecordedWindowsInputs, Arc<Mutex<Vec<u8>>>) {
        let recorded = RecordedWindowsInputs::default();
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let backend = DesktopBackend::Windows(WindowsDesktop::recording_inputs(Arc::clone(&recorded)));
        (SessionGuard::new(backend, capture, None, net), recorded, written)
    }

    fn attended_session(permission: RemotePermission) -> NetToAgentMessage {
        NetToAgentMessage::SessionStart { label: "M1b automated test".into(), permission, unattended: false }
    }

    fn inject(events: Vec<RemoteInputEvent>) -> NetToAgentMessage {
        NetToAgentMessage::Inject { events: Redacted::new(events) }
    }

    fn key_down(code: &str) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down: true, repeat: false }
    }

    fn key(scancode: u16, flags: u32) -> WindowsInjectedInput {
        WindowsInjectedInput::Key { scancode, flags }
    }

    fn button(flags: u32) -> WindowsInjectedInput {
        WindowsInjectedInput::Mouse { dx: 0, dy: 0, mouse_data: 0, flags }
    }

    fn recorded_inputs(recorded: &RecordedWindowsInputs) -> Vec<WindowsInjectedInput> {
        recorded.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[test]
    fn every_way_a_session_ends_lifts_the_held_keys_and_buttons_on_windows() {
        let triggers = [
            (SessionEndTrigger::NetRequested(RemoteSessionEndReason::ViewerLeft), RemoteSessionEndReason::ViewerLeft),
            (SessionEndTrigger::NetLinkLost, RemoteSessionEndReason::ConnectionLost),
            (SessionEndTrigger::TerminationSignal, RemoteSessionEndReason::HostShutdown),
            (SessionEndTrigger::Panic, RemoteSessionEndReason::Unknown),
        ];
        for (trigger, expected_reason) in triggers {
            let (mut guard, recorded, written) = windows_guard();
            guard.on_net_message(attended_session(RemotePermission::Control));
            guard.on_net_message(inject(vec![
                key_down("ControlRight"),
                key_down("ShiftLeft"),
                key_down("KeyA"),
                RemoteInputEvent::Key { code: "KeyA".into(), down: false, repeat: false },
                RemoteInputEvent::Button { n: 2, down: true },
                RemoteInputEvent::Button { n: 0, down: true },
            ]));
            // 오른쪽 Ctrl 은 가상 키로 넣는다(inject_windows.rs — 한국어 배열의 한자 키 회피)
            let right_control = |up| WindowsInjectedInput::VirtualKey { virtual_key: 0xa3, scancode: 0x1d, extended: true, up };
            let pressed = [
                right_control(false),
                key(0x2a, KEYEVENTF_SCANCODE),
                key(0x1e, KEYEVENTF_SCANCODE),
                key(0x1e, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
                button(MOUSEEVENTF_RIGHTDOWN),
                button(MOUSEEVENTF_LEFTDOWN),
            ];
            assert_eq!(recorded_inputs(&recorded), pressed, "{trigger:?}");

            guard.end_session(trigger);
            assert_eq!(
                recorded_inputs(&recorded)[pressed.len()..],
                [
                    // 나중에 눌린 것부터, 버튼 먼저. 이미 뗀 A 는 다시 떼지 않는다
                    button(MOUSEEVENTF_LEFTUP),
                    button(MOUSEEVENTF_RIGHTUP),
                    key(0x2a, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP),
                    right_control(true),
                ],
                "{trigger:?}"
            );
            assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: expected_reason })), "{trigger:?}");

            // 계기가 겹쳐도 한 번만 뗀다
            guard.end_session(SessionEndTrigger::NetLinkLost);
            assert_eq!(recorded_inputs(&recorded).len(), pressed.len() + 4, "{trigger:?}");
        }
    }

    #[test]
    fn release_all_lifts_them_at_once_and_leaves_nothing_for_the_session_end() {
        let (mut guard, recorded, _written) = windows_guard();
        guard.on_net_message(attended_session(RemotePermission::Control));
        guard.on_net_message(inject(vec![key_down("AltLeft"), RemoteInputEvent::Button { n: 1, down: true }]));
        guard.on_net_message(NetToAgentMessage::ReleaseAll);
        assert_eq!(
            recorded_inputs(&recorded),
            [key(0x38, KEYEVENTF_SCANCODE), button(MOUSEEVENTF_MIDDLEDOWN), button(MOUSEEVENTF_MIDDLEUP), key(0x38, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)]
        );
        // 뷰어 창이 다시 포커스를 잃어 또 보내도, 세션이 끝나도 더 뗄 것이 없다
        guard.on_net_message(NetToAgentMessage::ReleaseAll);
        guard.on_net_message(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        assert_eq!(recorded_inputs(&recorded).len(), 4);
    }

    #[test]
    fn only_revalidated_input_of_a_control_session_reaches_the_windows_backend() {
        let (mut guard, recorded, _written) = windows_guard();
        // 세션 밖 · 보기 전용 세션
        guard.on_net_message(inject(vec![key_down("KeyA")]));
        guard.on_net_message(attended_session(RemotePermission::View));
        guard.on_net_message(inject(vec![key_down("KeyB"), RemoteInputEvent::Button { n: 0, down: true }]));
        guard.on_net_message(NetToAgentMessage::SessionEnd { reason: RemoteSessionEndReason::ViewerLeft });
        assert_eq!(recorded_inputs(&recorded), []);

        guard.on_net_message(attended_session(RemotePermission::Control));
        // net 이 걸렀어야 하는 것들 — 도우미가 한 번 더 건다(§7.6)
        guard.on_net_message(inject(vec![key_down("NotAKey"), RemoteInputEvent::Button { n: 5, down: true }, RemoteInputEvent::Unknown]));
        assert_eq!(recorded_inputs(&recorded), []);
        // 묶음 상한을 넘긴 꼬리는 버린다
        guard.on_net_message(inject(vec![RemoteInputEvent::Wheel { dx: 0, dy: 120 }; INPUT_EVENTS_PER_BATCH_MAX + 10]));
        assert_eq!(recorded_inputs(&recorded).len(), INPUT_EVENTS_PER_BATCH_MAX);
        // 화면을 잡기 전의 이동은 기준 디스플레이가 없어 넣지 않는다
        guard.on_net_message(inject(vec![RemoteInputEvent::Move { x: 100, y: 100 }]));
        assert_eq!(recorded_inputs(&recorded).len(), INPUT_EVENTS_PER_BATCH_MAX);
        guard.end_session(SessionEndTrigger::NetLinkLost);
    }
}

#[cfg(test)]
mod encoder_candidate_tests {
    use super::*;
    use crate::capture_supervisor::CaptureChildSpec;

    fn spec(encoder_name: &'static str) -> CaptureChildSpec {
        CaptureChildSpec {
            encoder_name,
            args: Vec::new(),
            #[cfg(target_os = "linux")]
            source_fd: None,
        }
    }

    fn names(result: Result<(Vec<CaptureChildSpec>, bool), RemoteHostNotice>) -> Result<(Vec<&'static str>, bool), RemoteHostNotice> {
        result.map(|(specs, left_out)| (specs.iter().map(|spec| spec.encoder_name).collect(), left_out))
    }

    #[test]
    fn the_openh264_candidate_is_kept_only_while_the_library_is_usable() {
        let missing = || Err("the library is not there".to_string());
        // 쓸 수 있으면 그대로
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("h264_mf"), spec("openh264")], Ok(()))), Ok((vec!["h264_mf", "openh264"], false)));
        // Windows: 두 MFT 가 남고, 뺐다는 것을 기억한다(그것까지 실패하면 세션을 두고 사유를 알린다) — 소프트웨어 MFT 는 빼지 않는다
        let windows = || vec![spec("h264_mf"), spec("openh264"), spec("h264_mf_sw")];
        assert_eq!(names(encoder_candidates_for_this_host(windows(), missing())), Ok((vec!["h264_mf", "h264_mf_sw"], true)));
        assert_eq!(names(encoder_candidates_for_this_host(windows(), Ok(()))), Ok((vec!["h264_mf", "openh264", "h264_mf_sw"], false)));
        // 소프트웨어 MFT 하나만 남아도 안내는 띄우지 않는다
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("openh264"), spec("h264_mf_sw")], missing())), Ok((vec!["h264_mf_sw"], true)));
        // macOS: VideoToolbox 는 OS 에 들어 있어 빼지 않는다(로그인 창의 권한 있는 프로세스에서도)
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("h264_videotoolbox"), spec("openh264")], missing())), Ok((vec!["h264_videotoolbox"], true)));
        // Linux · 가짜: 후보가 사라진다 — 디스플레이가 없는 것이 아니라 인코더가 없는 것이다
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("openh264")], missing())), Err(openh264_missing_notice()));
        assert_eq!(openh264_missing_notice(), RemoteHostNotice { kind: RemoteHostNoticeKind::CaptureToolMissing, detail: Some("openh264".into()) });
        // gsc 후보가 있으면 OpenH264 가 없어도 코덱 안내를 띄우지 않는다(gsc 를 풀 수 있는 뷰어다)
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("gsc"), spec("openh264")], missing())), Ok((vec!["gsc"], false)));
        assert_eq!(names(encoder_candidates_for_this_host(vec![spec("gsc"), spec("h264_mf"), spec("openh264"), spec("h264_mf_sw")], missing())), Ok((vec!["gsc", "h264_mf", "h264_mf_sw"], false)));
        // 처음부터 없으면 디스플레이가 없는 것이다(라이브러리와 상관없이)
        for openh264 in [Ok(()), missing()] {
            assert_eq!(names(encoder_candidates_for_this_host(Vec::new(), openh264)), Err(RemoteHostNotice { kind: RemoteHostNoticeKind::NoDisplay, detail: None }));
        }
    }

    /// [동영상 모드](`screen_codec_last`): gsc 는 H.264 후보들 뒤의 마지막 후보다 — H.264 를 쓸 수 있으면 그것이 먼저고, 못 쓰는 호스트에서도
    /// gsc 가 남아 화면이 이어진다(코덱 안내로 화면을 잃지 않는다). 화면 코덱을 알리지 않은 뷰어(둘 다 false)에게는 예전 그대로 H.264 뿐이다.
    #[test]
    fn video_mode_keeps_the_screen_codec_as_the_last_candidate() {
        let missing = || Err("the library is not there".to_string());
        assert_eq!(ScreenCodecCandidate::of_capture_start(false, true), ScreenCodecCandidate::Last);
        assert_eq!(ScreenCodecCandidate::of_capture_start(true, false), ScreenCodecCandidate::First);
        assert_eq!(ScreenCodecCandidate::of_capture_start(true, true), ScreenCodecCandidate::First);
        assert_eq!(ScreenCodecCandidate::of_capture_start(false, false), ScreenCodecCandidate::Absent);

        // Windows 의 꼴: H.264 후보끼리의 순서(하드웨어 MFT → OpenH264 → 소프트웨어 MFT)는 그대로, gsc 만 맨 뒤로
        let windows = || vec![spec("gsc"), spec("h264_mf"), spec("openh264"), spec("h264_mf_sw")];
        let last = ScreenCodecCandidate::Last.place(windows());
        assert_eq!(last.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>(), ["h264_mf", "openh264", "h264_mf_sw", "gsc"]);
        assert_eq!(names(encoder_candidates_for_this_host(last, missing())), Ok((vec!["h264_mf", "h264_mf_sw", "gsc"], false)));
        assert_eq!(names(encoder_candidates_for_this_host(ScreenCodecCandidate::First.place(windows()), Ok(()))), Ok((vec!["gsc", "h264_mf", "openh264", "h264_mf_sw"], false)));

        // 가짜 백엔드(Linux 와 같은 꼴 — H.264 후보는 OpenH264 하나)가 실제로 내는 후보로: Cisco 가 없으면 gsc 하나가 남는다
        #[cfg(feature = "fake-agent")]
        {
            use crate::desktop_backend::FakeDesktop;
            use crate::test_support::TempFakeInputLog;
            let input_log = TempFakeInputLog::new("video-mode-last");
            let mut backend = DesktopBackend::Fake(FakeDesktop::open(&input_log.0).unwrap());
            let box_ = ViewerCaptureBox { max_width: 3840, max_height: 2160 };
            let main = |backend: &mut DesktopBackend, place: ScreenCodecCandidate| place.place(backend.capture_child_specs(0, 0, box_, place != ScreenCodecCandidate::Absent));
            assert_eq!(names(encoder_candidates_for_this_host(main(&mut backend, ScreenCodecCandidate::Last), Ok(()))), Ok((vec!["openh264", "gsc"], false)));
            assert_eq!(names(encoder_candidates_for_this_host(main(&mut backend, ScreenCodecCandidate::Last), missing())), Ok((vec!["gsc"], false)));
            // 알리지 않은 뷰어: 예전 그대로 — Cisco 가 없으면 코덱 안내다
            assert_eq!(names(encoder_candidates_for_this_host(main(&mut backend, ScreenCodecCandidate::Absent), missing())), Err(openh264_missing_notice()));
            // 보조 화면도 같은 규칙
            let DesktopBackend::Fake(fake) = &mut backend else { unreachable!() };
            fake.display_count = 2;
            let view = ScreenCodecCandidate::Last.place(backend.view_capture_child_specs(1, 0, box_, true));
            let view_names = view_encoder_candidates(view, missing()).map(|specs| specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>());
            assert_eq!(view_names, Ok(vec!["gsc"]));
        }
    }

    /// 보조 화면이 OpenH264 가 없어 못 뜨면 주 창에도 코덱 안내가 간다 — 주 화면이 gsc 로 나오는 세션에서는 그 밖에 알 길이 없다.
    #[test]
    fn an_extra_view_without_an_h264_encoder_tells_the_main_window_why() {
        let missing = || Err("the library is not there".to_string());
        let names = |result: Result<Vec<CaptureChildSpec>, Option<RemoteHostNotice>>| result.map(|specs| specs.iter().map(|spec| spec.encoder_name).collect::<Vec<_>>());
        assert_eq!(names(view_encoder_candidates(vec![spec("openh264")], missing())), Err(Some(openh264_missing_notice())));
        assert_eq!(names(view_encoder_candidates(vec![spec("openh264")], Ok(()))), Ok(vec!["openh264"]));
        assert_eq!(names(view_encoder_candidates(vec![spec("h264_mf"), spec("openh264")], missing())), Ok(vec!["h264_mf"]));
        // 보조 화면도 gsc 로 받는 뷰어면 OpenH264 가 없어도 gsc 로 뜬다
        assert_eq!(names(view_encoder_candidates(vec![spec("gsc"), spec("openh264")], missing())), Ok(vec!["gsc"]));
        // 잡을 모니터가 없는 것은 그 창만의 일이다
        assert_eq!(names(view_encoder_candidates(Vec::new(), missing())), Err(None));
    }
}
