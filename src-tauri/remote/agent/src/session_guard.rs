//! 세션 상태와 종료 정리(설계서 §11.1). 눌린 키 장부 · 세션 표시 · "무인이면 끝날 때 잠근다"를 net 이 아니라
//! 도우미가 갖는다 — net 은 인터넷 바이트를 파싱하는, 가장 죽기 쉬운 프로세스라서 net 이 죽은 뒤에도 수식키가
//! 풀리고 호스트가 잠겨야 한다.
//!
//! 주 스레드만 이 타입을 만진다. 정리를 부르는 계기(net 의 `SessionEnd` · 링크 끊김 · 종료 신호 · 패닉 · 캡쳐 포기)가
//! 전부 주 루프의 이벤트로 들어오므로 정리는 한 번에 하나만 돈다.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use gpv_remote_core::local_frame::{AgentToNetMessage, NetToAgentMessage};
use gpv_remote_core::peer_text::{sanitize_peer_text, PEER_TEXT_MAX_CHARS};
use gpv_remote_core::pressed_keys::PressedKeyLedger;
use gpv_remote_core::wire::{retain_injectable_input_events, RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission, RemoteSessionEndReason};

use crate::capture_supervisor::{CaptureRequest, CaptureSupervisor};
use crate::desktop_backend::DesktopBackend;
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
    /// 이 세션이 마지막으로 건 캡쳐 요청 — 감독 루프의 포기 통보가 옛 세션의 것인지 가린다.
    capture_request: Option<u64>,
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
            // 가짜 백엔드는 디스플레이가 하나이고 품질 단이 없다 — M1b 가 display_id · rung 을 `capture_child_specs` 로 넘긴다.
            NetToAgentMessage::CaptureStart { .. } => self.start_capture(),
            NetToAgentMessage::CaptureStop => self.capture.stop_and_wait(),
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
        self.active = Some(ActiveSession { permission, unattended, pressed: PressedKeyLedger::new(), capture_request: None });
        let displays = self.backend.displays();
        let no_display = displays.is_empty();
        self.net.send_message(&AgentToNetMessage::Displays { displays });
        if no_display {
            self.send_notice(RemoteHostNoticeKind::NoDisplay);
        }
    }

    fn start_capture(&mut self) {
        match self.capture_request_for_session() {
            Ok(request) => {
                let request_id = self.capture.start(request);
                if let Some(session) = &mut self.active {
                    session.capture_request = Some(request_id);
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
    fn capture_request_for_session(&self) -> Result<CaptureRequest, Option<RemoteHostNoticeKind>> {
        if self.active.is_none() {
            // 세션(= 세션 표시) 없이는 화면을 잡지 않는다.
            agent_log!("CaptureStart without a session was refused");
            return Err(None);
        }
        let candidates = self.backend.capture_child_specs();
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

    pub(crate) fn on_capture_gave_up(&mut self, request_id: u64) {
        if self.active.as_ref().is_some_and(|session| session.capture_request == Some(request_id)) {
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
        let capture = CaptureSupervisor::spawn_thread(net.clone(), |_| {}).unwrap();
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
        guard.on_net_message(NetToAgentMessage::CaptureStart { display_id: 0, rung: 0 });
        guard.on_capture_gave_up(41);
        assert_eq!(markers(&input_log), ["sessionStart"]);
        guard.on_capture_gave_up(0);
        assert_eq!(input_log.lines().last(), Some(&json!({ "marker": "sessionEnd", "reason": "captureFailed" })));
        assert_eq!(written_net_frames(&written).last(), Some(&WrittenNetFrame::Message(AgentToNetMessage::SessionEnded { locked: false, reason: RemoteSessionEndReason::CaptureFailed })));
    }
}
