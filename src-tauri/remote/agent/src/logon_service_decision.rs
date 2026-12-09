//! 로그온 화면 서비스(`--logon-service`)가 받을지 정하는 상태 기계(DOCS/remote-logon-screen-design.md §4.3 · §4.4 · §4.5).
//!
//! OS 호출이 없다 — 관찰(저장소 · 콘솔 세션 · 임대 · 뷰어 세션)을 받아 다음 상태와 할 일 목록만 낸다. 세션 알림은 입력이
//! 아니라 "다시 판정하라"는 신호라서(알림 순서는 OS마다 다르다 — P0 4) 이 함수는 순서에 기대지 않고 지금 관찰만 본다.
//! Windows 와 macOS 가 같이 쓴다(§7.1) — 맥의 차이("잠긴 주인 세션은 받지 않는다")는 관찰의
//! `locked_owner_session_receivable` 로 들어온다.

// P4b 서비스 본체가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

/// 인계 대기 기한이자 `Granted.lockIfNoSessionWithinMs` — §9-Q11 기본값.
pub const LOGON_HANDOVER_DEADLINE_MS: u64 = 120_000;

/// `WTSGetActiveConsoleSessionId` 가 콘솔 전환 중에 돌려주는 값(P0 4 — 로그오프 때 0.1초 남짓).
const WTS_NO_CONSOLE_SESSION: u32 = 0xFFFF_FFFF;

