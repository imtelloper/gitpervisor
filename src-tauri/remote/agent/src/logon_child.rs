//! `--logon-child` 의 판정(DOCS/remote-logon-screen-design.md §4.1 ② · §4.2 · §4.5 잠금 규칙 · §8.2 P5) — OS 호출 없는 순수 함수와 세션 가드가
//! 쥐는 관문. Windows 진입 · 이벤트 · 파이프 · 직접 SYSTEM 캡쳐는 `logon_child_windows`. 다른 OS 에는 이 모드가 없다(맥 로그인 창은 L3).

use gpv_remote_core::wire::RemoteSessionEndReason;

/// 지금 입력 데스크톱에 영상 · 입력이 닿아도 되는가(§4.2 Winlogon 한정 규칙).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogonChildDesktopReach {
    Allowed,
    /// 사용자 데스크톱(Default — 로그온이 끝났거나 LockApp 커튼)인데 서비스가 아직 주인을 확인하지 않았다 — 영상 보류 · 입력 버림 · 뷰어에
    /// `handingOver`.
    HeldForOwner,
}

/// Winlogon 이면 언제나 된다. 그 밖(Default · 화면 보호기 · 이름을 못 읽음)은 주인 확인 이벤트가 켜졌을 때만 — 타인 로그온의 첫 화면과
/// 배너 없는 SYSTEM 조작을 이 한 규칙이 막는다(검토 H1 · 14).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn logon_child_desktop_reach(input_desktop: Option<&str>, owner_confirmed: bool) -> LogonChildDesktopReach {
    match input_desktop {
        Some(name) if name.eq_ignore_ascii_case("Winlogon") => LogonChildDesktopReach::Allowed,
        _ if owner_confirmed => LogonChildDesktopReach::Allowed,
        _ => LogonChildDesktopReach::HeldForOwner,
    }
}

/// 세션이 끝날 때 잠그는가(§4.5 잠금 규칙 · 검토 H2 · I6). 인계 성공 — net 이 말한 `hostHandover` **와** 서비스가 켠 "인계됨" 이벤트 — 만
/// 잠그지 않는다(net 은 덜 믿는다). `consoleUserChanged` 도 잠근다(검토 I6 와 다르다 — §9-Q14). 사용자 없는 로그온 화면이면 잠글 것이 없다.
pub(crate) fn logon_child_locks_at_session_end(reason: RemoteSessionEndReason, handed_over: bool, user_desktop_unlocked: bool) -> bool {
    let handover_succeeded = reason == RemoteSessionEndReason::HostHandover && handed_over;
    !handover_succeeded && user_desktop_unlocked
}

/// `--logon-child` 의 시작 조건(§4.1 ② 끝)에 쓰는 관찰.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct LogonChildStartFacts {
    /// 무결성 RID ≥ System.
    pub(crate) runs_as_system: bool,
    pub(crate) session_id: Option<u32>,
    /// stdin · stdout 이 둘 다 파이프이고 그 서버가 이 exe 의 세션 0 프로세스(서비스)다(`pipe_server_is_this_agent(.., Some(0))`).
    pub(crate) stdio_are_service_pipes: bool,
    /// 세 이벤트 핸들이 기다릴 수 있는 객체다.
    pub(crate) events_usable: bool,
}

/// None = 시작해도 된다. 일반 사용자가 이 인자로 띄워 봐야 얻는 것이 없게, 그리고 서비스가 아닌 프로세스가 만든 파이프에 붙지 않게.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn logon_child_start_refusal(facts: &LogonChildStartFacts) -> Option<&'static str> {
    if !facts.runs_as_system {
        return Some("this process does not run as SYSTEM");
    }
    match facts.session_id {
        None => return Some("this process's Windows session could not be read"),
        Some(0) => return Some("this process runs in session 0, not in the console session"),
        Some(_) => {}
    }
    if !facts.stdio_are_service_pipes {
        return Some("stdin or stdout is not the logon service's agent pipe");
    }
    if !facts.events_usable {
        return Some("the owner-confirmed, handed-over or Ctrl+Alt+Del request event handle is not usable");
    }
    None
}

