//! 세션 상태와 종료 정리(설계서 §11.1). 눌린 키 장부 · 세션 표시 · "무인이면 끝날 때 잠근다"를 net 이 아니라
//! 도우미가 갖는다 — net 은 인터넷 바이트를 파싱하는, 가장 죽기 쉬운 프로세스라서 net 이 죽은 뒤에도 수식키가
//! 풀리고 호스트가 잠겨야 한다.
//!
//! 주 스레드만 이 타입을 만진다. 정리를 부르는 계기(net 의 `SessionEnd` · 링크 끊김 · 종료 신호 · 패닉 · 캡쳐 포기)가
//! 전부 주 루프의 이벤트로 들어오므로 정리는 한 번에 하나만 돈다.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpv_remote_core::local_frame::{AgentToNetMessage, NetToAgentMessage};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::pressed_keys::PressedKeyLedger;
use gpv_remote_core::wire::{retain_injectable_input_events, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteSessionEndReason};

use crate::capture_supervisor::{CaptureRequest, CaptureSupervisor};
use crate::control_reach::{ControlReachNotices, DesktopControlReach, CONTROL_REACH_PROBE_INTERVAL_MS};
use crate::desktop_backend::{DesktopBackend, DisplayChange, ViewerCaptureBox};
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
    /// 이 PC 앞의 사람이 세션 배너의 [끊기]를 눌렀다(§5.4).
    HostDisconnectedAtBanner,
    /// 세션 배너를 올리지 못했거나, 숨겨지고 가려진 것을 되돌리지 못했다(§5.4 배너 감시) — 표시 없이 세션을 이어가지 않는다.
    BannerLost,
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
            Self::HostDisconnectedAtBanner => RemoteSessionEndReason::HostStopped,
            Self::BannerLost => RemoteSessionEndReason::BannerLost,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionTeardownStep {
    ReleaseHeldInputs,
    StopCapture,
    LowerBanner,
    LockDesktop,
    ConfirmDesktopLocked,
}

/// §11.1 의 정리 순서. 캡쳐가 멎은 뒤에 표시를 내린다(표시 없이 화면이 나가는 순간이 없게). 유인 세션은 잠그지
/// 않는다 — 사람이 앞에 앉아 쓰고 있는 PC 다.
pub(crate) fn session_teardown_steps(unattended: bool) -> &'static [SessionTeardownStep] {
    use SessionTeardownStep::{ConfirmDesktopLocked, LockDesktop, LowerBanner, ReleaseHeldInputs, StopCapture};
    const UNATTENDED: &[SessionTeardownStep] = &[ReleaseHeldInputs, StopCapture, LowerBanner, LockDesktop, ConfirmDesktopLocked];
    const STEPS_BEFORE_LOCKING: usize = 3;
    if unattended {
        UNATTENDED
    } else {
        &UNATTENDED[..STEPS_BEFORE_LOCKING]
    }
}

struct ActiveSession {
    permission: RemotePermission,
    unattended: bool,
    pressed: PressedKeyLedger,
    /// 돌고 있는 캡쳐(`CaptureStop` 이 비운다). 요청 번호는 감독 루프의 포기 통보가 옛 것인지 가르고, 단 · 상자는 모니터 구성이
    /// 바뀌어 도우미가 스스로 다시 띄울 때(§11.3) 그대로 쓴다.
    capture: Option<SessionCapture>,
    /// 입력이 닿지 않는 상태(승격 창 · 보안 화면)를 뷰어에 어디까지 알렸는가(§7.5).
    control_reach: ControlReachNotices,
    /// 다음에 데스크톱을 잴 때: 세션 배너 감시(§5.4)와 입력 도달 여부(§7.5)가 같은 1초 틱을 쓴다.
    next_desktop_probe: Instant,
}

#[derive(Debug, Clone, Copy)]
struct SessionCapture {
    request_id: u64,
    rung: u8,
    viewer_box: ViewerCaptureBox,
}

pub(crate) struct SessionGuard {
    backend: DesktopBackend,
    capture: CaptureSupervisor,
    capture_tool: Option<PathBuf>,
    net: NetFrameWriter,
    active: Option<ActiveSession>,
}

impl SessionGuard {
    pub(crate) fn new(backend: DesktopBackend, capture: CaptureSupervisor, capture_tool: Option<PathBuf>, net: NetFrameWriter) -> Self {
        Self { backend, capture, capture_tool, net, active: None }
    }