pub fn console_session_from_wts(raw_session_id: u32) -> Option<u32> {
    (raw_session_id != WTS_NO_CONSOLE_SESSION).then_some(raw_session_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonConsoleUser {
    NoUser,
    Owner { locked: bool },
    OtherUser { locked: bool },
}

/// SID 문자열은 대소문자를 가리지 않는다(`S-1-5-…` 를 소문자로 주는 API 가 있다). 맥 어댑터는 uid 문자열을 같은 자리에 넣는다.
pub fn classify_logon_console_user(console_user_sid: Option<&str>, owner_sid: &str, locked: bool) -> LogonConsoleUser {
    match console_user_sid {
        None => LogonConsoleUser::NoUser,
        Some(sid) if sid.trim().eq_ignore_ascii_case(owner_sid.trim()) => LogonConsoleUser::Owner { locked },
        Some(_) => LogonConsoleUser::OtherUser { locked },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonStoreState {
    Absent,
    /// §3.2 C2 검사(소유자 · DACL · 리파스 · 크기)에 걸렸다 — 받지 않는다.
    Rejected,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonLeaseState {
    Free,
    /// GUI 가 `Acquire` 를 보냈고 아직 `Granted` 를 주지 않았다.
    Requested,
    Held,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonServiceObservation {
    pub store: LogonStoreState,
    /// 임대 파이프를 첫 인스턴스로 만들었는가 — 못 만들었으면 받지 않는다(§4.4, 통로 없이 받으면 키 충돌).
    pub lease_pipe_ready: bool,
    pub service_stopping: bool,
    /// `None` = 모름(전환 중). [`console_session_from_wts`] 로 만든다.
    pub console_session: Option<u32>,
    pub console_user: LogonConsoleUser,
    pub lease: LogonLeaseState,
    pub net_running: bool,
    pub viewer_session_active: bool,
    /// macOS 는 거짓 — 맥의 잠금 화면은 사용자 세션 안이라 로그인 창 에이전트가 없다(§7.1 끝).
    pub locked_owner_session_receivable: bool,
    /// 단조 시계(ms). 인계 기한만 이것으로 잰다.
    pub now_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonServicePhase {
    Resting,
    Receiving { console_session: u32 },
    HandoverPending { console_session: u32, deadline_ms: u64 },
}

/// 와이어의 `RemoteSessionEndReason` 중 서비스가 쓰는 것. `HostHandover` · `ConsoleUserChanged` 는 P2 가 와이어에 더한다 —
/// 실행부(P4b)가 이것을 와이어 값으로 옮긴다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonServiceByeReason {
    HostHandover,
    ConsoleUserChanged,
    HostDisabled,
    HostShutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonServiceAction {
    /// `revoke-queue\` 를 읽어 사본에 적용 — 받기 시작 직전마다(§3.3 3).
    ApplyRevokeQueue,
    StartNet,
    StopNet,
    /// 진행 중인 뷰어 세션만 끝낸다(net 이 `Bye` 를 보낸다). 뒤에 `StopNet` 이 없으면 net 은 계속 받는다.
    EndViewerSession(LogonServiceByeReason),
    /// 도우미에게 "인계됨" 이벤트 — 이것이 켜진 뒤 끝난 세션만 도우미가 잠그지 않는다(§4.5 잠금 규칙). 반드시 `EndViewerSession` 앞.
    SignalHandedOver,
    /// 콘솔에 풀린 사용자 세션이 있다 — 끝난 뒤에도 풀려 있으면 잠근다. 방법은 [`logon_console_lock_method`].
    LockConsoleIfUnlocked { console_session: u32 },
    /// 인계 대기에 들어갈 때 뷰어 세션이 있었을 때만(§4.5 (1) 6).
    LaunchOwnerApp,
    WriteHandoverFile { console_session: u32, deadline_ms: u64 },
    DeleteHandoverFile,
    GrantLease { lock_on_session_end: bool, lock_if_no_session_within_ms: Option<u64> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonServiceDecision {
    pub next: LogonServicePhase,
    pub actions: Vec<LogonServiceAction>,
    /// 주인 확인 이벤트(§4.2)를 켜 둘지 — 수준 값이라 실행부는 판정마다 이대로 맞춘다.
    pub owner_confirmed: bool,
}

/// 판정 한 번. 상태가 바뀌면 바뀐 상태에서 다시 판정해 고정점까지 간다 — 인계 실패로 쉼에 간 직후 "주인 잠김"이면 다음 알림을
/// 기다리지 않고 곧바로 받기로 돌아가야 한다(그 알림이 다시 안 올 수 있다).
pub fn decide_logon_service(phase: LogonServicePhase, observation: &LogonServiceObservation) -> LogonServiceDecision {
    let mut phase = phase;
    let mut observation = *observation;
    let mut actions = Vec::new();
    // 상태는 셋뿐이고 한 바퀴에 쉼 ↔ 받음 한 번씩만 오가므로 4번이면 고정점에 닿는다
    for _ in 0..4 {
        let before = actions.len();
        let next = logon_service_step(phase, &observation, &mut actions);
        for action in &actions[before..] {
            match action {
                LogonServiceAction::StartNet => observation.net_running = true,
                LogonServiceAction::StopNet => {
                    observation.net_running = false;
                    observation.viewer_session_active = false;
                }
                LogonServiceAction::EndViewerSession(_) => observation.viewer_session_active = false,
                LogonServiceAction::GrantLease { .. } => observation.lease = LogonLeaseState::Held,
                _ => {}
            }
        }
        let settled = next == phase && actions.len() == before;
        phase = next;
        if settled {
            break;
        }
    }
    let owner_confirmed = phase != LogonServicePhase::Resting && matches!(observation.console_user, LogonConsoleUser::Owner { .. });
    LogonServiceDecision { next: phase, actions, owner_confirmed }
}

fn console_has_unlocked_user(user: LogonConsoleUser) -> bool {
    matches!(user, LogonConsoleUser::Owner { locked: false } | LogonConsoleUser::OtherUser { locked: false })
}

fn logon_service_step(phase: LogonServicePhase, obs: &LogonServiceObservation, actions: &mut Vec<LogonServiceAction>) -> LogonServicePhase {
    use LogonServiceAction as A;
    let session_active = obs.net_running && obs.viewer_session_active;

    let (console_session, handover_deadline) = match phase {
        LogonServicePhase::Resting => {
            if obs.lease == LogonLeaseState::Requested {
                actions.push(A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None });
            }
            let console_receivable = match obs.console_user {
                LogonConsoleUser::NoUser => true,
                LogonConsoleUser::Owner { locked: true } => obs.locked_owner_session_receivable,
                LogonConsoleUser::Owner { locked: false } | LogonConsoleUser::OtherUser { .. } => false,
            };
            return match obs.console_session {
                Some(console_session)
                    if obs.store == LogonStoreState::Ready
                        && obs.lease_pipe_ready
                        && !obs.service_stopping
                        && obs.lease == LogonLeaseState::Free
                        && console_receivable =>
                {
                    if !obs.net_running {
                        actions.extend([A::ApplyRevokeQueue, A::StartNet]);
                    }
                    LogonServicePhase::Receiving { console_session }
                }
                _ => {
                    if obs.net_running {
                        actions.push(A::StopNet);
                    }
                    LogonServicePhase::Resting
                }
            };
        }
        LogonServicePhase::Receiving { console_session } => (console_session, None),
        LogonServicePhase::HandoverPending { console_session, deadline_ms } => (console_session, Some(deadline_ms)),
    };
    let in_handover = handover_deadline.is_some();

    // 받기를 끝내고 쉼으로 — 세션이 있었으면 사유를 붙여 끝내고, 규칙이 잠그라면 잠근다(§4.5 잠금 규칙). 인계 대기는 원격이 푼
    // 주인 데스크톱이 콘솔에 있다는 뜻이라 세션이 이미 끊겼어도 잠근다(인계 실패 → 잠금, §4.5 (1) 9)
    let lock_needed = |lock: bool| lock && (session_active || in_handover) && console_has_unlocked_user(obs.console_user);
    let stop_receiving = |reason: LogonServiceByeReason, lock: bool, actions: &mut Vec<LogonServiceAction>| {
        if session_active {
            actions.push(A::EndViewerSession(reason));
        }
        if let (true, Some(current)) = (lock_needed(lock), obs.console_session) {
            actions.push(A::LockConsoleIfUnlocked { console_session: current });
        }
        actions.push(A::StopNet);
        if in_handover {
            actions.push(A::DeleteHandoverFile);
        }
        LogonServicePhase::Resting
    };

    if obs.service_stopping {
        return stop_receiving(LogonServiceByeReason::HostShutdown, true, actions);
    }
    if obs.store != LogonStoreState::Ready || !obs.lease_pipe_ready {
        return stop_receiving(LogonServiceByeReason::HostDisabled, true, actions);
    }
    let Some(current_console) = obs.console_session else {
        // 모름 = 전환 중. 잠글 대상을 모르므로 잠그지 않는다 — 번호가 정해지면 다음 판정이 본다
        return stop_receiving(LogonServiceByeReason::ConsoleUserChanged, false, actions);
    };
    if current_console != console_session {
        // 로그오프 → 새 로그온 화면 · 빠른 사용자 전환(§4.3). 받을 수 있으면 net 은 그대로 두고 세션만 끝낸 뒤 새 번호로 다시 판정한다
        if session_active {
            actions.push(A::EndViewerSession(LogonServiceByeReason::ConsoleUserChanged));
        }
        if lock_needed(true) {
            actions.push(A::LockConsoleIfUnlocked { console_session: current_console });
        }
        if in_handover {
            actions.push(A::DeleteHandoverFile);
        }
        return LogonServicePhase::Receiving { console_session: current_console };
    }

    if obs.lease != LogonLeaseState::Free {
        if in_handover && !session_active {
            // 뷰어가 이미 끊겼다 = 인계 실패. 도우미는 "인계됨" 없이 끝났으니 스스로 잠갔다 — 서비스는 뒤를 받친다.
            // 임대는 쉼에서 다시 판정할 때 잠금 깃발 없이 준다
            return stop_receiving(LogonServiceByeReason::HostHandover, true, actions);
        }
        let handing_over = in_handover && session_active;
        if handing_over {
            actions.push(A::SignalHandedOver);
        }
        if session_active {
            actions.push(A::EndViewerSession(LogonServiceByeReason::HostHandover));
        }
        actions.push(A::StopNet);
        if in_handover {
            actions.push(A::DeleteHandoverFile);
        }
        if obs.lease == LogonLeaseState::Requested {
            actions.push(A::GrantLease {
                lock_on_session_end: handing_over,
                lock_if_no_session_within_ms: handing_over.then_some(LOGON_HANDOVER_DEADLINE_MS),
            });
        }
        return LogonServicePhase::Resting;
    }

    match (obs.console_user, handover_deadline) {
        (LogonConsoleUser::Owner { .. }, Some(deadline_ms)) => {
            if session_active && obs.now_ms < deadline_ms {
                return phase;
            }
            // 기한 넘김 · 뷰어 끊김 · net 죽음 — 인계 실패는 Bye{hostHandover} 로 끝내고 잠근 뒤 쉼(§4.5 (1) 9)
            stop_receiving(LogonServiceByeReason::HostHandover, true, actions)
        }
        (LogonConsoleUser::NoUser | LogonConsoleUser::OtherUser { .. }, Some(_)) => {
            stop_receiving(LogonServiceByeReason::ConsoleUserChanged, true, actions)
        }
        (LogonConsoleUser::OtherUser { .. }, None) => stop_receiving(LogonServiceByeReason::ConsoleUserChanged, true, actions),
        (LogonConsoleUser::Owner { locked: false }, None) => {
            if !session_active {
                // 호스트 앞의 사람이 로그온(§4.5 (4)) — 인계할 세션이 없다
                actions.push(A::StopNet);
                return LogonServicePhase::Resting;
            }
            let deadline_ms = obs.now_ms + LOGON_HANDOVER_DEADLINE_MS;
            actions.extend([A::WriteHandoverFile { console_session, deadline_ms }, A::LaunchOwnerApp]);
            LogonServicePhase::HandoverPending { console_session, deadline_ms }
        }
        (LogonConsoleUser::Owner { locked: true }, None) if !obs.locked_owner_session_receivable => {
            stop_receiving(LogonServiceByeReason::ConsoleUserChanged, false, actions)
        }
        (LogonConsoleUser::Owner { locked: true } | LogonConsoleUser::NoUser, None) => {
            if !obs.net_running {
                // net 이 죽었다 — 다시 띄운다(빠른 실패 제한은 실행부 몫, §4.3)
                actions.extend([A::ApplyRevokeQueue, A::StartNet]);
            }
            phase
        }
    }
}

/// 서비스 크래시 뒤 다시 떴을 때 `handover.json` 이 남아 있으면(§4.5 크래시 뒤 복구) — 주인 세션이 풀린 채 임대가 없으면 잠그고,
/// 어느 쪽이든 파일은 지운다. 이 뒤에 [`decide_logon_service`] 를 `Resting` 에서 부른다.
pub fn logon_service_startup_actions(handover_file_present: bool, observation: &LogonServiceObservation) -> Vec<LogonServiceAction> {
    if !handover_file_present {
        return Vec::new();
    }
    let mut actions = Vec::new();
    if let (LogonConsoleUser::Owner { locked: false }, LogonLeaseState::Free, Some(console_session)) =
        (observation.console_user, observation.lease, observation.console_session)
    {
        actions.push(LogonServiceAction::LockConsoleIfUnlocked { console_session });
    }
    actions.push(LogonServiceAction::DeleteHandoverFile);
    actions
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonConsoleLockMethod {
    /// 도우미가 그 세션에 살아 있다 — 세션 정리에서 `LockWorkStation`(P0 8: 콘솔 번호가 그대로라 상태 기계가 흔들리지 않는다).
    /// 실행부는 도우미가 끝난 뒤에도 풀려 있으면 그때 `ServiceDisconnectSession` 으로 간다.
    HelperLockWorkStation,
    /// 도우미가 없거나 다른 세션에 있다 — 세션 0 에서 `WTSDisconnectSession`. 콘솔이 새 번호의 로그온 화면이 되므로
    /// 진행 중 세션을 먼저 끝낸 뒤에만 부른다(§4.5).
    ServiceDisconnectSession,
}

pub fn logon_console_lock_method(helper_console_session: Option<u32>, target_console_session: u32) -> LogonConsoleLockMethod {
    if helper_console_session == Some(target_console_session) {
        LogonConsoleLockMethod::HelperLockWorkStation
    } else {
        LogonConsoleLockMethod::ServiceDisconnectSession
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LogonServiceAction as A;
    use LogonServiceByeReason as R;

    const T0: u64 = 1_000_000;
    const CONSOLE: u32 = 1;

    fn obs(console_user: LogonConsoleUser) -> LogonServiceObservation {
        LogonServiceObservation {
            store: LogonStoreState::Ready,
            lease_pipe_ready: true,
            service_stopping: false,
            console_session: Some(CONSOLE),
            console_user,
            lease: LogonLeaseState::Free,
            net_running: false,
            viewer_session_active: false,
            locked_owner_session_receivable: true,
            now_ms: T0,
        }
    }

    fn receiving() -> LogonServicePhase {
        LogonServicePhase::Receiving { console_session: CONSOLE }
    }

    fn handover() -> LogonServicePhase {
        LogonServicePhase::HandoverPending { console_session: CONSOLE, deadline_ms: T0 + LOGON_HANDOVER_DEADLINE_MS }
    }

    fn running(mut o: LogonServiceObservation, viewer: bool) -> LogonServiceObservation {
        o.net_running = true;
        o.viewer_session_active = viewer;
        o
    }

    const NO_USER: LogonConsoleUser = LogonConsoleUser::NoUser;
    const OWNER_LOCKED: LogonConsoleUser = LogonConsoleUser::Owner { locked: true };
    const OWNER_UNLOCKED: LogonConsoleUser = LogonConsoleUser::Owner { locked: false };
    const OTHER_UNLOCKED: LogonConsoleUser = LogonConsoleUser::OtherUser { locked: false };
    const OTHER_LOCKED: LogonConsoleUser = LogonConsoleUser::OtherUser { locked: true };

    #[test]
    fn wts_console_session_unknown_and_sid_classification() {
        assert_eq!(console_session_from_wts(0xFFFF_FFFF), None);
        assert_eq!(console_session_from_wts(3), Some(3));
        assert_eq!(classify_logon_console_user(None, "S-1-5-21-1", false), NO_USER);
        assert_eq!(classify_logon_console_user(Some("s-1-5-21-1"), "S-1-5-21-1", true), OWNER_LOCKED);
        assert_eq!(classify_logon_console_user(Some("S-1-5-21-2"), "S-1-5-21-1", false), OTHER_UNLOCKED);
    }

    /// §4.3 표: 쉼에서 출발한 판정 — 콘솔 사용자 × 임대.
    #[test]
    fn resting_table_console_user_by_lease() {
        let start = vec![A::ApplyRevokeQueue, A::StartNet];
        let grant_plain = A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None };
        // (콘솔 사용자, 임대, 기대 다음 상태, 기대 동작)
        let rows: Vec<(LogonConsoleUser, LogonLeaseState, LogonServicePhase, Vec<A>)> = vec![
            (NO_USER, LogonLeaseState::Free, receiving(), start.clone()),
            (OWNER_LOCKED, LogonLeaseState::Free, receiving(), start.clone()),
            (OWNER_UNLOCKED, LogonLeaseState::Free, LogonServicePhase::Resting, vec![]),
            (OTHER_UNLOCKED, LogonLeaseState::Free, LogonServicePhase::Resting, vec![]),
            (OTHER_LOCKED, LogonLeaseState::Free, LogonServicePhase::Resting, vec![]),
            (NO_USER, LogonLeaseState::Requested, LogonServicePhase::Resting, vec![grant_plain]),
            (OWNER_LOCKED, LogonLeaseState::Requested, LogonServicePhase::Resting, vec![grant_plain]),
            (OWNER_UNLOCKED, LogonLeaseState::Requested, LogonServicePhase::Resting, vec![grant_plain]),
            (NO_USER, LogonLeaseState::Held, LogonServicePhase::Resting, vec![]),
            (OWNER_LOCKED, LogonLeaseState::Held, LogonServicePhase::Resting, vec![]),
            (OTHER_UNLOCKED, LogonLeaseState::Held, LogonServicePhase::Resting, vec![]),
        ];
        for (user, lease, next, actions) in rows {
            let mut o = obs(user);
            o.lease = lease;
            let decision = decide_logon_service(LogonServicePhase::Resting, &o);
            assert_eq!((decision.next, decision.actions), (next, actions), "{user:?} × {lease:?}");
            assert_eq!(decision.owner_confirmed, next != LogonServicePhase::Resting && user == OWNER_LOCKED, "{user:?} × {lease:?}");
        }
    }

    #[test]
    fn resting_stays_when_store_pipe_console_or_stop_say_no() {
        let mut cases = Vec::new();
        for store in [LogonStoreState::Absent, LogonStoreState::Rejected] {
            cases.push(LogonServiceObservation { store, ..obs(NO_USER) });
        }
        cases.push(LogonServiceObservation { lease_pipe_ready: false, ..obs(NO_USER) });
        cases.push(LogonServiceObservation { console_session: None, ..obs(NO_USER) });
        cases.push(LogonServiceObservation { service_stopping: true, ..obs(NO_USER) });
        cases.push(LogonServiceObservation { locked_owner_session_receivable: false, ..obs(OWNER_LOCKED) });
        for o in cases {
            let decision = decide_logon_service(LogonServicePhase::Resting, &o);
            assert_eq!((decision.next, decision.actions.as_slice(), decision.owner_confirmed), (LogonServicePhase::Resting, &[][..], false), "{o:?}");
        }
        // 떠 있으면 안 되는 net 이 떠 있으면 내린다
        let decision = decide_logon_service(LogonServicePhase::Resting, &running(obs(OWNER_UNLOCKED), false));
        assert_eq!(decision.actions, vec![A::StopNet]);
    }

    /// 받음 상태 — 콘솔 사용자 × 뷰어 세션(임대 없음 · 같은 콘솔 번호).
    #[test]
    fn receiving_table_console_user_by_viewer_session() {
        let deadline = T0 + LOGON_HANDOVER_DEADLINE_MS;
        let rows: Vec<(LogonConsoleUser, bool, LogonServicePhase, Vec<A>)> = vec![
            (NO_USER, false, receiving(), vec![]),
            (NO_USER, true, receiving(), vec![]),
            (OWNER_LOCKED, false, receiving(), vec![]),
            (OWNER_LOCKED, true, receiving(), vec![]),
            // 호스트 앞에서 로그온 — 세션이 없으니 바로 쉼(§4.5 (4))
            (OWNER_UNLOCKED, false, LogonServicePhase::Resting, vec![A::StopNet]),
            // 원격이 로그온 · 잠금 해제 — 인계 대기(§4.5 (1) 5 · 6)
            (
                OWNER_UNLOCKED,
                true,
                LogonServicePhase::HandoverPending { console_session: CONSOLE, deadline_ms: deadline },
                vec![A::WriteHandoverFile { console_session: CONSOLE, deadline_ms: deadline }, A::LaunchOwnerApp],
            ),
            (OTHER_UNLOCKED, false, LogonServicePhase::Resting, vec![A::StopNet]),
            (
                OTHER_UNLOCKED,
                true,
                LogonServicePhase::Resting,
                vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet],
            ),
            (OTHER_LOCKED, true, LogonServicePhase::Resting, vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet]),
        ];
        for (user, viewer, next, actions) in rows {
            let decision = decide_logon_service(receiving(), &running(obs(user), viewer));
            assert_eq!((decision.next, decision.actions), (next, actions), "{user:?} × 세션 {viewer}");
            let owner = matches!(user, LogonConsoleUser::Owner { .. });
            assert_eq!(decision.owner_confirmed, owner && next != LogonServicePhase::Resting, "{user:?} × 세션 {viewer}");
        }
    }

    /// P9 · §9-Q12 — 주인 GUI 가 빠른 사용자 전환으로 끊긴 세션에 남아 임대를 놓아도(Free), 콘솔에 **다른 사용자**가 있으면 어느 상태에서
    /// 출발하든 net 을 띄우지 않고 떠 있던 net 도 내린다 — 그 사람의 화면이 주인 기기로 나가면 안 된다.
    #[test]
    fn a_released_lease_never_shows_another_users_console() {
        for phase in [LogonServicePhase::Resting, receiving(), handover()] {
            for user in [OTHER_UNLOCKED, OTHER_LOCKED] {
                for (net, viewer) in [(false, false), (true, false), (true, true)] {
                    let mut o = obs(user);
                    o.net_running = net;
                    o.viewer_session_active = viewer;
                    let decision = decide_logon_service(phase, &o);
                    let label = format!("{phase:?} × {user:?} × net {net} 세션 {viewer}");
                    assert_eq!(decision.next, LogonServicePhase::Resting, "{label}");
                    assert!(!decision.actions.contains(&A::StartNet), "{label}: {:?}", decision.actions);
                    assert!(!net || decision.actions.contains(&A::StopNet), "{label}: {:?}", decision.actions);
                    assert!(!decision.owner_confirmed, "{label}");
                }
            }
        }
    }

    #[test]
    fn receiving_restarts_dead_net_and_mac_adapter_rests_on_locked_owner() {
        let decision = decide_logon_service(receiving(), &obs(NO_USER));
        assert_eq!((decision.next, decision.actions), (receiving(), vec![A::ApplyRevokeQueue, A::StartNet]));
        // 맥: 잠긴 주인 세션은 받지 않는다 — 잠긴 화면이라 잠그지 않는다
        let mac = LogonServiceObservation { locked_owner_session_receivable: false, ..running(obs(OWNER_LOCKED), true) };
        let decision = decide_logon_service(receiving(), &mac);
        assert_eq!((decision.next, decision.actions), (LogonServicePhase::Resting, vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet]));
    }

    #[test]
    fn receiving_with_lease_yields_with_plain_grant() {
        for viewer in [false, true] {
            let mut o = running(obs(NO_USER), viewer);
            o.lease = LogonLeaseState::Requested;
            let mut expected = Vec::new();
            if viewer {
                expected.push(A::EndViewerSession(R::HostHandover));
            }
            expected.extend([A::StopNet, A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None }]);
            let decision = decide_logon_service(receiving(), &o);
            assert_eq!((decision.next, decision.actions), (LogonServicePhase::Resting, expected), "세션 {viewer}");
        }
        // 이미 쥔 임대(받는 중에 생겼다) — 내리기만 하고 다시 주지 않는다
        let mut o = running(obs(NO_USER), false);
        o.lease = LogonLeaseState::Held;
        assert_eq!(decide_logon_service(receiving(), &o).actions, vec![A::StopNet]);
    }

    /// 인계 대기 — 임대 × 뷰어 세션 × 기한.
    #[test]
    fn handover_table_lease_by_session_by_deadline() {
        let deadline = T0 + LOGON_HANDOVER_DEADLINE_MS;
        let success = vec![
            A::SignalHandedOver,
            A::EndViewerSession(R::HostHandover),
            A::StopNet,
            A::DeleteHandoverFile,
            A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_DEADLINE_MS) },
        ];
        let failure_with_session =
            vec![A::EndViewerSession(R::HostHandover), A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::DeleteHandoverFile];
        let failure_without_session = vec![A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::DeleteHandoverFile];
        let lease_after_viewer_left = vec![
            A::LockConsoleIfUnlocked { console_session: CONSOLE },
            A::StopNet,
            A::DeleteHandoverFile,
            A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None },
        ];
        // (임대, 세션, 지금, 기대 다음 상태, 기대 동작)
        let rows: Vec<(LogonLeaseState, bool, u64, LogonServicePhase, Vec<A>)> = vec![
            (LogonLeaseState::Free, true, T0 + 1, handover(), vec![]),
            (LogonLeaseState::Free, true, deadline - 1, handover(), vec![]),
            (LogonLeaseState::Free, true, deadline, LogonServicePhase::Resting, failure_with_session.clone()),
            (LogonLeaseState::Free, false, T0 + 1, LogonServicePhase::Resting, failure_without_session.clone()),
            (LogonLeaseState::Free, false, deadline, LogonServicePhase::Resting, failure_without_session),
            (LogonLeaseState::Requested, true, T0 + 1, LogonServicePhase::Resting, success.clone()),
            // 기한을 넘겼어도 같은 판정에서 임대가 와 있으면 인계 성공을 고른다
            (LogonLeaseState::Requested, true, deadline + 5, LogonServicePhase::Resting, success),
            (LogonLeaseState::Requested, false, T0 + 1, LogonServicePhase::Resting, lease_after_viewer_left),
        ];
        for (lease, viewer, now, next, actions) in rows {
            let mut o = running(obs(OWNER_UNLOCKED), viewer);
            o.lease = lease;
            o.now_ms = now;
            let decision = decide_logon_service(handover(), &o);
            assert_eq!((decision.next, decision.actions), (next, actions), "{lease:?} × 세션 {viewer} × {now}");
        }
    }

    #[test]
    fn handover_success_signals_before_bye() {
        let mut o = running(obs(OWNER_UNLOCKED), true);
        o.lease = LogonLeaseState::Requested;
        let actions = decide_logon_service(handover(), &o).actions;
        let signal = actions.iter().position(|a| *a == A::SignalHandedOver).unwrap();
        let bye = actions.iter().position(|a| matches!(a, A::EndViewerSession(_))).unwrap();
        assert!(signal < bye, "도우미가 Bye 정리 전에 \"인계됨\"을 봐야 잠그지 않는다: {actions:?}");
    }

    #[test]
    fn handover_console_user_changes() {
        // 주인이 다시 잠가도 인계 대기는 이어 간다(기한 · 임대가 끝을 정한다)
        let decision = decide_logon_service(handover(), &running(obs(OWNER_LOCKED), true));
        assert_eq!((decision.next, decision.actions.as_slice(), decision.owner_confirmed), (handover(), &[][..], true));
        let decision = decide_logon_service(handover(), &running(obs(OTHER_UNLOCKED), true));
        assert_eq!(
            decision.actions,
            vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::DeleteHandoverFile]
        );
        assert!(!decision.owner_confirmed);
        // 사용자가 사라졌다 — 잠글 것이 없고, 쉼에서 다시 판정해 곧바로 받는다
        let decision = decide_logon_service(handover(), &running(obs(NO_USER), true));
        assert_eq!(
            (decision.next, decision.actions),
            (receiving(), vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet, A::DeleteHandoverFile, A::ApplyRevokeQueue, A::StartNet])
        );
    }

    #[test]
    fn handover_failure_on_locked_owner_returns_to_receiving_in_one_decision() {
        // ARSO 비슷한 경우: 인계 대기 중 주인이 잠갔고 뷰어가 끊겼다 → 실패 정리 뒤 "주인 잠김"이므로 곧바로 다시 받는다
        let decision = decide_logon_service(handover(), &running(obs(OWNER_LOCKED), false));
        assert_eq!(
            (decision.next, decision.actions, decision.owner_confirmed),
            (receiving(), vec![A::StopNet, A::DeleteHandoverFile, A::ApplyRevokeQueue, A::StartNet], true)
        );
    }

    /// 콘솔 번호 바뀜(로그오프 · 빠른 사용자 전환 · 서비스의 WTSDisconnectSession) × 세션 × 새 콘솔의 사용자.
    #[test]
    fn console_session_number_change_table() {
        const NEW: u32 = 3;
        for phase in [receiving(), handover()] {
            let in_handover = matches!(phase, LogonServicePhase::HandoverPending { .. });
            for viewer in [false, true] {
                for user in [NO_USER, OWNER_LOCKED, OWNER_UNLOCKED, OTHER_UNLOCKED] {
                    let mut o = running(obs(user), viewer);
                    o.console_session = Some(NEW);
                    let decision = decide_logon_service(phase, &o);
                    let mut expected = Vec::new();
                    if viewer {
                        expected.push(A::EndViewerSession(R::ConsoleUserChanged));
                    }
                    if (viewer || in_handover) && console_has_unlocked_user(user) {
                        expected.push(A::LockConsoleIfUnlocked { console_session: NEW });
                    }
                    if in_handover {
                        expected.push(A::DeleteHandoverFile);
                    }
                    let next = match user {
                        NO_USER | OWNER_LOCKED => LogonServicePhase::Receiving { console_session: NEW },
                        _ => {
                            expected.push(A::StopNet);
                            LogonServicePhase::Resting
                        }
                    };
                    assert_eq!((decision.next, decision.actions), (next, expected), "{phase:?} × 세션 {viewer} × {user:?}");
                }
            }
        }
    }

    #[test]
    fn unknown_console_store_loss_pipe_loss_and_stop_end_receiving() {
        for phase in [receiving(), handover()] {
            let tail: Vec<A> = if matches!(phase, LogonServicePhase::HandoverPending { .. }) { vec![A::StopNet, A::DeleteHandoverFile] } else { vec![A::StopNet] };
            let unknown = LogonServiceObservation { console_session: None, ..running(obs(OWNER_UNLOCKED), true) };
            let mut expected = vec![A::EndViewerSession(R::ConsoleUserChanged)];
            expected.extend(tail.iter().copied());
            assert_eq!(decide_logon_service(phase, &unknown).actions, expected, "{phase:?} 콘솔 모름");

            let lock_then = |reason| {
                let mut v = vec![A::EndViewerSession(reason), A::LockConsoleIfUnlocked { console_session: CONSOLE }];
                v.extend(tail.iter().copied());
                v
            };
            let rejected = LogonServiceObservation { store: LogonStoreState::Rejected, ..running(obs(OWNER_UNLOCKED), true) };
            assert_eq!(decide_logon_service(phase, &rejected).actions, lock_then(R::HostDisabled), "{phase:?} 저장소");
            let no_pipe = LogonServiceObservation { lease_pipe_ready: false, ..running(obs(OWNER_UNLOCKED), true) };
            assert_eq!(decide_logon_service(phase, &no_pipe).actions, lock_then(R::HostDisabled), "{phase:?} 파이프");
            let stopping = LogonServiceObservation { service_stopping: true, ..running(obs(OWNER_UNLOCKED), true) };
            let decision = decide_logon_service(phase, &stopping);
            assert_eq!((decision.next, decision.actions), (LogonServicePhase::Resting, lock_then(R::HostShutdown)), "{phase:?} 정지");
        }
    }

    #[test]
    fn arso_logon_then_lock_gap_rests_then_receives() {
        // P0 11: LOGON 과 LOCK 사이 최대 1초는 "주인 · 풀림" — 그 틈에 쉬었다가 LOCK 에서 받는다(부팅 직후라 뷰어 세션 없음)
        let gap = decide_logon_service(LogonServicePhase::Resting, &obs(OWNER_UNLOCKED));
        assert_eq!((gap.next, gap.actions.as_slice()), (LogonServicePhase::Resting, &[][..]));
        let locked = decide_logon_service(gap.next, &obs(OWNER_LOCKED));
        assert_eq!((locked.next, locked.actions, locked.owner_confirmed), (receiving(), vec![A::ApplyRevokeQueue, A::StartNet], true));
    }

    #[test]
    fn decision_is_a_fixed_point() {
        // 판정 결과를 실행했다고 치고 같은 관찰로 다시 판정하면 할 일이 없어야 한다 — 알림이 겹쳐 와도 net 을 두 번 띄우지 않는다
        let users = [NO_USER, OWNER_LOCKED, OWNER_UNLOCKED, OTHER_UNLOCKED];
        let leases = [LogonLeaseState::Free, LogonLeaseState::Requested, LogonLeaseState::Held];
        for phase in [LogonServicePhase::Resting, receiving(), handover()] {
            for user in users {
                for lease in leases {
                    for viewer in [false, true] {
                        let mut o = running(obs(user), viewer);
                        o.lease = lease;
                        let first = decide_logon_service(phase, &o);
                        let mut after = o;
                        for action in &first.actions {
                            match action {
                                A::StartNet => after.net_running = true,
                                A::StopNet => {
                                    after.net_running = false;
                                    after.viewer_session_active = false;
                                }
                                A::EndViewerSession(_) => after.viewer_session_active = false,
                                A::GrantLease { .. } => after.lease = LogonLeaseState::Held,
                                _ => {}
                            }
                        }
                        let second = decide_logon_service(first.next, &after);
                        assert_eq!((second.next, second.actions.as_slice()), (first.next, &[][..]), "{phase:?} × {user:?} × {lease:?} × 세션 {viewer}");
                    }
                }
            }
        }
    }

    #[test]
    fn startup_recovery_locks_only_unlocked_owner_without_lease() {
        assert_eq!(logon_service_startup_actions(false, &obs(OWNER_UNLOCKED)), vec![]);
        assert_eq!(
            logon_service_startup_actions(true, &obs(OWNER_UNLOCKED)),
            vec![A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::DeleteHandoverFile]
        );
        for o in [
            obs(OWNER_LOCKED),
            obs(NO_USER),
            obs(OTHER_UNLOCKED),
            LogonServiceObservation { lease: LogonLeaseState::Held, ..obs(OWNER_UNLOCKED) },
            LogonServiceObservation { console_session: None, ..obs(OWNER_UNLOCKED) },
        ] {
            assert_eq!(logon_service_startup_actions(true, &o), vec![A::DeleteHandoverFile], "{o:?}");
        }
    }

    #[test]
    fn lock_method_by_helper_session() {
        assert_eq!(logon_console_lock_method(Some(1), 1), LogonConsoleLockMethod::HelperLockWorkStation);
        assert_eq!(logon_console_lock_method(Some(1), 3), LogonConsoleLockMethod::ServiceDisconnectSession);
        assert_eq!(logon_console_lock_method(None, 1), LogonConsoleLockMethod::ServiceDisconnectSession);
    }
}