/// 세션 가드가 쥐는 `--logon-child` 규칙. 관찰은 함수로 받는다 — 출하 경로는 OS(입력 데스크톱 · 서비스 이벤트 · 세션 정보)를 읽고, 테스트는
/// 값을 바꿔 가며 세션 가드의 배선을 잰다.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct LogonChildGate {
    pub(crate) desktop_reach: Box<dyn Fn() -> LogonChildDesktopReach>,
    /// 서비스의 "인계됨" 이벤트가 켜져 있다.
    pub(crate) handed_over: Box<dyn Fn() -> bool>,
    /// 이 세션에 로그온한 사용자가 있고 잠기지 않았다.
    pub(crate) user_desktop_unlocked: Box<dyn Fn() -> bool>,
    /// 뷰어에 `handingOver` 를 알린 뒤 아직 닿는 데스크톱으로 돌아오지 않았다.
    pub(crate) holding: bool,
}

/// `run_remote_agent` 의 `--logon-child` 진입.
pub(crate) fn run_logon_child_args(app_version: &str, args: &[String]) -> i32 {
    #[cfg(windows)]
    return crate::logon_child_windows::run_logon_child_mode(app_version, args);
    #[cfg(not(windows))]
    {
        let _ = app_version;
        agent_log!("{} is a Windows logon-screen mode; this OS has none", args[0]);
        crate::AGENT_EXIT_BAD_ARGS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LogonChildDesktopReach::{Allowed, HeldForOwner};

    #[test]
    fn only_winlogon_is_reached_before_the_service_confirms_the_owner() {
        // 입력 데스크톱 이름 × 주인 확인 이벤트
        let table = [
            (Some("Winlogon"), false, Allowed),
            (Some("winlogon"), false, Allowed),
            (Some("Winlogon"), true, Allowed),
            // 로그온이 끝난 사용자 데스크톱 · 잠긴 세션의 LockApp 커튼
            (Some("Default"), false, HeldForOwner),
            (Some("Default"), true, Allowed),
            (Some("Screen-saver"), false, HeldForOwner),
            (Some("Screen-saver"), true, Allowed),
            // 이름을 못 읽으면 어디인지 모른다 — 사용자 데스크톱일 수 있다
            (None, false, HeldForOwner),
            (None, true, Allowed),
            (Some(""), false, HeldForOwner),
        ];
        for (desktop, owner_confirmed, expected) in table {
            assert_eq!(logon_child_desktop_reach(desktop, owner_confirmed), expected, "{desktop:?} owner_confirmed={owner_confirmed}");
        }
    }

    #[test]
    fn only_a_handover_the_service_confirmed_leaves_the_desktop_unlocked() {
        use RemoteSessionEndReason as R;
        // 인계 성공: net 의 사유 + 서비스의 이벤트 둘 다
        assert!(!logon_child_locks_at_session_end(R::HostHandover, true, true));
        // net 만 hostHandover 라고 한다(이벤트 없음) = 인계 실패 · 위조 — 잠근다
        assert!(logon_child_locks_at_session_end(R::HostHandover, false, true));
        // 이벤트가 켜져 있어도 다른 사유(뷰어 끊김 · net 죽음 · 서비스 정지)는 잠근다
        for reason in [R::ViewerLeft, R::ConnectionLost, R::HostShutdown, R::Unknown, R::CaptureFailed] {
            assert!(logon_child_locks_at_session_end(reason, true, true), "{reason:?}");
            assert!(logon_child_locks_at_session_end(reason, false, true), "{reason:?}");
        }
        // 다른 계정 로그온도 잠근다 — 검토 I6 와 다르다(§9-Q14)
        assert!(logon_child_locks_at_session_end(R::ConsoleUserChanged, false, true));
        assert!(logon_child_locks_at_session_end(R::ConsoleUserChanged, true, true));
        // 사용자 없는 로그온 화면 · 이미 잠긴 세션에는 할 일이 없다
        for reason in [R::HostHandover, R::ViewerLeft, R::ConnectionLost, R::ConsoleUserChanged] {
            assert!(!logon_child_locks_at_session_end(reason, false, false), "{reason:?}");
        }
    }

    #[test]
    fn the_logon_child_starts_only_as_system_in_a_console_session_on_the_service_pipe() {
        let ok = || LogonChildStartFacts { runs_as_system: true, session_id: Some(1), stdio_are_service_pipes: true, events_usable: true };
        assert_eq!(logon_child_start_refusal(&ok()), None);
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { runs_as_system: false, ..ok() }), Some("this process does not run as SYSTEM"));
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { session_id: Some(0), ..ok() }), Some("this process runs in session 0, not in the console session"));
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { session_id: None, ..ok() }), Some("this process's Windows session could not be read"));
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { stdio_are_service_pipes: false, ..ok() }), Some("stdin or stdout is not the logon service's agent pipe"));
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { events_usable: false, ..ok() }), Some("the owner-confirmed, handed-over or Ctrl+Alt+Del request event handle is not usable"));
        // 일반 사용자가 콘솔 세션에서 띄운 것은 첫 조건에서 끝난다
        assert_eq!(logon_child_start_refusal(&LogonChildStartFacts { runs_as_system: false, session_id: Some(1), stdio_are_service_pipes: false, events_usable: false }), Some("this process does not run as SYSTEM"));
    }

    #[test]
    fn the_logon_child_mode_takes_only_its_exact_shape_and_needs_system() {
        use gpv_remote_core::local_frame::{
            AGENT_LOGON_CHILD_ARG, AGENT_LOGON_CHILD_HANDED_OVER_EVENT_ARG as HANDED, AGENT_LOGON_CHILD_OWNER_CONFIRMED_EVENT_ARG as OWNER, AGENT_LOGON_CHILD_SAS_REQUEST_EVENT_ARG as SAS,
        };
        let run = |args: &[&str]| crate::run_remote_agent("0.0.0", args.iter().map(|arg| arg.to_string()).collect());
        for wrong in [
            &[AGENT_LOGON_CHILD_ARG][..],
            &[AGENT_LOGON_CHILD_ARG, OWNER, "8"],
            &[AGENT_LOGON_CHILD_ARG, OWNER, "8", HANDED, "12"],
            &[AGENT_LOGON_CHILD_ARG, OWNER, "8", HANDED, "12", SAS, "x"],
            &[AGENT_LOGON_CHILD_ARG, OWNER, "8", HANDED, "12", SAS, "16", "--child"],
        ] {
            assert_eq!(run(wrong), crate::AGENT_EXIT_BAD_ARGS, "{wrong:?}");
        }
        // 테스트 프로세스는 SYSTEM 이 아니다 — 아무 핸들도 넘겨받지 않고 끝난다(1 · 2 · 3 은 낮은 두 비트가 선 값이라 커널이 무효로 읽는다)
        #[cfg(windows)]
        assert_eq!(run(&[AGENT_LOGON_CHILD_ARG, OWNER, "1", HANDED, "2", SAS, "3"]), crate::logon_child_windows::LOGON_CHILD_EXIT_START_REFUSED);
    }
}