    pub(crate) fn on_net_message(&mut self, message: NetToAgentMessage) {
        match message {
            NetToAgentMessage::SessionStart { label, permission, unattended } => self.start_session(&label, permission, unattended),
            NetToAgentMessage::CaptureStart { display_id, rung, max_width, max_height } => self.start_capture(display_id, rung, ViewerCaptureBox { max_width, max_height }),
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
        }
    }

    fn start_session(&mut self, label: &str, permission: RemotePermission, unattended: bool) {
        // 옛 세션을 덮어쓰지 않고 정리한다 — 덮어쓰면 옛 세션의 눌린 키와 "무인이면 잠금"이 같이 사라진다.
        self.end_session(SessionEndTrigger::ReplacedByNewSession);
        self.backend.raise_session_banner(&sanitize_peer_text(label, PEER_TEXT_MAX_CHARS), permission, unattended);
        self.active = Some(ActiveSession {
            permission,
            unattended,
            pressed: PressedKeyLedger::new(),
            capture: None,
            control_reach: ControlReachNotices::new(),
            next_desktop_probe: Instant::now() + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS),
        });
        // 표시 없이 가는 세션은 없다(T7) — 배너가 올라가지 않았으면 디스플레이를 알리고 화면을 잡기 전에 여기서 끝낸다.
        if self.backend.session_banner_is_lost() {
            self.end_session(SessionEndTrigger::BannerLost);
            return;
        }
        // 캡쳐가 뜨기 전에 — 화면 보호기 위에서는 첫 실행이 바로 끝난다.
        self.backend.keep_screen_awake();
        let displays = self.backend.displays();
        let no_display = displays.is_empty();
        self.net.send_message(&AgentToNetMessage::Displays { displays, capture_display_id: None });
        if no_display {
            self.send_notice(RemoteHostNoticeKind::NoDisplay);
        }
    }

    fn start_capture(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) {
        match self.capture_request_for_session(display_id, rung, viewer_box) {
            Ok(request) => {
                let request_id = self.capture.start(request);
                if let Some(session) = &mut self.active {
                    session.capture = Some(SessionCapture { request_id, rung, viewer_box });
                }
            }
            Err(notice) => {
                if let Some(kind) = notice {
                    self.send_notice(kind);
                }
                // 뜨지 않은 캡쳐도 끝을 알린다 — net 이 오지 않을 프레임을 기다리지 않게.
                self.net.send_message(&AgentToNetMessage::CaptureExited { code: None });
            }
        }
    }

    /// Err = 캡쳐를 띄우지 않는 이유(뷰어에 알릴 것이 있으면 Some).
    fn capture_request_for_session(&mut self, display_id: u32, rung: u8, viewer_box: ViewerCaptureBox) -> Result<CaptureRequest, Option<RemoteHostNoticeKind>> {
        if self.active.is_none() {
            // 세션(= 세션 표시) 없이는 화면을 잡지 않는다.
            agent_log!("CaptureStart without a session was refused");
            return Err(None);
        }
        let candidates = self.backend.capture_child_specs(display_id, rung, viewer_box);
        if candidates.is_empty() {
            return Err(Some(RemoteHostNoticeKind::NoDisplay));
        }
        let tool = self.capture_tool.clone().ok_or(Some(RemoteHostNoticeKind::CaptureToolMissing))?;
        Ok(CaptureRequest { tool, candidates })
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
        let (events, dropped) = retain_injectable_input_events(events);
        if dropped > 0 {
            agent_log!("{dropped} input events that cannot be injected were dropped");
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

    /// 세션 동안 `CONTROL_REACH_PROBE_INTERVAL_MS` 에 한 번: 세션 배너가 제자리에 보이는지 보고(안 되돌려지면 세션을 끊는다),
    /// 입력이 닿는지 재서 달라졌으면 뷰어에 알린다. 창 스레드가 아니라 주 스레드가 재므로 배너의 창 스레드가 죽어도 잡힌다.
    pub(crate) fn probe_desktop_if_due(&mut self, now: Instant) {
        let Some(session) = &mut self.active else { return };
        if now < session.next_desktop_probe {
            return;
        }
        session.next_desktop_probe = now + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);
        if self.backend.session_banner_is_lost() {
            self.end_session(SessionEndTrigger::BannerLost);
            return;
        }
        self.backend.keep_screen_awake();
        if let Some(change) = self.backend.display_change() {
            self.follow_display_change(change);
        }
        let observed = self.backend.control_reach();
        self.note_control_reach(observed);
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
        // 멈춰 있는 캡쳐는 net 이 다음 `CaptureStart` 에 새 번호를 실어 띄운다
        let (Some(display_id), Some(running)) = (change.capture.restart_display_id(), self.active.as_ref().and_then(|session| session.capture)) else { return };
        self.start_capture(display_id, running.rung, running.viewer_box);
    }

    fn note_control_reach(&mut self, observed: DesktopControlReach) {
        let Some(session) = &mut self.active else { return };
        if let Some(kind) = session.control_reach.observe(observed, session.permission) {
            self.send_notice(kind);
        }
    }

    pub(crate) fn on_capture_gave_up(&mut self, request_id: u64) {
        if self.active.as_ref().is_some_and(|session| session.capture.is_some_and(|capture| capture.request_id == request_id)) {
            self.end_session(SessionEndTrigger::CaptureGaveUp);
        }
    }

    /// 세션 종료 정리. 세션이 없으면 아무 일도 하지 않는다.
    pub(crate) fn end_session(&mut self, trigger: SessionEndTrigger) {
        // 꺼내는 것이 "한 번만"을 만든다 — 계기가 겹쳐도(SessionEnd 직후의 stdin EOF 등) 둘째부터는 할 일이 없다.
        let Some(mut session) = self.active.take() else { return };
        let reason = trigger.session_end_reason();
        let mut locked = false;
        for step in session_teardown_steps(session.unattended).iter().copied() {
            // 한 단계가 패닉해도 다음 단계로 간다 — 배너 코드의 버그가 잠금을 건너뛰게 두지 않는다.
            let ran = catch_unwind(AssertUnwindSafe(|| match step {
                SessionTeardownStep::ReleaseHeldInputs => self.backend.release_inputs(&session.pressed.release_all()),
                SessionTeardownStep::StopCapture => self.capture.stop_and_wait(),
                SessionTeardownStep::LowerBanner => self.backend.lower_session_banner(reason),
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

#[cfg(all(test, feature = "fake-agent"))]
mod tests {
    use super::*;
    use crate::desktop_backend::FakeDesktop;
    use crate::test_support::{memory_net_writer, written_net_frames, TempFakeInputLog, WrittenNetFrame};
    use gpv_remote_core::redacted::Redacted;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn fake_guard(input_log: &TempFakeInputLog, capture_tool: Option<PathBuf>) -> (SessionGuard, Arc<Mutex<Vec<u8>>>) {
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        (SessionGuard::new(DesktopBackend::Fake(FakeDesktop::open(&input_log.0).unwrap()), capture, capture_tool, net), written)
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
        use SessionTeardownStep::{ConfirmDesktopLocked, LockDesktop, LowerBanner, ReleaseHeldInputs, StopCapture};
        assert_eq!(session_teardown_steps(true), [ReleaseHeldInputs, StopCapture, LowerBanner, LockDesktop, ConfirmDesktopLocked]);
        assert_eq!(session_teardown_steps(false), [ReleaseHeldInputs, StopCapture, LowerBanner]);
    }

    #[test]
    fn every_trigger_runs_the_same_teardown_exactly_once() {
        let triggers = [
            (SessionEndTrigger::NetRequested(RemoteSessionEndReason::ViewerLeft), "viewerLeft"),
            (SessionEndTrigger::NetLinkLost, "connectionLost"),
            (SessionEndTrigger::TerminationSignal, "hostShutdown"),
            (SessionEndTrigger::Panic, "unknown"),
            // 배너의 [끊기]는 "이 PC 에서 끊음"이다 — net 이 뷰어에 그 사유의 Bye 를 보낸다
            (SessionEndTrigger::HostDisconnectedAtBanner, "hostStopped"),
            (SessionEndTrigger::BannerLost, "bannerLost"),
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
        // 없는 도구라 캡쳐는 뜨지 않지만 요청 번호는 세션에 남는다
        let missing_tool = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-tool");
        let (mut guard, written) = fake_guard(&input_log, Some(missing_tool));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160 });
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
        let missing_tool = std::env::temp_dir().join("gpv-remote-agent-test-no-such-capture-tool");
        let (mut guard, written) = fake_guard(&input_log, Some(missing_tool));
        guard.on_net_message(session_start(RemotePermission::View, false));
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 3, rung: 2, max_width: 1280, max_height: 720 });
        let one_display = vec![RemoteDisplay { id: 0, width: 1920, height: 1080, primary: true }];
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
                    // 캡쳐 감독의 captureToolMissing 은 제 스레드에서 아무 때나 끼어든다 — 이 경로가 내는 두 종류만 본다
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

    fn lose_the_session_banner(guard: &mut SessionGuard) {
        let DesktopBackend::Fake(fake) = &mut guard.backend else { panic!("these tests run on the fake backend") };
        fake.session_banner_lost = true;
    }

    #[test]
    fn a_session_whose_banner_cannot_be_kept_is_ended_at_the_next_probe() {
        let input_log = TempFakeInputLog::new("banner-lost");
        let (mut guard, written) = fake_guard(&input_log, None);
        guard.on_net_message(session_start(RemotePermission::Control, false));
        guard.on_net_message(inject(vec![key_down("ControlLeft")]));
        let due = guard.desktop_probe_due_at().expect("a session schedules a probe");
        // 배너가 제자리에 있는 동안의 감시는 세션을 건드리지 않는다
        guard.probe_desktop_if_due(due);
        assert_eq!(markers(&input_log), ["sessionStart"]);

        lose_the_session_banner(&mut guard);
        // 때가 되기 전에는 재지 않는다
        guard.probe_desktop_if_due(due);
        assert_eq!(markers(&input_log), ["sessionStart"]);
        guard.probe_desktop_if_due(due + Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS));
        assert_eq!(
            input_log.lines()[2..],
            [
                // 평소와 같은 정리다 — 눌린 키부터 뗀다
                json!({ "marker": "releaseAll", "released": [{ "t": "key", "code": "ControlLeft", "down": false, "repeat": false }] }),
                json!({ "marker": "sessionEnd", "reason": "bannerLost" }),
            ]
        );
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::BannerLost })));
        assert_eq!(guard.desktop_probe_due_at(), None);
    }

    #[test]
    fn a_session_whose_banner_does_not_come_up_ends_before_any_display_is_offered() {
        let input_log = TempFakeInputLog::new("banner-never-up");
        let (mut guard, written) = fake_guard(&input_log, None);
        lose_the_session_banner(&mut guard);
        guard.on_net_message(session_start(RemotePermission::View, false));
        // Displays 가 나가지 않았다 — net 은 HelloAck 를 보내기 전에 세션의 끝을 듣는다
        assert_eq!(written_net_frames(&written), [WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::BannerLost })]);
        // 세션이 없으니 화면도 잡지 않는다
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0, max_width: 3840, max_height: 2160 });
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::CaptureExited { code: None })));
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd"]);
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
/// **세션은 전부 유인(unattended: false)으로 둔다**: 무인 세션의 정리는 데스크톱을 잠근다(잠금이 구현되면 이 PC 가 실제로 잠긴다).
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

    /// 실제 창을 띄운다 — 주 모니터 위쪽 가운데에 약 3초, 상대 이름은 "M1b 자동 시험":
    /// `cargo test -p gpv-remote-agent -- --ignored --nocapture the_real_session_banner`
    /// 입력은 기록으로만 가고(실제 키보드 · 마우스를 건드리지 않는다) 세션은 유인이다. 배너를 흔드는 것(숨기기 · 옮기기 · 항상 위
    /// 풀기)과 클릭은 전부 이 테스트 프로세스의 자기 창에 하는 호출 · 메시지다.
    #[test]
    #[ignore = "shows a real window"]
    fn the_real_session_banner_stays_in_view_without_taking_focus_and_its_button_ends_the_session() {
        use crate::{run_agent_event_loop, session_banner_disconnect_poster, AgentLoopEvent, NetInputBacklog, NetLinkClose, AGENT_EXIT_OK, AGENT_SESSION_BANNER_WINDOW_CLASS};
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetClassNameW, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect, IsWindow, IsWindowVisible, PostMessageW, SetWindowPos, ShowWindow, GWL_EXSTYLE,
            HWND_NOTOPMOST, SM_CXSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, WM_CLOSE, WM_LBUTTONUP, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        };
        const BANNER_STAYS_UP_FOR: Duration = Duration::from_secs(3);
        let probe_interval = Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);

        crate::displays_windows::declare_per_monitor_dpi_awareness();
        // 잠긴 PC 에서는 잠금 화면이 화면 전체를 덮는다 — 배너가 보일 수 없으니 잴 것이 없다
        let banner_spot = gpv_remote_core::pointer::DesktopPixelRect { left: unsafe { GetSystemMetrics(SM_CXSCREEN) } / 2 - 1, top: 0, width: 2, height: 40 };
        let at_banner_spot = crate::banner_windows::window_class_at_center_of(banner_spot);
        assert_ne!(at_banner_spot, "LockScreenBackstopFrame", "this desktop is locked: the lock screen covers the banner — unlock it and run this again");
        println!("  window class at the banner spot before the banner: {at_banner_spot:?}");
        let foreground_before = unsafe { GetForegroundWindow() };
        let (events, incoming) = std::sync::mpsc::channel();
        let recorded = RecordedWindowsInputs::default();
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        // [끊기]가 주 루프에 닿는 길은 출하 경로의 것 그대로다
        let backlog = Arc::new(NetInputBacklog::default());
        let on_banner_disconnect_clicked = Arc::new(session_banner_disconnect_poster(events.clone(), Arc::clone(&backlog)));
        let backend = DesktopBackend::Windows(WindowsDesktop::recording_inputs_and_showing_the_banner(Arc::clone(&recorded), on_banner_disconnect_clicked));
        let mut guard = SessionGuard::new(backend, capture, None, net);

        let started = Instant::now();
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "M1b 자동 시험".into(), permission: RemotePermission::Control, unattended: false });
        let raised_in = started.elapsed();
        assert!(guard.active.is_some(), "the session ended at its start — the banner did not come up: {:?}", written_net_frames(&written));
        let (window, layout) = {
            let DesktopBackend::Windows(desktop) = &guard.backend else { unreachable!() };
            let banner = desktop.session_banner().expect("the session has no banner");
            (banner.window_handle(), banner.layout)
        };
        let banner_in_view = |guard: &SessionGuard| {
            let DesktopBackend::Windows(desktop) = &guard.backend else { unreachable!() };
            desktop.session_banner().is_some_and(|banner| banner.is_in_view())
        };

        // 떴는가 · 항상 위인가 · 활성화되지 않는 도구 창인가 · 주 모니터 위쪽 가운데인가
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { GetWindowRect(window, &mut rect) };
        let primary_width = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        println!("  banner raised in {raised_in:?}: {}x{} px at ({}, {}) on a {primary_width} px wide primary display", rect.right - rect.left, rect.bottom - rect.top, rect.left, rect.top);
        assert_ne!(unsafe { IsWindowVisible(window) }, 0, "the banner window is not visible");
        let always_on_top_and_never_active = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        assert_eq!(unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32 & always_on_top_and_never_active, always_on_top_and_never_active);
        assert!(rect.top == 0 && rect.bottom > 0 && rect.right - rect.left <= primary_width, "{}..{} x {}..{}", rect.left, rect.right, rect.top, rect.bottom);
        assert!((rect.left + rect.right - primary_width).abs() <= 1, "the banner is not centered: {}..{} of {primary_width}", rect.left, rect.right);
        assert!(banner_in_view(&guard), "the banner is covered or out of place right after it came up");
        let mut class_name = [0u16; 64];
        let class_name_len = unsafe { GetClassNameW(window, class_name.as_mut_ptr(), class_name.len() as i32) } as usize;
        assert_eq!(String::from_utf16_lossy(&class_name[..class_name_len]), AGENT_SESSION_BANNER_WINDOW_CLASS);
        // 포커스를 가져가지 않았다(이 수십 ms 사이에 사용자가 창을 바꿨다면 여기서 헛되이 빨개진다 — 다시 돌린다)
        assert!(unsafe { GetForegroundWindow() } == foreground_before, "the foreground window changed while the banner came up");

        // Shift 를 누른 채로 둔다(기록으로만) — [끊기] 뒤의 정리가 떼는지 본다
        guard.on_net_message(inject(vec![key_down("ShiftLeft")]));

        // 감시의 시계는 손으로 민다(실제로는 주 루프가 1초마다 부른다)
        let mut probe_clock = Instant::now();
        let mut probe_once = |guard: &mut SessionGuard| {
            probe_clock += probe_interval;
            guard.probe_desktop_if_due(probe_clock);
        };
        // 제어 권한의 상대가 같은 권한으로 할 수 있는 세 가지 — 감시 한 번이 되돌려 놓는다
        let tamperings: [(&str, &dyn Fn()); 3] = [
            ("hidden", &|| unsafe {
                ShowWindow(window, SW_HIDE);
            }),
            ("moved away", &|| unsafe {
                SetWindowPos(window, std::ptr::null_mut(), rect.left + 300, 200, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }),
            ("taken out of the always-on-top band", &|| unsafe {
                SetWindowPos(window, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }),
        ];
        for (what, tamper) in tamperings {
            tamper();
            assert!(!banner_in_view(&guard), "the banner still counts as in view after being {what}");
            let restoring = Instant::now();
            probe_once(&mut guard);
            assert!(guard.active.is_some(), "the session ended when the banner was {what} once");
            // 되돌리는 요청은 창 스레드의 대기열로 간다 — 곧 되돌아온다
            while !banner_in_view(&guard) {
                assert!(restoring.elapsed() < Duration::from_secs(1), "the banner did not come back after being {what}");
                std::thread::sleep(Duration::from_millis(2));
            }
            println!("  banner {what}: back in view {:?} after the watch", restoring.elapsed());
            // 제자리로 돌아온 것을 본 감시가 어긋남 횟수를 지운다
            probe_once(&mut guard);
        }

        // 버튼 밖(문구 자리)의 클릭과, 다른 프로세스가 보낸 것 같은 WM_CLOSE 는 아무 일도 일으키지 않는다
        let client_point = |(x, y): (i32, i32)| ((y as isize) << 16) | (x as isize & 0xffff);
        unsafe {
            PostMessageW(window, WM_LBUTTONUP, 0, client_point(layout.label.center()));
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
        // 떠 있는 동안 감시가 세션을 헛되이 끊지 않는다
        while started.elapsed() < BANNER_STAYS_UP_FOR {
            std::thread::sleep(Duration::from_millis(250));
            probe_once(&mut guard);
            assert!(guard.active.is_some(), "the banner watch ended the session by itself: {:?}", written_net_frames(&written));
        }
        assert!(incoming.try_recv().is_err() && !backlog.banner_disconnect_clicked.load(std::sync::atomic::Ordering::SeqCst), "a click outside the button asked to disconnect");
        assert!(unsafe { IsWindow(window) } != 0 && banner_in_view(&guard), "a WM_CLOSE that the session teardown did not send closed the banner");
        let foreground_now = unsafe { GetForegroundWindow() };
        assert!(foreground_now != window, "the banner became the foreground window");
        println!("  foreground window {} while the banner was up", if foreground_now == foreground_before { "stayed the same" } else { "changed (the user switched windows)" });

        // [끊기]
        unsafe { PostMessageW(window, WM_LBUTTONUP, 0, client_point(layout.button.center())) };
        let Ok(clicked @ AgentLoopEvent::SessionBannerDisconnectClicked) = incoming.recv_timeout(Duration::from_secs(1)) else {
            panic!("the disconnect button did not post its event to the agent loop");
        };
        // 받은 이벤트를 주 루프에 그대로 돌린다. 그 뒤의 링크 닫힘은 net 이 `SessionEnded` 를 듣고 하는 일이다
        events.send(clicked).unwrap();
        events.send(AgentLoopEvent::NetLinkClosed(NetLinkClose::Eof)).unwrap();
        let ending = Instant::now();
        assert_eq!(run_agent_event_loop(&mut guard, &incoming, &backlog), AGENT_EXIT_OK);
        println!("  session ended and banner lowered in {:?}", ending.elapsed());
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::HostStopped })));
        // 정리가 평소 순서로 돌았다: 눌려 있던 Shift 가 떼어졌고 배너 창이 없다
        assert_eq!(recorded_inputs(&recorded), [key(0x2a, KEYEVENTF_SCANCODE), key(0x2a, KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP)]);
        assert_eq!(unsafe { IsWindow(window) }, 0, "the banner window is still there after the session ended");
    }
}