/// 세션 가드의 배선(remote-logon-screen §8.2 P5 자동 검사): `LockOnEnd{false}` 무시 · 인계 성공만 안 잠금 · 보류 중 입력 버림과 `handingOver` 한 번 ·
/// 클립보드 · 해상도 바꾸기 없음.
#[cfg(all(test, feature = "fake-agent"))]
mod session_guard_tests {
    use super::*;
    use crate::capture_supervisor::CaptureSupervisor;
    use crate::control_reach::CONTROL_REACH_PROBE_INTERVAL_MS;
    use crate::desktop_backend::{DesktopBackend, FakeDesktop};
    use crate::session_guard::SessionGuard;
    use crate::test_support::{memory_net_writer, written_net_frames, TempFakeInputLog, WrittenNetFrame};
    use gpv_remote_core::local_frame::{AgentToNetMessage, NetToAgentMessage};
    use gpv_remote_core::redacted::Redacted;
    use gpv_remote_core::wire::{RemoteHostNotice, RemoteHostNoticeKind, RemoteInputEvent, RemotePermission};
    use serde_json::json;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Clone)]
    struct FakeLogonObservations {
        reach: Rc<Cell<LogonChildDesktopReach>>,
        handed_over: Rc<Cell<bool>>,
        user_desktop_unlocked: Rc<Cell<bool>>,
    }

    fn logon_guard(input_log: &TempFakeInputLog) -> (SessionGuard, Arc<Mutex<Vec<u8>>>, FakeLogonObservations) {
        let (net, written) = memory_net_writer();
        let capture = CaptureSupervisor::spawn_thread(net.clone(), || false, |_| {}).unwrap();
        let seen = FakeLogonObservations {
            reach: Rc::new(Cell::new(LogonChildDesktopReach::Allowed)),
            handed_over: Rc::new(Cell::new(false)),
            user_desktop_unlocked: Rc::new(Cell::new(true)),
        };
        let (reach, handed_over, unlocked) = (seen.reach.clone(), seen.handed_over.clone(), seen.user_desktop_unlocked.clone());
        let gate = LogonChildGate {
            desktop_reach: Box::new(move || reach.get()),
            handed_over: Box::new(move || handed_over.get()),
            user_desktop_unlocked: Box::new(move || unlocked.get()),
            holding: false,
        };
        let guard = SessionGuard::new(DesktopBackend::Fake(FakeDesktop::open(&input_log.0).unwrap()), capture, None, net).with_logon_child(Some(gate));
        (guard, written, seen)
    }

    fn start_control_session(guard: &mut SessionGuard) {
        // 서비스 net 의 세션은 무인 · 자동 승인이다(§4.1 4)
        guard.on_net_message(NetToAgentMessage::SessionStart { label: "desk".into(), permission: RemotePermission::Control, unattended: true });
    }

    fn key(code: &str, down: bool) -> RemoteInputEvent {
        RemoteInputEvent::Key { code: code.into(), down, repeat: false }
    }

    fn markers(input_log: &TempFakeInputLog) -> Vec<String> {
        input_log.lines().iter().filter_map(|line| line.get("marker").and_then(|marker| marker.as_str()).map(str::to_string)).collect()
    }

    fn session_ended(written: &Mutex<Vec<u8>>) -> Vec<AgentToNetMessage> {
        written_net_frames(written)
            .into_iter()
            .filter_map(|frame| match frame {
                WrittenNetFrame::Message(message @ AgentToNetMessage::SessionEnded { .. }) => Some(message),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_logon_child_locks_at_every_end_except_a_confirmed_handover_and_ignores_lock_on_end_off() {
        use RemoteSessionEndReason as R;
        // (끝나는 사유, 인계됨 이벤트, 풀린 사용자 데스크톱) → 잠그는가
        let cases = [
            (R::HostHandover, true, true, false),
            (R::HostHandover, false, true, true),
            (R::ViewerLeft, true, true, true),
            (R::ConnectionLost, false, true, true),
            (R::ConsoleUserChanged, false, true, true),
            (R::ViewerLeft, false, false, false),
        ];
        for (index, (reason, handed_over, unlocked, locks)) in cases.into_iter().enumerate() {
            let input_log = TempFakeInputLog::new(&format!("logon-child-lock-{index}"));
            let (mut guard, written, seen) = logon_guard(&input_log);
            start_control_session(&mut guard);
            // net 이 끄라고 해도 끄지 않는다 — net 은 덜 믿는다
            guard.on_net_message(NetToAgentMessage::LockOnEnd { on: false });
            seen.handed_over.set(handed_over);
            seen.user_desktop_unlocked.set(unlocked);
            guard.on_net_message(NetToAgentMessage::SessionEnd { reason });
            assert_eq!(markers(&input_log).contains(&"lockRequested".to_string()), locks, "{reason:?} handed_over={handed_over} unlocked={unlocked}");
            assert_eq!(session_ended(&written), [AgentToNetMessage::SessionEnded { locked: locks, reason }], "{reason:?}");
        }
    }

    #[test]
    fn a_link_lost_mid_session_releases_held_keys_and_locks_an_unlocked_desktop() {
        let input_log = TempFakeInputLog::new("logon-child-link-lost");
        let (mut guard, written, _seen) = logon_guard(&input_log);
        start_control_session(&mut guard);
        guard.on_net_message(NetToAgentMessage::Inject { events: Redacted::new(vec![key("ShiftLeft", true)]) });
        // net 이 죽었다(stdin EOF)
        guard.end_session(crate::session_guard::SessionEndTrigger::NetLinkLost);
        assert_eq!(markers(&input_log), ["sessionStart", "releaseAll", "sessionEnd", "lockRequested"]);
        let released = input_log.lines().into_iter().find(|line| line.get("marker") == Some(&json!("releaseAll"))).unwrap();
        assert_eq!(released["released"], json!([{ "t": "key", "code": "ShiftLeft", "down": false, "repeat": false }]));
        assert_eq!(session_ended(&written), [AgentToNetMessage::SessionEnded { locked: true, reason: RemoteSessionEndReason::ConnectionLost }]);
    }

    #[test]
    fn input_is_dropped_and_handing_over_announced_once_while_the_owner_is_unconfirmed() {
        let input_log = TempFakeInputLog::new("logon-child-hold");
        let (mut guard, written, seen) = logon_guard(&input_log);
        start_control_session(&mut guard);
        let due = guard.desktop_probe_due_at().expect("a session schedules a probe");
        let tick = Duration::from_millis(CONTROL_REACH_PROBE_INTERVAL_MS);
        let handing_over = |written: &Mutex<Vec<u8>>| {
            written_net_frames(written)
                .into_iter()
                .filter(|frame| *frame == WrittenNetFrame::Message(AgentToNetMessage::Notice(RemoteHostNotice { kind: RemoteHostNoticeKind::HandingOver, detail: None })))
                .count()
        };
        let typed = |input_log: &TempFakeInputLog| input_log.lines().iter().filter(|line| line.get("t") == Some(&json!("key"))).count();

        // Winlogon: 암호를 친다
        guard.on_net_message(NetToAgentMessage::Inject { events: Redacted::new(vec![key("KeyA", true), key("KeyA", false)]) });
        assert_eq!(typed(&input_log), 2);
        // 로그온이 끝나 Default 로 넘어갔고 서비스는 아직 주인을 확인하지 않았다
        seen.reach.set(LogonChildDesktopReach::HeldForOwner);
        guard.on_net_message(NetToAgentMessage::Inject { events: Redacted::new(vec![key("KeyB", true), key("KeyB", false), RemoteInputEvent::SecureAttention]) });
        assert_eq!(typed(&input_log), 2, "nothing reaches an unconfirmed user's desktop");
        guard.probe_desktop_if_due(due);
        guard.probe_desktop_if_due(due + tick);
        assert_eq!(handing_over(&written), 1, "announced once per hold");
        // 주인 확인 이벤트가 켜졌다 — 다시 닿는다
        seen.reach.set(LogonChildDesktopReach::Allowed);
        guard.probe_desktop_if_due(due + tick * 2);
        guard.on_net_message(NetToAgentMessage::Inject { events: Redacted::new(vec![key("KeyC", true), key("KeyC", false)]) });
        assert_eq!(typed(&input_log), 4);
        // 다시 보류되면 다시 알린다
        seen.reach.set(LogonChildDesktopReach::HeldForOwner);
        guard.probe_desktop_if_due(due + tick * 3);
        assert_eq!(handing_over(&written), 2);
    }

    #[test]
    fn the_logon_screen_gets_no_clipboard_and_no_display_mode_change() {
        let input_log = TempFakeInputLog::new("logon-child-no-clipboard");
        let (mut guard, written, _seen) = logon_guard(&input_log);
        start_control_session(&mut guard);
        guard.on_net_message(NetToAgentMessage::ClipboardText { text: Redacted::new("secret".into()) });
        guard.on_net_message(NetToAgentMessage::SetDisplayMode { display_id: 0, width: 1280, height: 720 });
        assert!(!markers(&input_log).iter().any(|marker| marker == "clipboardText" || marker == "displayModeSet"), "{:?}", markers(&input_log));
        assert!(!written_net_frames(&written).iter().any(|frame| matches!(frame, WrittenNetFrame::Message(AgentToNetMessage::DisplayModeChanged { .. }))));
    }
}
