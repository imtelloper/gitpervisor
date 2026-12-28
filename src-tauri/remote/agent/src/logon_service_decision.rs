//! 로그온 화면 서비스(`--logon-service`)가 받을지 정하는 상태 기계(DOCS/remote-logon-screen-design.md §4.3 · §4.4 · §4.5).
//!
//! OS 호출이 없다 — 관찰(저장소 · 콘솔 세션 · 임대 · 뷰어 세션)을 받아 다음 상태와 할 일 목록만 낸다. 세션 알림은 입력이
//! 아니라 "다시 판정하라"는 신호라서(알림 순서는 OS마다 다르다 — P0 4) 이 함수는 순서에 기대지 않고 지금 관찰만 본다.
//! Windows 와 macOS 가 같이 쓴다(§7.1) — 맥의 차이("잠긴 주인 세션은 받지 않는다")는 관찰의
//! `locked_owner_session_receivable` 로 들어온다.

// P4b 서비스 본체가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

/// 서비스가 인계 대기에서 사용자 앱의 임대를 기다리는 기한 — §9-Q11. 첫 로그온은 프로필 적재 · 앱 기동이 느릴 수 있어 넉넉히 둔다.
pub const LOGON_HANDOVER_DEADLINE_MS: u64 = 120_000;

/// 인계 성공의 `Granted.lockIfNoSessionWithinMs` — 사용자 앱의 호스트 net 이 뜬 뒤 뷰어가 다시 붙기를 기다리는 기한(§9-Q11 2026-12-11).
/// 위 기한과 다른 것을 잰다: 이 시계는 앱이 이미 떠서 net 까지 세운 뒤에 시작하므로 남은 것은 뷰어의 인계 재시도뿐이다(간격
/// `remote-viewer-handover-reconnect.ts` 0.5 · 1 · 1 · 2 · 4 · 8초). 실측: net 이 뜬 뒤 세션이 서기까지 VM 4.2 · 11.3 · 10.6초 — 뷰어의
/// 8.5초째 재시도가 붙은 것이다(2026-12-11). 20초였을 때는 그것이 한 번 더 빗나가면 다음 시도(인계 Bye 뒤 16.5초)가 연결 시간까지 더해
/// 경계에 걸렸다 — 30초는 재시도 한 번의 여유다(그 다음 시도는 24.5초째). 120초를 그대로 쓰면 뷰어가 인계 중에 사라졌을 때 원격이 푼
/// 데스크톱이 net 이 뜬 뒤 2분 동안 풀린 채 남는다. 잘못 잠가도 뷰어는 잠금 화면에 다시 붙어 암호를 한 번 더 치면 되니 줄이는 쪽으로만 틀린다.
pub const LOGON_HANDOVER_RECONNECT_LOCK_MS: u64 = 30_000;

/// 받는 중에 콘솔 번호를 잃었을 때 기다리는 상한. 잰 틈은 0.1초 남짓(P0 4)이라 넉넉하고, GUI 의 임대 대기 15초
/// (`remote_logon_lease.rs:LOGON_LEASE_GRANT_TIMEOUT`)보다 짧아야 그사이 온 `Acquire` 가 시간 초과 전에 답을 받는다.
pub const LOGON_CONSOLE_UNKNOWN_GRACE_MS: u64 = 10_000;

/// 뷰어 세션이 로그온 화면 · 잠긴 주인 화면(원격이 암호를 칠 수 있는 화면)을 보던 마지막 순간부터, 세션 없이 나타난 풀린 데스크톱을
/// 원격이 친 암호의 결과로 보고 잠그는 동안(`Receiving.remote_logon_until_ms`). 원격이 Enter 직후 뷰어를 닫으면 인증 · 프로필 적재(보통
/// 수 초) 뒤에야 `WTS_SESSION_LOGON` 이 오고, 그때 도우미의 세션 끝 잠금은 로그온 화면이라 잠글 것이 없었다. 30초는 그 몇 초에 느린 PC ·
/// VM 의 여유를 더한 값이다 — 새 프로필을 만드는 첫 로그온은 더 걸릴 수 있다(그때는 잠기지 않는다). 대가: 원격이 떠난 직후 30초 안에
/// 호스트 앞에서 로그온한 사람은 암호를 한 번 더 친다(§9-Q14 와 같은 종류).
pub const LOGON_REMOTE_LOGON_GRACE_MS: u64 = 30_000;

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
    /// 진행 중인 뷰어 세션의 도우미가 뜬 콘솔 세션 — 도우미가 끝나도 그 세션 동안 남는다. `None` = 아직 모름(띄우는 중) · 세션 없음.
    /// 인계 대기의 콘솔과 다르면 도우미는 사라지는 옛 로그온 화면 세션에 있다(끊긴 주인 세션 복귀, §4.5 (5)).
    pub logon_agent_session: Option<u32>,
    /// 진행 중인 뷰어 세션이 청한 도우미를 아직 띄우지 않고 쥐고 있다([`logon_agent_launch_waits`]) — 그 세션은 옛 콘솔에서 아무것도 보지
    /// 않았고 걷을 도우미도 없다.
    pub agent_launch_held: bool,
    /// 끝나는 콘솔(§4.3) — 그 세션의 주인 GUI 가 "이 세션이 끝난다"고 알린 표시([`LogonEndingConsole`]). 직접 로그온한 주인 세션은 세션 끝
    /// 잠금이 없어 끝까지 "주인 · 풀림"으로 보인다 — 이 표시가 살아 있는 동안만 그 콘솔에서 받기를 시작한다(도우미는 실행부가 쥔다).
    pub ending_console: Option<LogonEndingConsole>,
    /// macOS 는 거짓 — 맥의 잠금 화면은 사용자 세션 안이라 로그인 창 에이전트가 없다(§7.1 끝).
    pub locked_owner_session_receivable: bool,
    /// 단조 시계(ms). 기한(인계 · 원격 로그온 표시 · 콘솔 모름 · 끝나는 콘솔)은 모두 이것으로 잰다.
    pub now_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonServicePhase {
    Resting,
    /// `remote_logon_until_ms` = 뷰어 세션이 로그온 화면 · 잠긴 주인 화면을 보던 마지막 순간 + [`LOGON_REMOTE_LOGON_GRACE_MS`]. 이 시각 전에
    /// 세션 없이 풀린 데스크톱이 오면 원격이 친 암호의 결과다 — 호스트 앞의 로그온(§4.5 (4))으로 보지 않고 잠근다. 원격이 Enter 직후 떠남 ·
    /// 끊긴 주인 세션 복귀의 잠김 순간(0.07~0.14초)에 세션이 끝남(원격이 떠남 · captureFailed) 둘 다 이 표시로 막는다.
    Receiving { console_session: u32, remote_logon_until_ms: Option<u64> },
    /// `viewer_released` = 뷰어를 이미 `hostHandover` 로 넘겼다 — 도우미가 옛 세션과 함께 사라지는 인계(끊긴 주인 세션 복귀, §4.5 (5)).
    /// 세션 없이 임대 · 기한만 기다리고, 뷰어 끊김을 인계 실패로 보지 않는다.
    HandoverPending { console_session: u32, deadline_ms: u64, viewer_released: bool },
    /// 받는 중(뷰어 세션 · 인계 대기)에 콘솔 번호가 `None` 이 됐다 — 전환 중이다. 번호가 정해지면 원래 상태로 돌아가 다시 판정한다
    /// (0.95.9 실기: 끊긴 주인 세션 복귀에서 4 → None → 3). `console_session` · `handover_deadline_ms` · `remote_logon_until_ms` 는 돌아갈
    /// 상태의 값 — 표시가 모름 한 번에 사라지면 안 된다(관찰 실패도 모름이라 다시 붙는 0.1초에 나기 쉽다).
    ConsoleUnknown { console_session: u32, handover_deadline_ms: Option<u64>, remote_logon_until_ms: Option<u64>, since_ms: u64 },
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
    /// 인계 대기에 들어갈 때 뷰어 세션이 있었을 때만(§4.5 (1) 6). 세션을 싣는 것은 같은 판정에서 콘솔 번호가 바뀔 수 있어서다 —
    /// 실행부의 상태는 아직 옛 번호다.
    LaunchOwnerApp { console_session: u32 },
    WriteHandoverFile { console_session: u32, deadline_ms: u64 },
    DeleteHandoverFile,
    GrantLease { lock_on_session_end: bool, lock_if_no_session_within_ms: Option<u64> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogonHandoverOutcome {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogonServiceDecision {
    pub next: LogonServicePhase,
    pub actions: Vec<LogonServiceAction>,
    /// 주인 확인 이벤트(§4.2)를 켜 둘지 — 수준 값이라 실행부는 판정마다 이대로 맞춘다.
    pub owner_confirmed: bool,
    /// 이 판정에서 인계 대기를 떠났으면 그 결과(감사 `handoverSucceeded` · `handoverFailed`). 쉼이 아닌 곳으로 떠나도 낸다 — 0.95.12 실기:
    /// 인계 대기 1초 만에 뷰어가 떠나면 도우미의 세션 끝 잠금이 먼저라 "주인 · 잠김"을 보고 쉼을 지나 받음으로 가서 기록이 빠졌다.
    pub handover_outcome: Option<LogonHandoverOutcome>,
}

/// 콘솔 모름은 인계 대기에서 왔으면 아직 인계 중이다 — 결과는 번호가 정해져 떠날 때 낸다.
fn logon_phase_is_handing_over(phase: LogonServicePhase) -> bool {
    matches!(phase, LogonServicePhase::HandoverPending { .. } | LogonServicePhase::ConsoleUnknown { handover_deadline_ms: Some(_), .. })
}

/// 판정 한 번. 상태가 바뀌면 바뀐 상태에서 다시 판정해 고정점까지 간다 — 인계 실패로 쉼에 간 직후 "주인 잠김"이면 다음 알림을
/// 기다리지 않고 곧바로 받기로 돌아가야 한다(그 알림이 다시 안 올 수 있다).
pub fn decide_logon_service(phase: LogonServicePhase, observation: &LogonServiceObservation) -> LogonServiceDecision {
    let mut phase = phase;
    let mut observation = *observation;
    let mut actions = Vec::new();
    let mut handover_outcome = None;
    // 한 바퀴에 쉼 ↔ 받음 한 번씩만 오간다. 가장 긴 길(모름 → 받음(새 번호) → 인계 대기 → 쉼 → 받음 · 모름 → 받음 → 인계 대기 →
    // 뷰어를 넘긴 인계 대기)도 6번이면 고정점에 닿는다
    for _ in 0..6 {
        let before = actions.len();
        let next = logon_service_step(phase, &observation, &mut actions);
        // 인계 대기보다 먼저 온 임대(§4.3)도 실제 인계다 — "인계됨"을 보냈으면 인계 대기를 거치지 않았어도 성공을 낸다
        let signalled = actions[before..].contains(&LogonServiceAction::SignalHandedOver);
        if handover_outcome.is_none() && (signalled || (logon_phase_is_handing_over(phase) && !logon_phase_is_handing_over(next))) {
            // 성공은 "인계됨" · 잠금 깃발 단 임대뿐이다 — 그 밖의 떠남(뷰어 끊김 · 기한 · 번호 바뀜 · 다른 사용자 · 정지)은 전부 실패
            let succeeded = signalled
                || actions[before..].iter().any(|action| matches!(action, LogonServiceAction::GrantLease { lock_on_session_end: true, .. }));
            handover_outcome = Some(if succeeded { LogonHandoverOutcome::Succeeded } else { LogonHandoverOutcome::Failed });
        }
        for action in &actions[before..] {
            match action {
                LogonServiceAction::StartNet => {
                    // 방금 뜬 net 에는 뷰어 세션이 없다(실행부 `start_logon_net` 도 지운다). 남은 표시를 세션으로 읽으면 쉼에서 받기를
                    // 시작한 그 판정이 끝나는 콘솔의 "주인 · 풀림"을 인계로 보고 주인 앱까지 띄운다(전수 검사가 잡았다)
                    observation.net_running = true;
                    observation.viewer_session_active = false;
                }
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
    // 받는 중의 "주인 · 풀림"은 끝나는 콘솔뿐이다(아래 `logon_service_step`) — 그 데스크톱은 누구에게도 보내지 않는다. 기한이 넘는 순간에
    // 도우미가 떠도 이 값이 꺼져 있어 Winlogon 밖의 화면을 보내지 않는다(§4.2)
    let owner_confirmed = match phase {
        LogonServicePhase::Resting => false,
        LogonServicePhase::Receiving { .. } => observation.console_user == LogonConsoleUser::Owner { locked: true },
        LogonServicePhase::HandoverPending { .. } | LogonServicePhase::ConsoleUnknown { .. } => matches!(observation.console_user, LogonConsoleUser::Owner { .. }),
    };
    LogonServiceDecision { next: phase, actions, owner_confirmed, handover_outcome }
}

fn console_has_unlocked_user(user: LogonConsoleUser) -> bool {
    matches!(user, LogonConsoleUser::Owner { locked: false } | LogonConsoleUser::OtherUser { locked: false })
}

fn logon_service_step(phase: LogonServicePhase, obs: &LogonServiceObservation, actions: &mut Vec<LogonServiceAction>) -> LogonServicePhase {
    use LogonServiceAction as A;
    let session_active = obs.net_running && obs.viewer_session_active;

    let (console_session, handover_deadline, viewer_released, remote_logon_until) = match phase {
        LogonServicePhase::Resting => {
            if obs.lease == LogonLeaseState::Requested {
                actions.push(A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None });
            }
            let console_receivable = match obs.console_user {
                LogonConsoleUser::NoUser => true,
                LogonConsoleUser::Owner { locked: true } => obs.locked_owner_session_receivable,
                // 끝나는 콘솔(§4.3) — 주인 GUI 가 임대를 놓기 직전에 이 세션이 끝난다고 알렸다. 뷰어가 새 로그온 화면이 서기 전에 붙어 있게
                // 지금 받기를 시작한다(0.96.9 실기: 사용자가 사라진 뒤에야 시작하면 콘솔이 넘어가는 0.15초 뒤 net 을 다시 띄웠다).
                // 쉼인데 떠 있는 net 은 이어받지 않고 아래에서 내린 뒤 새로 띄운다 — 그 net 에 도우미까지 뜬 세션이 남아 있으면 받기 판정이
                // "주인 · 풀림"을 인계로 본다
                LogonConsoleUser::Owner { locked: false } => {
                    !obs.net_running && obs.console_session.is_some_and(|console_session| logon_console_is_ending(obs, console_session))
                }
                LogonConsoleUser::OtherUser { .. } => false,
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
                    LogonServicePhase::Receiving { console_session, remote_logon_until_ms: None }
                }
                _ => {
                    if obs.net_running {
                        actions.push(A::StopNet);
                    }
                    LogonServicePhase::Resting
                }
            };
        }
        LogonServicePhase::Receiving { console_session, remote_logon_until_ms } => (console_session, None, false, remote_logon_until_ms),
        LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released } => {
            (console_session, Some(deadline_ms), viewer_released, None)
        }
        LogonServicePhase::ConsoleUnknown { console_session, handover_deadline_ms, remote_logon_until_ms, since_ms } => {
            // 뷰어를 넘긴 인계 대기는 모름에서 돌아오면 넘기지 않은 것으로 본다 — 세션이 없으니 아래에서 풀린 데스크톱을 잠그고 쉰다(잠그는 쪽)
            let resumed = match handover_deadline_ms {
                Some(deadline_ms) => LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released: false },
                None => LogonServicePhase::Receiving { console_session, remote_logon_until_ms },
            };
            let Some(current_console) = obs.console_session else {
                if obs.service_stopping || obs.store != LogonStoreState::Ready || !obs.lease_pipe_ready {
                    return logon_service_step(resumed, obs, actions);
                }
                if obs.now_ms >= since_ms.saturating_add(LOGON_CONSOLE_UNKNOWN_GRACE_MS) {
                    // 너무 오래 모른다 — 세션을 끝내고 net 을 내린다. 잠글 대상은 번호가 정해진 뒤 아래에서 본다
                    if session_active {
                        // 도우미를 쥔 세션은 본 화면이 없다 — 다시 걸게 둔다(다시 건 접속은 받기 판정을 처음부터 거친다). 끝나는 콘솔은
                        // 번호를 모르는 동안에도 받기 때문에, 시스템 종료처럼 모름이 길어지는 틈에 붙은 뷰어가 여기서 따라가기를 잃으면
                        // 다시 켜진 뒤의 로그온 화면에 스스로 닿지 못한다
                        let reason = if obs.agent_launch_held { LogonServiceByeReason::HostHandover } else { LogonServiceByeReason::ConsoleUserChanged };
                        actions.push(A::EndViewerSession(reason));
                    }
                    if obs.net_running {
                        actions.push(A::StopNet);
                    }
                }
                return phase;
            };
            if !session_active && console_has_unlocked_user(obs.console_user) {
                // 모르는 사이 세션이 끝났다(상한 넘김 · 뷰어 끊김) — 원격이 풀었을 수 있는 데스크톱을 잠그고 쉰다. 이어 갈 세션이 없으니
                // 인계도 아니다
                actions.push(A::LockConsoleIfUnlocked { console_session: current_console });
                if obs.net_running {
                    actions.push(A::StopNet);
                }
                if handover_deadline_ms.is_some() {
                    actions.push(A::DeleteHandoverFile);
                }
                return LogonServicePhase::Resting;
            }
            return logon_service_step(resumed, obs, actions);
        }
    };
    let in_handover = handover_deadline.is_some();
    let remote_logon_pending = remote_logon_until.is_some_and(|until_ms| obs.now_ms < until_ms);
    // 뷰어 세션이 있는 동안 표시를 민다 — 끝난 뒤의 판정은 마지막 값을 들고 간다
    let remote_logon_mark = if session_active { Some(obs.now_ms + LOGON_REMOTE_LOGON_GRACE_MS) } else { remote_logon_until };

    // 받기를 끝내고 쉼으로 — 세션이 있었으면 사유를 붙여 끝내고, 규칙이 잠그라면 잠근다(§4.5 잠금 규칙). 인계 대기 · 원격 로그온으로 다시
    // 붙는 중은 원격이 푼 주인 데스크톱이 콘솔에 있다는 뜻이라 세션이 이미 끊겼어도 잠근다(인계 실패 → 잠금, §4.5 (1) 9)
    let lock_needed = |lock: bool| lock && (session_active || in_handover || remote_logon_pending) && console_has_unlocked_user(obs.console_user);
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
        if session_active || in_handover || remote_logon_pending {
            // 모름 = 전환 중. 여기서 끝내면 잠글 대상을 몰라 원격이 푼 데스크톱이 잠기지 않고 남는다(0.95.9 실기 — 끊긴 주인 세션 복귀에서
            // 4 → None → 3, 다음 판정은 쉼에서 "주인 · 풀림"을 보고 아무것도 안 했다) — 번호가 정해질 때까지 기다린다. 세션이 끝났어도
            // 원격 로그온 표시가 살아 있으면 같다
            return LogonServicePhase::ConsoleUnknown {
                console_session,
                handover_deadline_ms: handover_deadline,
                remote_logon_until_ms: if in_handover { None } else { remote_logon_mark },
                since_ms: obs.now_ms,
            };
        }
        if logon_console_is_ending(obs, console_session) {
            // 끝나는 콘솔이 새 로그온 화면으로 넘어가는 중이다(0.1 ~ 1초). 여기서 net 을 내렸다 새 번호에서 다시 띄우면 그사이 뷰어의 다이얼이
            // 빗나간다(0.96.9 실기: 새 콘솔 뒤 2.8초). 이 틈에 붙은 뷰어의 도우미 요청은 실행부가 쥔다 — 표시가 살아 있는 동안은
            // `logon_agent_launch_waits` 가 이 번호에 띄우지 않는다
            return phase;
        }
        // 이어 갈 세션도 잠글 책임도 없다 — 번호가 정해지면 쉼에서 다시 판정한다
        return stop_receiving(LogonServiceByeReason::ConsoleUserChanged, false, actions);
    };
    if current_console != console_session && !in_handover && matches!(obs.console_user, LogonConsoleUser::Owner { .. }) {
        // 끊긴 주인 세션으로 다시 로그온했다(§4.5 (5) — 콘솔 번호가 로그온 화면 세션에서 주인 세션으로 바뀐다). 같은 번호에서의 로그온과
        // 같게 본다 — 세션을 이어 간 채 새 번호에서 다시 판정해 인계 대기로 간다(세션이 없으면 쉼).
        // 잠김도 받는다: 다시 붙은 세션은 풀리기 전 0.07~0.14초 "주인 · 잠김"으로 보인다(0.95.10 실기 3/3) — 풀림만 받으면 옛 분기로
        // 떨어져 세션을 끝내고, 이어진 "풀림" 판정의 인계가 그 끝을 만나 실패로 잠갔다.
        // 원격 로그온 표시를 잇는다 — 풀리기 전에 세션이 끝나도 이어지는 "풀림"을 잠근다. 표시가 없으면 호스트 앞의 로그온이다
        return LogonServicePhase::Receiving { console_session: current_console, remote_logon_until_ms: remote_logon_mark };
    }
    if current_console != console_session && session_active && obs.agent_launch_held && !in_handover && obs.console_user == LogonConsoleUser::NoUser {
        // 끝나는 콘솔 · 전환 중이라 도우미를 쥐고 있던 세션이다(§4.3 끝나는 콘솔) — 옛 콘솔에 보여 준 것도 걷을 도우미도 없으니 끝내지 않고
        // 새 로그온 화면에서 이어 간다. 실행부가 이 번호에 도우미를 띄운다. 아래처럼 끝내고 다시 걸게 하면 뷰어가 옛 세션에 붙었다 넘어오던
        // 때와 같이 net 을 다시 띄우고 다이얼을 한 번 더 도는 몇 초가 든다(0.96.5 실기 약 3초). 다른 사용자 · 주인의 콘솔은 아래 갈래 그대로다
        return LogonServicePhase::Receiving { console_session: current_console, remote_logon_until_ms: remote_logon_mark };
    }
    if current_console != console_session {
        // 로그오프 → 새 로그온 화면 · 빠른 사용자 전환(§4.3). 받을 수 있으면 net 은 그대로 두고 세션만 끝낸 뒤 새 번호로 다시 판정한다.
        // 새 콘솔이 사용자 없는 로그온 화면이면 hostHandover 로 끝내 뷰어가 스스로 다시 걸게 한다 — 0.96.4 실기: 로그오프 Bye 를 받고
        // 1초 안에 다시 건 뷰어가 끝나는 옛 세션(서비스가 잠깐 받는다)에 붙었다가 consoleUserChanged 로 끝나 자동 재접속이 멈췄다.
        // 사유만 다르다 — 도우미 잠금은 "인계됨" 이벤트 없이는 사유와 무관하고(`logon_child_locks_at_session_end`, 이 갈래는 켜지 않는다),
        // 다시 건 접속은 받기 판정을 처음부터 거친다. 다른 사용자 · 인계 대기 중의 바뀜은 그대로 consoleUserChanged
        let reason = if !in_handover && obs.console_user == LogonConsoleUser::NoUser {
            LogonServiceByeReason::HostHandover
        } else {
            LogonServiceByeReason::ConsoleUserChanged
        };
        if session_active {
            actions.push(A::EndViewerSession(reason));
        }
        if lock_needed(true) {
            actions.push(A::LockConsoleIfUnlocked { console_session: current_console });
        }
        if in_handover {
            actions.push(A::DeleteHandoverFile);
        }
        // 새 로그온 화면이면 원격 로그온 표시를 잇는다(로그온 화면을 보던 세션을 방금 끝냈다). 풀린 사용자는 위에서 이미 잠갔고 다른
        // 사용자 · 인계 대기는 곧 쉼이라 표시가 필요 없다 — 이으면 다음 단계가 한 번 더 잠근다
        let remote_logon_until_ms = if !in_handover && obs.console_user == LogonConsoleUser::NoUser { remote_logon_mark } else { None };
        return LogonServicePhase::Receiving { console_session: current_console, remote_logon_until_ms };
    }
    if matches!(obs.console_user, LogonConsoleUser::OtherUser { .. }) {
        // 임대보다 먼저 거른다 — 같은 판정에 주인 GUI 의 요청이 와 있으면 임대 분기가 다른 사용자의 풀린 콘솔을 잠그지 않고 뷰어를
        // hostHandover 로(자동 재접속까지) 넘겼다. 임대는 쉼에서 잠금 깃발 없이 준다
        return stop_receiving(LogonServiceByeReason::ConsoleUserChanged, true, actions);
    }

    if obs.lease != LogonLeaseState::Free {
        // 다시 붙는 중에 세션 없이 풀린 주인 데스크톱도 뷰어가 끊긴 인계 대기와 같다 — 잠그고, 임대는 쉼에서 잠금 깃발 없이 준다
        let remote_logon_left = remote_logon_pending && !session_active && console_has_unlocked_user(obs.console_user);
        if (in_handover && !session_active && !viewer_released) || remote_logon_left {
            // 뷰어가 이미 끊겼다 = 인계 실패. 도우미는 "인계됨" 없이 끝났으니 스스로 잠갔다 — 서비스는 뒤를 받친다.
            // 임대는 쉼에서 다시 판정할 때 잠금 깃발 없이 준다
            return stop_receiving(LogonServiceByeReason::HostHandover, true, actions);
        }
        // 인계 대기에 들어가기 전에 주인 GUI 가 먼저 임대를 청한 경우도 인계다 — 끊긴 주인 세션 복귀에서는 GUI 가 이미 떠 있어 콘솔이 되는
        // 순간(3초 감시) 청하므로 서비스가 "주인 · 풀림"을 처음 보는 판정에 임대 요청이 같이 와 있을 수 있다
        // 끝나는 콘솔에서 도우미를 쥔 채 기다리던 세션은 인계가 아니다(§4.3) — 본 화면이 없고, 이 데스크톱은 주인이 직접 풀어 둔 것이다
        // (로그오프가 취소돼 주인이 앱을 다시 켰다). "인계됨"도 잠금 깃발도 없이 끝낸다: 깃발을 달면 PC 앞의 주인이 쓰던 세션이 그 뷰어가
        // 떠날 때 잠긴다. 다시 건 뷰어를 받을지는 사용자 앱의 정책이 정한다
        let waited_on_ending_console =
            session_active && obs.logon_agent_session.is_none() && obs.ending_console.is_some_and(|ending| ending.session == console_session);
        let owner_asked_first =
            obs.lease == LogonLeaseState::Requested && obs.console_user == (LogonConsoleUser::Owner { locked: false }) && !waited_on_ending_console;
        let handing_over = session_active && (in_handover || owner_asked_first);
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
        // 뷰어를 이미 넘긴 인계 대기도 인계 성공이다 — 넘길 세션 · "인계됨"을 받을 도우미는 없어도 원격이 푼 데스크톱이라 잠금 깃발을 단다.
        // 다시 붙는 중(아직 잠김)에 온 요청도 곧 원격이 푼 데스크톱이 되니 깃발을 단다
        let lock_lease = handing_over || viewer_released || remote_logon_pending;
        if obs.lease == LogonLeaseState::Requested {
            actions.push(A::GrantLease {
                lock_on_session_end: lock_lease,
                lock_if_no_session_within_ms: lock_lease.then_some(LOGON_HANDOVER_RECONNECT_LOCK_MS),
            });
        }
        return LogonServicePhase::Resting;
    }

    match (obs.console_user, handover_deadline) {
        (LogonConsoleUser::Owner { locked }, Some(deadline_ms)) => {
            if viewer_released && obs.now_ms < deadline_ms {
                // 임대(위) · 기한만 끝을 정한다. 주인이 다시 잠가도 기다린다(세션이 있는 인계 대기와 같다)
                if obs.net_running {
                    actions.push(A::StopNet);
                }
                return phase;
            }
            if session_active && obs.now_ms < deadline_ms {
                if !locked && obs.logon_agent_session.is_some_and(|agent_session| agent_session != console_session) {
                    // 도우미가 사라지는 옛 로그온 화면 세션에 있다(끊긴 주인 세션 복귀 — 0.95.11 실기: 인계 대기 0.3~0.4초 뒤 도우미가 끝나
                    // net 이 captureFailed 로 끝냈고 뷰어는 다시 붙지 않았다). 그 세션은 더 보여 줄 것이 없으니 뷰어를 지금 hostHandover 로
                    // 넘기고 net 을 내린 채 GUI 의 임대를 기다린다. 도우미가 끝나기를 기다리지 않는다 — 기다리는 사이 뷰어가 스스로 끊기면
                    // 그것과 도우미 소멸을 가를 수 없다(뷰어 끊김은 아래 실패 잠금)
                    actions.extend([A::EndViewerSession(LogonServiceByeReason::HostHandover), A::StopNet]);
                    return LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released: true };
                }
                return phase;
            }
            // 기한 넘김 · 뷰어 끊김 · net 죽음 — 인계 실패는 Bye{hostHandover} 로 끝내고 잠근 뒤 쉼(§4.5 (1) 9)
            stop_receiving(LogonServiceByeReason::HostHandover, true, actions)
        }
        // 다른 사용자는 임대 분기 앞에서 걸렀다 — 여기 오지 않지만 같은 처리로 둔다
        (LogonConsoleUser::NoUser, Some(_)) | (LogonConsoleUser::OtherUser { .. }, _) => stop_receiving(LogonServiceByeReason::ConsoleUserChanged, true, actions),
        (LogonConsoleUser::Owner { locked: false }, None) => {
            // 끝나는 콘솔(§4.3 — 직접 로그온한 주인 세션은 세션 끝 잠금이 없어 로그오프 내내 "주인 · 풀림"이다). 주인 GUI 가 끝난다고 알린
            // 세션이고 이 뷰어 세션에 도우미를 띄운 적이 없으면(실행부가 쥐고 있다 — 본 화면도 걷을 도우미도 없다) 인계가 아니다
            let nothing_shown = !session_active || obs.logon_agent_session.is_none();
            if let Some(ending) = obs.ending_console.filter(|ending| ending.session == console_session && nothing_shown) {
                if obs.now_ms < ending.until_ms && !remote_logon_pending {
                    if !obs.net_running {
                        actions.extend([A::ApplyRevokeQueue, A::StartNet]);
                    }
                    // 원격 로그온 표시는 밀지 않는다 — 쥔 세션은 암호를 칠 화면을 본 적이 없다. 로그오프가 취소되면 이 데스크톱은 주인이
                    // 직접 푼 것이다
                    return LogonServicePhase::Receiving { console_session, remote_logon_until_ms: remote_logon_until };
                }
                if session_active {
                    // 기한이 지났다 — 로그오프가 취소됐거나 1분을 넘긴다. 암호를 친 적 없는 뷰어를 주인의 풀린 데스크톱으로 넘기지 않는다
                    // (인계 대기는 주인 앱을 띄워 넘긴다): 인계 Bye 로 끝내 다시 걸게 하고, 붙어 있던 원격이 있었으니 잠근다. 다시 건
                    // 뷰어는 잠긴 화면 · 새 로그온 화면에 닿아 암호를 친다
                    return stop_receiving(LogonServiceByeReason::HostHandover, true, actions);
                }
            }
            if !session_active {
                // 호스트 앞의 사람이 로그온(§4.5 (4)) — 인계할 세션이 없다. 원격 로그온으로 다시 붙는 중이었으면 원격이 푼 데스크톱이라
                // 잠근다(lock_needed 가 표시 기한을 본다)
                return stop_receiving(LogonServiceByeReason::ConsoleUserChanged, true, actions);
            }
            let deadline_ms = obs.now_ms + LOGON_HANDOVER_DEADLINE_MS;
            actions.extend([A::WriteHandoverFile { console_session, deadline_ms }, A::LaunchOwnerApp { console_session }]);
            LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released: false }
        }
        (LogonConsoleUser::Owner { locked: true }, None) if !obs.locked_owner_session_receivable => {
            stop_receiving(LogonServiceByeReason::ConsoleUserChanged, false, actions)
        }
        (LogonConsoleUser::Owner { locked: true } | LogonConsoleUser::NoUser, None) => {
            if !obs.net_running {
                // net 이 죽었다 — 다시 띄운다(빠른 실패 제한은 실행부 몫, §4.3)
                actions.extend([A::ApplyRevokeQueue, A::StartNet]);
            }
            // 원격이 암호를 칠 수 있는 화면이다 — 세션이 있으면 원격 로그온 표시를 민다
            LogonServicePhase::Receiving { console_session, remote_logon_until_ms: remote_logon_mark }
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

/// 끝나는 콘솔 — 그 세션의 주인 GUI 가 임대를 놓기 직전에 알렸다(`LogonLeaseRequest::SessionEnding`). `until_ms` 뒤에는 믿지 않는다:
/// 로그오프가 취소되면 세션은 살아 있다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogonEndingConsole {
    pub session: u32,
    pub until_ms: u64,
}

/// 그 콘솔이 끝나는 중인가 — 주인 GUI 의 알림이 그 번호의 것이고 기한 안이다.
fn logon_console_is_ending(obs: &LogonServiceObservation, console_session: u32) -> bool {
    obs.ending_console.is_some_and(|ending| ending.session == console_session && obs.now_ms < ending.until_ms)
}

/// 뷰어 세션이 청한 도우미를 지금 띄우지 않고 쥐는가(§4.3 끝나는 콘솔). 띄울 콘솔을 모르거나(전환 중) 그 콘솔이 끝나는 중이면 쥔다 —
/// 끝나는 세션에 띄운 도우미는 몇 초 뒤 세션과 함께 걷히고, 뷰어는 그 화면에 붙었다가 새 로그온 화면이 선 뒤 다시 걸어야 했다
/// (0.96.5 ~ 0.96.7 실기). 쥐는 동안 뷰어의 연결은 살아 있고, 새 콘솔이 서면 거기에 띄운다.
pub fn logon_agent_launch_waits(launch_console: Option<u32>, ending: Option<LogonEndingConsole>, now_ms: u64) -> bool {
    match launch_console {
        None => true,
        Some(console) => ending.is_some_and(|ending| ending.session == console && now_ms < ending.until_ms),
    }
}

/// 도우미 요청(쥐고 있던 것 · 방금 온 것)을 지금 띄워도 되는가. `console_user` = 마지막 판정이 본 콘솔 사용자.
/// - 인계 대기에서는 띄우지 않는다 — 콘솔이 주인의 풀린 데스크톱이고 주인 확인이 켜져 있어, 거기 뜬 도우미는 그 데스크톱을 곧바로 보낸다.
///   쥔 뷰어는 아무 화면도 보지 않았고 암호를 친 적도 없다(콘솔이 바뀌는 틈에 들어온 접속은 전에는 "콘솔 모름"으로 거절됐다). 그 세션은
///   주인 앱의 임대(인계)나 인계 기한이 끝낸다.
/// - 도우미가 떠도 되는 화면은 로그온 화면과 잠긴 주인 화면뿐이다. 끝나는 콘솔의 "주인 · 풀림"을 받는 동안 쥐는 기한이 넘어가는 순간,
///   판정(아직 기한 안)과 띄우기(기한 지남)가 시계를 따로 읽으면 도우미가 풀린 데스크톱에 먼저 뜨고, 다음 판정은 도우미가 뜬 세션으로
///   보아 인계 대기로 간다(검토 2026-12-28). 풀린 콘솔에서 쥔 세션은 판정이 끝낸다 — 여기서 띄우지 않는다.
pub fn logon_held_agent_may_start(phase: LogonServicePhase, console_user: LogonConsoleUser) -> bool {
    !matches!(phase, LogonServicePhase::HandoverPending { .. }) && matches!(console_user, LogonConsoleUser::NoUser | LogonConsoleUser::Owner { locked: true })
}

/// 주인 확인이 켜질 때 net 에 "이 세션이 사용자 데스크톱에 닿았다"를 알리는가 — net 은 그것으로 로그온 화면 15분 시계를 멈춘다(§4.6).
/// 도우미를 쥔 세션은 닿은 화면이 없다: 끝나는 주인 콘솔에서 켜진 표시를 들고 새 로그온 화면으로 넘어가면 그 세션은 시계 없이 로그온 화면에
/// 머문다.
pub fn logon_owner_confirmed_reaches_net(agent_launch_held: bool) -> bool {
    !agent_launch_held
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
            logon_agent_session: None,
            agent_launch_held: false,
            ending_console: None,
            locked_owner_session_receivable: true,
            now_ms: T0,
        }
    }

    fn receiving() -> LogonServicePhase {
        LogonServicePhase::Receiving { console_session: CONSOLE, remote_logon_until_ms: None }
    }

    /// 받는 중 뷰어 세션이 로그온 화면 · 잠긴 주인 화면을 본 판정(T0) 뒤의 받음 — 원격 로그온 표시가 실린다.
    fn marked_receiving() -> LogonServicePhase {
        LogonServicePhase::Receiving { console_session: CONSOLE, remote_logon_until_ms: Some(T0 + LOGON_REMOTE_LOGON_GRACE_MS) }
    }

    fn handover() -> LogonServicePhase {
        LogonServicePhase::HandoverPending { console_session: CONSOLE, deadline_ms: T0 + LOGON_HANDOVER_DEADLINE_MS, viewer_released: false }
    }

    fn unknown(handover_deadline_ms: Option<u64>) -> LogonServicePhase {
        LogonServicePhase::ConsoleUnknown { console_session: CONSOLE, handover_deadline_ms, remote_logon_until_ms: None, since_ms: T0 }
    }

    fn running(mut o: LogonServiceObservation, viewer: bool) -> LogonServiceObservation {
        o.net_running = true;
        o.viewer_session_active = viewer;
        o
    }

    /// 실행부가 동작을 다 했다고 친 다음 관찰 — `decide_logon_service` 의 고정점 루프가 스스로 반영하는 것과 같은 것만 바꾼다.
    fn observation_after(mut o: LogonServiceObservation, actions: &[LogonServiceAction]) -> LogonServiceObservation {
        for action in actions {
            match action {
                A::StartNet => {
                    o.net_running = true;
                    o.viewer_session_active = false;
                }
                A::StopNet => {
                    o.net_running = false;
                    o.viewer_session_active = false;
                }
                A::EndViewerSession(_) => o.viewer_session_active = false,
                A::GrantLease { .. } => o.lease = LogonLeaseState::Held,
                _ => {}
            }
        }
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
            (NO_USER, true, marked_receiving(), vec![]),
            (OWNER_LOCKED, false, receiving(), vec![]),
            (OWNER_LOCKED, true, marked_receiving(), vec![]),
            // 호스트 앞에서 로그온 — 세션이 없으니 바로 쉼(§4.5 (4))
            (OWNER_UNLOCKED, false, LogonServicePhase::Resting, vec![A::StopNet]),
            // 원격이 로그온 · 잠금 해제 — 인계 대기(§4.5 (1) 5 · 6)
            (
                OWNER_UNLOCKED,
                true,
                LogonServicePhase::HandoverPending { console_session: CONSOLE, deadline_ms: deadline, viewer_released: false },
                vec![A::WriteHandoverFile { console_session: CONSOLE, deadline_ms: deadline }, A::LaunchOwnerApp { console_session: CONSOLE }],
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
        let released_handover = released(CONSOLE, T0 + LOGON_HANDOVER_DEADLINE_MS);
        for phase in [LogonServicePhase::Resting, receiving(), handover(), released_handover, unknown(None), unknown(Some(T0 + LOGON_HANDOVER_DEADLINE_MS))] {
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
            A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) },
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
                    if !in_handover && user == OWNER_UNLOCKED {
                        // 끊긴 주인 세션 복귀(§4.5 (5)) — 같은 번호의 로그온처럼 세션이 있으면 인계 대기, 없으면 쉼
                        let deadline_ms = T0 + LOGON_HANDOVER_DEADLINE_MS;
                        let expected = if viewer {
                            (
                                LogonServicePhase::HandoverPending { console_session: NEW, deadline_ms, viewer_released: false },
                                vec![A::WriteHandoverFile { console_session: NEW, deadline_ms }, A::LaunchOwnerApp { console_session: NEW }],
                            )
                        } else {
                            (LogonServicePhase::Resting, vec![A::StopNet])
                        };
                        assert_eq!((decision.next, decision.actions), expected, "{phase:?} × 세션 {viewer} × {user:?}");
                        continue;
                    }
                    if !in_handover && user == OWNER_LOCKED {
                        // 다시 붙은 주인 세션은 풀리기 전 잠깐 잠김으로 보인다 — 세션을 끝내지 않고 새 번호에서 이어 간다
                        assert_eq!(
                            (decision.next, decision.actions.as_slice()),
                            (LogonServicePhase::Receiving { console_session: NEW, remote_logon_until_ms: viewer.then_some(T0 + LOGON_REMOTE_LOGON_GRACE_MS) }, &[][..]),
                            "{phase:?} × 세션 {viewer} × {user:?}"
                        );
                        continue;
                    }
                    let mut expected = Vec::new();
                    if viewer {
                        // 사용자 없는 새 로그온 화면(인계 대기 아님)만 hostHandover — 뷰어가 다시 걸어 새 세션에 닿는다(0.96.4 실기 나2)
                        let reason = match (in_handover, user) {
                            (false, NO_USER) => R::HostHandover,
                            (false, OTHER_UNLOCKED) | (true, _) => R::ConsoleUserChanged,
                            other => unreachable!("{other:?}"),
                        };
                        expected.push(A::EndViewerSession(reason));
                    }
                    if (viewer || in_handover) && console_has_unlocked_user(user) {
                        expected.push(A::LockConsoleIfUnlocked { console_session: NEW });
                    }
                    if in_handover {
                        expected.push(A::DeleteHandoverFile);
                    }
                    let next = match user {
                        NO_USER | OWNER_LOCKED => LogonServicePhase::Receiving {
                            console_session: NEW,
                            remote_logon_until_ms: (viewer && !in_handover && user == NO_USER).then_some(T0 + LOGON_REMOTE_LOGON_GRACE_MS),
                        },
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

    /// 끝나는 콘솔(§4.3): 주인 GUI 가 로그오프를 알린 세션에서는 서비스가 뷰어 세션의 도우미를 띄우지 않고 쥔다. 콘솔이 새 로그온 화면으로
    /// 넘어가면 그 세션을 끝내지 않고 이어 간다 — 끝내면 뷰어가 다시 걸어야 한다(옛 세션에 붙었다 넘어오던 때와 같은 몇 초).
    #[test]
    fn a_session_whose_agent_is_held_follows_the_console_to_the_new_logon_screen() {
        const NEW: u32 = 3;
        let held = |console_session: Option<u32>, user: LogonConsoleUser, now_ms: u64| LogonServiceObservation { agent_launch_held: true, ..at(console_session, user, now_ms) };
        let mark = |now_ms: u64| Some(now_ms + LOGON_REMOTE_LOGON_GRACE_MS);

        // 끝나는 세션은 "주인 · 잠김"으로 보인다(0.96.6 실기) — 받는 중 그대로
        let ending = decide_logon_service(receiving(), &held(Some(CONSOLE), OWNER_LOCKED, T0));
        assert_eq!((ending.next, ending.actions.as_slice()), (LogonServicePhase::Receiving { console_session: CONSOLE, remote_logon_until_ms: mark(T0) }, &[][..]));

        // 곧바로 새 번호 — 세션을 끝내지 않는다
        let moved = decide_logon_service(ending.next, &held(Some(NEW), NO_USER, T0 + 7_000));
        assert_eq!((moved.next, moved.actions.as_slice()), (LogonServicePhase::Receiving { console_session: NEW, remote_logon_until_ms: mark(T0 + 7_000) }, &[][..]));

        // 번호 사이의 모름(0.1초 남짓)을 거쳐도 같다
        let gap = decide_logon_service(ending.next, &held(None, NO_USER, T0 + 6_900));
        assert!(matches!(gap.next, LogonServicePhase::ConsoleUnknown { console_session: CONSOLE, handover_deadline_ms: None, .. }), "{:?}", gap.next);
        assert_eq!(gap.actions, vec![]);
        let settled = decide_logon_service(gap.next, &held(Some(NEW), NO_USER, T0 + 7_000));
        assert_eq!((settled.next, settled.actions.as_slice()), (LogonServicePhase::Receiving { console_session: NEW, remote_logon_until_ms: mark(T0 + 7_000) }, &[][..]));

        // 도우미가 이미 뜬 세션(쥐지 않음)은 지금처럼 hostHandover 로 끝내 뷰어가 다시 걸게 한다 — 도우미가 옛 세션에 있다
        let launched = decide_logon_service(ending.next, &at(Some(NEW), NO_USER, T0 + 7_000));
        assert_eq!(launched.actions, vec![A::EndViewerSession(R::HostHandover)]);

        // 새 콘솔이 다른 사용자면 쥔 세션도 끝낸다 — 그 사용자의 화면을 보여 줄 수 없다
        let other = decide_logon_service(ending.next, &held(Some(NEW), OTHER_UNLOCKED, T0 + 7_000));
        assert_eq!((other.next, other.actions), (LogonServicePhase::Resting, vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: NEW }, A::StopNet]));

        // 인계 대기 중의 번호 바뀜은 쥔 세션이어도 인계 실패다
        let in_handover = decide_logon_service(handover(), &held(Some(NEW), NO_USER, T0 + 7_000));
        assert_eq!(in_handover.actions, vec![A::EndViewerSession(R::ConsoleUserChanged), A::DeleteHandoverFile]);
    }

    fn ending(until_ms: u64) -> Option<LogonEndingConsole> {
        Some(LogonEndingConsole { session: CONSOLE, until_ms })
    }

    /// 끝나는 콘솔(§4.3) — 직접 로그온한 주인 세션은 세션 끝 잠금이 없어 로그오프 내내 "주인 · 풀림"이다(0.96.9 실기: 서비스가 사용자가
    /// 사라진 뒤에야 받기를 시작해 뷰어가 닿기 전에 콘솔이 넘어갔다). 주인 GUI 의 알림이 살아 있는 동안에는 그 콘솔에서도 받기를 시작하되,
    /// 그 데스크톱은 아무에게도 보내지 않는다 — 주인 확인을 켜지 않고, 인계 대기로 가지 않고, 잠그지 않는다.
    #[test]
    fn an_ending_owner_console_is_received_while_its_owner_is_still_unlocked() {
        let until = T0 + 60_000;
        let told = |user: LogonConsoleUser, now_ms: u64| LogonServiceObservation { ending_console: ending(until), now_ms, ..obs(user) };
        let start = vec![A::ApplyRevokeQueue, A::StartNet];

        // 쉼 → 받음: 임대가 풀린 뒤, 표시가 이 콘솔의 것이고 기한 안일 때만
        let d = decide_logon_service(LogonServicePhase::Resting, &told(OWNER_UNLOCKED, T0));
        assert_eq!((d.next, d.actions, d.owner_confirmed), (receiving(), start.clone(), false));
        let grant_plain = A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None };
        let stays_resting: Vec<(&str, LogonServiceObservation, Vec<A>)> = vec![
            ("주인 앱이 아직 임대를 쥐고 있다", LogonServiceObservation { lease: LogonLeaseState::Held, ..told(OWNER_UNLOCKED, T0) }, vec![]),
            ("주인 앱이 임대를 다시 청했다", LogonServiceObservation { lease: LogonLeaseState::Requested, ..told(OWNER_UNLOCKED, T0) }, vec![grant_plain]),
            ("기한이 지났다", told(OWNER_UNLOCKED, until), vec![]),
            ("다른 세션의 표시", LogonServiceObservation { ending_console: Some(LogonEndingConsole { session: CONSOLE + 1, until_ms: until }), ..obs(OWNER_UNLOCKED) }, vec![]),
            ("다른 사용자의 콘솔", told(OTHER_UNLOCKED, T0), vec![]),
        ];
        for (name, o, actions) in stays_resting {
            let d = decide_logon_service(LogonServicePhase::Resting, &o);
            assert_eq!((d.next, d.actions, d.owner_confirmed), (LogonServicePhase::Resting, actions, false), "{name}");
        }

        // 받는 중: 세션 없음 · 도우미를 쥔 세션 · 도우미 요청이 아직 오지 않은 세션 — 그대로 받는다. 원격 로그온 표시도 밀지 않는다
        for (viewer, held) in [(false, false), (true, true), (true, false)] {
            let o = LogonServiceObservation { agent_launch_held: held, ..running(told(OWNER_UNLOCKED, T0 + 3_000), viewer) };
            let d = decide_logon_service(receiving(), &o);
            assert_eq!((d.next, d.actions.as_slice(), d.owner_confirmed, d.handover_outcome), (receiving(), &[][..], false, None), "세션 {viewer} · 쥠 {held}");
        }
        // net 이 죽었으면 다시 띄운다
        let d = decide_logon_service(receiving(), &told(OWNER_UNLOCKED, T0 + 3_000));
        assert_eq!((d.next, d.actions), (receiving(), start));

        // 도우미가 이미 뜬 세션(원격이 잠금 화면에서 풀었다)은 표시가 있어도 인계 대기다
        let launched = LogonServiceObservation { logon_agent_session: Some(CONSOLE), ..running(told(OWNER_UNLOCKED, T0 + 3_000), true) };
        let d = decide_logon_service(receiving(), &launched);
        assert!(matches!(d.next, LogonServicePhase::HandoverPending { console_session: CONSOLE, viewer_released: false, .. }), "{:?}", d.next);
        assert!(d.owner_confirmed);

        // 원격 로그온 표시가 살아 있는 풀림은 원격이 친 암호의 결과다 — 먼저 잠근다(쥔 세션은 넘기지 않고 끝낸다). 그 뒤 새 net 으로 받기를
        // 다시 시작한다: 잠그면 콘솔은 로그온 화면으로 넘어간다
        let relock = vec![A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::ApplyRevokeQueue, A::StartNet];
        let d = decide_logon_service(marked_receiving(), &running(told(OWNER_UNLOCKED, T0 + 3_000), false));
        assert_eq!((d.next, d.actions, d.owner_confirmed), (receiving(), relock.clone(), false));
        let d = decide_logon_service(marked_receiving(), &running(told(OWNER_UNLOCKED, T0 + 3_000), true));
        assert_eq!((d.next, d.actions, d.owner_confirmed), (receiving(), [vec![A::EndViewerSession(R::HostHandover)], relock].concat(), false));

        // 쉼인데 net 이 떠 있으면(있을 수 없는 관찰) 그 net 을 이어받지 않는다 — 내리고 새로 띄운다
        let d = decide_logon_service(LogonServicePhase::Resting, &LogonServiceObservation { logon_agent_session: Some(CONSOLE), ..running(told(OWNER_UNLOCKED, T0), true) });
        assert_eq!((d.next, d.actions, d.owner_confirmed), (receiving(), vec![A::StopNet, A::ApplyRevokeQueue, A::StartNet], false));

        // 그사이 주인 앱이 임대를 청하면(로그오프가 취소됐다) 표시 없는 콘솔과 같다 — 세션이 없으면 잠금 깃발 없는 임대
        let asked = LogonServiceObservation { lease: LogonLeaseState::Requested, ..running(told(OWNER_UNLOCKED, T0 + 3_000), false) };
        let d = decide_logon_service(receiving(), &asked);
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet, grant_plain]));
        // 도우미를 쥔 채 기다리던 뷰어가 있어도 인계가 아니다 — "인계됨" · 잠금 깃발 없이 끝내 다시 걸게 한다(기한이 지난 표시도 같다).
        // 깃발을 달면 PC 앞의 주인이 쓰던 세션이 그 뷰어가 떠날 때 잠긴다
        for now_ms in [T0 + 3_000, until] {
            let asked_while_held = LogonServiceObservation { lease: LogonLeaseState::Requested, agent_launch_held: true, ..running(told(OWNER_UNLOCKED, now_ms), true) };
            let d = decide_logon_service(receiving(), &asked_while_held);
            assert_eq!(
                (d.next, d.actions, d.handover_outcome),
                (LogonServicePhase::Resting, vec![A::EndViewerSession(R::HostHandover), A::StopNet, grant_plain], None),
                "{now_ms}"
            );
        }
        // 표시가 없는 콘솔의 같은 관찰은 지금까지처럼 인계다(끊긴 주인 세션 복귀에서 GUI 가 먼저 청한 경우)
        let asked_plain = LogonServiceObservation { ending_console: None, lease: LogonLeaseState::Requested, agent_launch_held: true, ..running(told(OWNER_UNLOCKED, T0), true) };
        let d = decide_logon_service(receiving(), &asked_plain);
        assert_eq!(d.handover_outcome, Some(LogonHandoverOutcome::Succeeded));
        assert!(d.actions.contains(&A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) }), "{:?}", d.actions);
    }

    /// 콘솔 번호를 너무 오래 모르면 세션을 끝낸다 — 도우미를 쥔 세션(본 화면이 없다)은 다시 걸게, 도우미가 뜬 세션은 지금처럼 멈추게.
    #[test]
    fn a_long_unknown_console_lets_a_held_viewer_redial() {
        let long_unknown = LogonServicePhase::ConsoleUnknown { console_session: CONSOLE, handover_deadline_ms: None, remote_logon_until_ms: None, since_ms: T0 };
        let seen = |held: bool| LogonServiceObservation { console_session: None, agent_launch_held: held, now_ms: T0 + LOGON_CONSOLE_UNKNOWN_GRACE_MS, ..running(obs(NO_USER), true) };
        let d = decide_logon_service(long_unknown, &seen(true));
        assert_eq!((d.next, d.actions), (long_unknown, vec![A::EndViewerSession(R::HostHandover), A::StopNet]));
        let d = decide_logon_service(long_unknown, &seen(false));
        assert_eq!((d.next, d.actions), (long_unknown, vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet]));
    }

    /// 끝나는 콘솔이 새 로그온 화면으로 넘어가는 동안(사용자 사라짐 → 번호 모름 → 새 번호) net 을 한 번도 내리지 않는다 — 내렸다 다시 띄우는
    /// 1초 남짓에 뷰어의 다이얼이 빗나갔다(0.96.9 실기: 새 콘솔 뒤 2.8초).
    #[test]
    fn an_ending_console_keeps_the_net_until_the_new_logon_screen() {
        const NEW: u32 = 3;
        let until = T0 + 60_000;
        let seen = |console_session: Option<u32>, user: LogonConsoleUser, viewer: bool, now_ms: u64| LogonServiceObservation {
            console_session,
            ending_console: ending(until),
            agent_launch_held: viewer,
            now_ms,
            ..running(obs(user), viewer)
        };
        let mark = |now_ms: u64| Some(now_ms + LOGON_REMOTE_LOGON_GRACE_MS);

        // 뷰어가 아직 닿지 않았다: 주인 · 풀림 → 사용자 사라짐 → 모름
        let mut phase = receiving();
        for o in [seen(Some(CONSOLE), OWNER_UNLOCKED, false, T0), seen(Some(CONSOLE), NO_USER, false, T0 + 1_500), seen(None, NO_USER, false, T0 + 1_650)] {
            let d = decide_logon_service(phase, &o);
            assert_eq!((d.next, d.actions.as_slice(), d.owner_confirmed), (receiving(), &[][..], false), "{o:?}");
            phase = d.next;
        }
        // 새 번호 — 실행부가 넘어간 콘솔의 표시를 지운다. 여기서 붙는 뷰어의 도우미는 곧바로 뜬다
        let moved = LogonServiceObservation { ending_console: None, ..seen(Some(NEW), NO_USER, false, T0 + 2_700) };
        let d = decide_logon_service(phase, &moved);
        assert_eq!((d.next, d.actions.as_slice()), (LogonServicePhase::Receiving { console_session: NEW, remote_logon_until_ms: None }, &[][..]));

        // 뷰어가 먼저 닿아 도우미를 쥐고 있다: 모름은 "콘솔 모름"으로 지나고 새 번호에서 이어진다 — 끝내는 동작이 하나도 없다
        let held_unlocked = decide_logon_service(receiving(), &seen(Some(CONSOLE), OWNER_UNLOCKED, true, T0 + 3_000));
        assert_eq!((held_unlocked.next, held_unlocked.actions.as_slice()), (receiving(), &[][..]));
        let gone = decide_logon_service(held_unlocked.next, &seen(Some(CONSOLE), NO_USER, true, T0 + 4_000));
        assert_eq!((gone.next, gone.actions.as_slice()), (LogonServicePhase::Receiving { console_session: CONSOLE, remote_logon_until_ms: mark(T0 + 4_000) }, &[][..]));
        let gap = decide_logon_service(gone.next, &seen(None, NO_USER, true, T0 + 4_100));
        assert!(matches!(gap.next, LogonServicePhase::ConsoleUnknown { console_session: CONSOLE, handover_deadline_ms: None, .. }), "{:?}", gap.next);
        assert_eq!(gap.actions, vec![]);
        let settled = decide_logon_service(gap.next, &LogonServiceObservation { ending_console: None, ..seen(Some(NEW), NO_USER, true, T0 + 4_300) });
        assert_eq!((settled.next, settled.actions.as_slice()), (LogonServicePhase::Receiving { console_session: NEW, remote_logon_until_ms: mark(T0 + 4_300) }, &[][..]));

        // 표시가 없거나 · 기한이 지났거나 · 다른 세션의 것이면 지금까지처럼 모름에서 net 을 내린다
        for ending_console in [None, ending(T0 + 1_650), Some(LogonEndingConsole { session: NEW, until_ms: until })] {
            let d = decide_logon_service(receiving(), &LogonServiceObservation { ending_console, ..seen(None, NO_USER, false, T0 + 1_650) });
            assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]), "{ending_console:?}");
        }
    }

    /// 쥐는 기한(1분)이 지나도 끝나는 콘솔이 "주인 · 풀림"이면 로그오프가 취소됐거나 아주 길다. 붙어 있던 뷰어를 주인의 풀린 데스크톱으로
    /// 넘기지 않는다(인계 대기는 주인 앱을 띄워 넘긴다 — 그 뷰어는 암호를 친 적이 없다): 인계 Bye 로 끝내 다시 걸게 하고 잠근다.
    #[test]
    fn an_ending_console_past_its_hold_ends_the_waiting_viewer_and_locks() {
        let until = T0 + 60_000;
        let past = |viewer: bool| LogonServiceObservation { ending_console: ending(until), agent_launch_held: viewer, now_ms: until, ..running(obs(OWNER_UNLOCKED), viewer) };

        let d = decide_logon_service(receiving(), &past(true));
        assert_eq!(
            (d.next, d.actions, d.owner_confirmed, d.handover_outcome),
            (LogonServicePhase::Resting, vec![A::EndViewerSession(R::HostHandover), A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet], false, None)
        );
        // 붙은 뷰어가 없었으면 net 만 내린다 — 주인이 직접 푼 데스크톱이라 잠그지 않는다
        let d = decide_logon_service(receiving(), &past(false));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        // 표시가 없는 콘솔(실행부는 주인 앱이 임대를 다시 쥐면 표시를 지운다)에서 쥔 세션이 풀린 주인을 만나면 지금까지처럼 인계 대기다
        let d = decide_logon_service(receiving(), &LogonServiceObservation { ending_console: None, ..past(true) });
        assert!(matches!(d.next, LogonServicePhase::HandoverPending { console_session: CONSOLE, viewer_released: false, .. }), "{:?}", d.next);
    }

    #[test]
    fn an_agent_launch_waits_for_an_ending_or_unknown_console_only() {
        let ending = Some(LogonEndingConsole { session: CONSOLE, until_ms: T0 + 60_000 });
        // 띄울 콘솔을 모른다(전환 중) — 표시가 없어도 쥔다
        assert!(logon_agent_launch_waits(None, None, T0));
        assert!(logon_agent_launch_waits(None, ending, T0));
        // 표시가 없으면 곧바로 띄운다(지금까지의 길)
        assert!(!logon_agent_launch_waits(Some(CONSOLE), None, T0));
        // 끝나는 콘솔이면 쥔다 — 기한까지만(로그오프가 취소됐으면 세션은 살아 있다)
        assert!(logon_agent_launch_waits(Some(CONSOLE), ending, T0));
        assert!(logon_agent_launch_waits(Some(CONSOLE), ending, T0 + 59_999));
        assert!(!logon_agent_launch_waits(Some(CONSOLE), ending, T0 + 60_000));
        // 콘솔이 새 번호로 넘어갔다 — 거기에 띄운다
        assert!(!logon_agent_launch_waits(Some(CONSOLE + 1), ending, T0));
    }

    /// 쥔 요청은 로그온 화면 · 잠긴 주인 화면(받는 중)에서만 풀린다 — 주인의 풀린 데스크톱(인계 대기)에는 띄우지 않고, 쥔 동안에는 net 의
    /// 로그온 화면 시계를 멈추지 않는다.
    #[test]
    fn a_held_agent_starts_only_while_receiving_and_does_not_stop_the_logon_screen_clock() {
        for user in [NO_USER, OWNER_LOCKED] {
            assert!(logon_held_agent_may_start(receiving(), user));
            assert!(logon_held_agent_may_start(marked_receiving(), user));
            assert!(!logon_held_agent_may_start(handover(), user));
            assert!(!logon_held_agent_may_start(LogonServicePhase::HandoverPending { console_session: CONSOLE, deadline_ms: T0, viewer_released: true }, user));
            // 콘솔 모름 · 쉼은 띄울 콘솔이 없어 `logon_agent_launch_waits` 가 먼저 쥔다 — 여기서는 막지 않는다
            assert!(logon_held_agent_may_start(unknown(None), user));
            assert!(logon_held_agent_may_start(LogonServicePhase::Resting, user));
        }
        // 풀린 데스크톱 · 다른 사용자의 콘솔에는 어느 상태에서도 띄우지 않는다 — 끝나는 콘솔의 "주인 · 풀림"을 받는 중에 쥐는 기한이 넘는
        // 순간에도(판정과 띄우기가 시계를 따로 읽는다) 도우미가 풀린 데스크톱에 뜨지 않는다
        for user in [OWNER_UNLOCKED, OTHER_UNLOCKED, OTHER_LOCKED] {
            for phase in [receiving(), marked_receiving(), handover(), unknown(None), LogonServicePhase::Resting] {
                assert!(!logon_held_agent_may_start(phase, user), "{phase:?} × {user:?}");
            }
        }

        assert!(logon_owner_confirmed_reaches_net(false));
        assert!(!logon_owner_confirmed_reaches_net(true));

        // 쥔 세션이 주인의 풀린 데스크톱을 만나면(로그오프가 취소됐다 · 바뀌는 틈에 호스트 앞에서 로그온했다) 판정은 인계 대기로 간다 —
        // 그 상태에서 쥔 요청은 풀리지 않는다
        let held_unlocked = LogonServiceObservation { agent_launch_held: true, ..running(obs(OWNER_UNLOCKED), true) };
        let d = decide_logon_service(receiving(), &held_unlocked);
        assert!(matches!(d.next, LogonServicePhase::HandoverPending { console_session: CONSOLE, viewer_released: false, .. }), "{:?}", d.next);
        assert!(!logon_held_agent_may_start(d.next, OWNER_UNLOCKED));
    }

    #[test]
    fn unknown_console_store_loss_pipe_loss_and_stop_end_receiving() {
        for phase in [receiving(), handover()] {
            let tail: Vec<A> = if matches!(phase, LogonServicePhase::HandoverPending { .. }) { vec![A::StopNet, A::DeleteHandoverFile] } else { vec![A::StopNet] };
            // 콘솔 모름 — 세션 · 인계가 있으면 기다리고(아래 시퀀스 테스트), 받기만 하던 중이면 지금처럼 끝낸다(잠글 책임이 없다)
            let in_handover = matches!(phase, LogonServicePhase::HandoverPending { .. });
            let deadline = in_handover.then_some(T0 + LOGON_HANDOVER_DEADLINE_MS);
            for viewer in [false, true] {
                let o = LogonServiceObservation { console_session: None, ..running(obs(OWNER_UNLOCKED), viewer) };
                let decision = decide_logon_service(phase, &o);
                let expected = if viewer || in_handover { (LogonServicePhase::ConsoleUnknown { console_session: CONSOLE, handover_deadline_ms: deadline, remote_logon_until_ms: (!in_handover).then_some(T0 + LOGON_REMOTE_LOGON_GRACE_MS), since_ms: T0 }, vec![]) } else { (LogonServicePhase::Resting, tail.clone()) };
                assert_eq!((decision.next, decision.actions), expected, "{phase:?} 콘솔 모름 × 세션 {viewer}");
            }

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

    const LOGON_SCREEN_SESSION: u32 = 4;
    const OWNER_SESSION: u32 = 3;

    fn at(console_session: Option<u32>, user: LogonConsoleUser, now_ms: u64) -> LogonServiceObservation {
        LogonServiceObservation { console_session, now_ms, ..running(obs(user), true) }
    }

    /// 0.95.9 VM 실기 결함: 주인 세션(3)을 끊어 콘솔이 로그온 화면 세션 4 → 원격이 주인 암호 → Windows 가 끊긴 세션 3 을 다시 붙인다
    /// (콘솔 4 → None → 3). 고치기 전에는 None 에서 `consoleUserChanged` 로 끝내고 잠그지 않아 풀린 주인 데스크톱이 남았다.
    #[test]
    fn reconnecting_the_owners_disconnected_session_hands_over() {
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let d = decide_logon_service(receiving_logon, &at(Some(LOGON_SCREEN_SESSION), NO_USER, T0));
        assert_eq!((d.next, d.actions.as_slice()), (LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: Some(T0 + LOGON_REMOTE_LOGON_GRACE_MS) }, &[][..]));

        let gap = decide_logon_service(receiving_logon, &at(None, NO_USER, T0 + 500));
        let waiting = LogonServicePhase::ConsoleUnknown { console_session: LOGON_SCREEN_SESSION, handover_deadline_ms: None, remote_logon_until_ms: Some(T0 + 500 + LOGON_REMOTE_LOGON_GRACE_MS), since_ms: T0 + 500 };
        assert_eq!((gap.next, gap.actions.as_slice()), (waiting, &[][..]), "콘솔 모름에서 세션을 끝내면 잠글 대상이 없다");

        let back = decide_logon_service(gap.next, &at(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 1_500));
        let deadline_ms = T0 + 1_500 + LOGON_HANDOVER_DEADLINE_MS;
        assert_eq!(
            (back.next, back.actions, back.owner_confirmed),
            (
                LogonServicePhase::HandoverPending { console_session: OWNER_SESSION, deadline_ms, viewer_released: false },
                vec![A::WriteHandoverFile { console_session: OWNER_SESSION, deadline_ms }, A::LaunchOwnerApp { console_session: OWNER_SESSION }],
                true
            )
        );

        // 주인 GUI(이미 떠 있다)가 콘솔이 된 세션에서 임대를 되찾는다 → 인계 성공: 잠금 깃발 · 30초
        let mut asked = at(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 4_000);
        asked.lease = LogonLeaseState::Requested;
        let handed = decide_logon_service(back.next, &asked);
        assert_eq!(
            (handed.next, handed.actions),
            (
                LogonServicePhase::Resting,
                vec![
                    A::SignalHandedOver,
                    A::EndViewerSession(R::HostHandover),
                    A::StopNet,
                    A::DeleteHandoverFile,
                    A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) },
                ]
            )
        );

        // 실제 순서: 다시 붙은 세션이 잠깐 "주인 · 잠김"으로 보인 뒤 풀린다(0.95.10 실기) — 세션을 끝내지 않고 이어 가다 인계 대기로
        let locked_first = decide_logon_service(gap.next, &at(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 1_500));
        assert_eq!(
            (locked_first.next, locked_first.actions.as_slice()),
            (LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(T0 + 1_500 + LOGON_REMOTE_LOGON_GRACE_MS) }, &[][..]),
            "잠깐 잠김으로 보인 주인 세션에서 뷰어 세션을 끝내면 인계가 실패한다"
        );
        let unlocked = decide_logon_service(locked_first.next, &at(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 1_600));
        let deadline_ms = T0 + 1_600 + LOGON_HANDOVER_DEADLINE_MS;
        assert_eq!(unlocked.next, LogonServicePhase::HandoverPending { console_session: OWNER_SESSION, deadline_ms, viewer_released: false });

        // GUI 의 요청이 콘솔이 정해지는 판정과 같이 와 있어도 인계다(잠금 깃발 없는 임대로 풀린 데스크톱을 넘기지 않는다)
        let mut asked_early = at(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 1_500);
        asked_early.lease = LogonLeaseState::Requested;
        let d = decide_logon_service(gap.next, &asked_early);
        assert_eq!(
            (d.next, d.actions),
            (
                LogonServicePhase::Resting,
                vec![
                    A::SignalHandedOver,
                    A::EndViewerSession(R::HostHandover),
                    A::StopNet,
                    A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) },
                ]
            )
        );
    }

    #[test]
    fn console_unknown_past_the_grace_ends_the_session_and_locks_once_known() {
        let waiting = LogonServicePhase::ConsoleUnknown { console_session: LOGON_SCREEN_SESSION, handover_deadline_ms: None, remote_logon_until_ms: None, since_ms: T0 };
        let d = decide_logon_service(waiting, &at(None, NO_USER, T0 + LOGON_CONSOLE_UNKNOWN_GRACE_MS - 1));
        assert_eq!((d.next, d.actions.as_slice()), (waiting, &[][..]));
        let d = decide_logon_service(waiting, &at(None, NO_USER, T0 + LOGON_CONSOLE_UNKNOWN_GRACE_MS));
        assert_eq!((d.next, d.actions), (waiting, vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet]));
        // 끝낸 뒤에도 모르면 할 일이 없다(net 을 다시 띄우지 않는다)
        let quiet = LogonServiceObservation { console_session: None, now_ms: T0 + 60_000, ..obs(NO_USER) };
        let d = decide_logon_service(waiting, &quiet);
        assert_eq!((d.next, d.actions.as_slice()), (waiting, &[][..]));

        // 번호가 정해졌다 — 풀린 주인 · 다른 사용자면 잠그고 쉰다. 인계 대기였으면 파일도 지운다
        for (handover_deadline_ms, user) in [(None, OWNER_UNLOCKED), (None, OTHER_UNLOCKED), (Some(T0 + LOGON_HANDOVER_DEADLINE_MS), OWNER_UNLOCKED)] {
            let ended = LogonServicePhase::ConsoleUnknown { console_session: LOGON_SCREEN_SESSION, handover_deadline_ms, remote_logon_until_ms: None, since_ms: T0 };
            let known = LogonServiceObservation { console_session: Some(OWNER_SESSION), now_ms: T0 + 61_000, ..obs(user) };
            let d = decide_logon_service(ended, &known);
            let mut expected = vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }];
            if handover_deadline_ms.is_some() {
                expected.push(A::DeleteHandoverFile);
            }
            assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, expected), "{handover_deadline_ms:?} × {user:?}");
        }
        // 로그온 화면이 다시 나왔다 — 잠글 것이 없고 새 번호에서 다시 받는다
        let known = LogonServiceObservation { console_session: Some(5), now_ms: T0 + 61_000, ..obs(NO_USER) };
        let d = decide_logon_service(waiting, &known);
        assert_eq!((d.next, d.actions), (LogonServicePhase::Receiving { console_session: 5, remote_logon_until_ms: None }, vec![A::ApplyRevokeQueue, A::StartNet]));
    }

    #[test]
    fn console_unknown_then_another_users_session_ends_and_locks() {
        let waiting = LogonServicePhase::ConsoleUnknown { console_session: LOGON_SCREEN_SESSION, handover_deadline_ms: None, remote_logon_until_ms: None, since_ms: T0 };
        let d = decide_logon_service(waiting, &at(Some(OWNER_SESSION), OTHER_UNLOCKED, T0 + 1_000));
        assert_eq!(
            (d.next, d.actions, d.owner_confirmed),
            (
                LogonServicePhase::Resting,
                vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet],
                false
            )
        );
        // 모르는 사이 서비스가 멈춘다 — 잠글 대상을 모르니 끝내기만 한다
        let stopping = LogonServiceObservation { service_stopping: true, ..at(None, NO_USER, T0 + 1_000) };
        let d = decide_logon_service(waiting, &stopping);
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::EndViewerSession(R::HostShutdown), A::StopNet]));
    }

    fn released(console_session: u32, deadline_ms: u64) -> LogonServicePhase {
        LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released: true }
    }

    /// 0.95.11 VM 실기 결함: 끊긴 주인 세션 복귀에서 도우미는 사라지는 옛 로그온 화면 세션(4)에 있다 — 인계 대기 0.3~0.4초 뒤 그 세션과
    /// 함께 끝나 net 이 `captureFailed` 로 끝냈고(뷰어는 이 사유로 다시 붙지 않는다) 서비스는 인계 실패로 잠갔다. 이제는 인계 대기에 드는
    /// 판정에서 뷰어를 `hostHandover` 로 넘기고, 뒤에 온 GUI 의 임대에 잠금 깃발을 단다.
    #[test]
    fn a_helper_on_the_vanishing_logon_session_hands_the_viewer_over_and_keeps_the_handover() {
        let on_old_session = |console_session, user, now_ms| LogonServiceObservation { logon_agent_session: Some(LOGON_SCREEN_SESSION), ..at(console_session, user, now_ms) };
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let gap = decide_logon_service(receiving_logon, &on_old_session(None, NO_USER, T0));
        let locked = decide_logon_service(gap.next, &on_old_session(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 1_000));
        assert_eq!((locked.next, locked.actions.as_slice()), (LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(T0 + 1_000 + LOGON_REMOTE_LOGON_GRACE_MS) }, &[][..]));

        let unlocked = decide_logon_service(locked.next, &on_old_session(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 1_100));
        let deadline_ms = T0 + 1_100 + LOGON_HANDOVER_DEADLINE_MS;
        assert_eq!(
            (unlocked.next, unlocked.actions, unlocked.owner_confirmed),
            (
                released(OWNER_SESSION, deadline_ms),
                vec![
                    A::WriteHandoverFile { console_session: OWNER_SESSION, deadline_ms },
                    A::LaunchOwnerApp { console_session: OWNER_SESSION },
                    A::EndViewerSession(R::HostHandover),
                    A::StopNet,
                ],
                true
            ),
            "옛 세션의 도우미는 곧 사라진다 — 뷰어를 넘기지 않으면 captureFailed 로 끝나 다시 붙지 않는다"
        );

        // 도우미가 옛 세션과 함께 끝났다 · net 은 내려갔다 — 할 일이 없다(net 을 다시 띄우지 않는다)
        let helper_gone = LogonServiceObservation { console_session: Some(OWNER_SESSION), now_ms: T0 + 1_500, ..obs(OWNER_UNLOCKED) };
        let d = decide_logon_service(unlocked.next, &helper_gone);
        assert_eq!((d.next, d.actions.as_slice(), d.owner_confirmed), (unlocked.next, &[][..], true));

        // GUI 가 3초 감시로 세션이 다시 활성인 것을 보고 임대를 청한다 → 인계 성공: 잠금 깃발 · 30초
        let asked = LogonServiceObservation { lease: LogonLeaseState::Requested, now_ms: T0 + 3_500, ..helper_gone };
        let d = decide_logon_service(unlocked.next, &asked);
        assert_eq!(
            (d.next, d.actions),
            (
                LogonServicePhase::Resting,
                vec![A::StopNet, A::DeleteHandoverFile, A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) }]
            )
        );
    }

    #[test]
    fn a_released_handover_locks_past_the_deadline_and_follows_console_changes() {
        let deadline_ms = T0 + LOGON_HANDOVER_DEADLINE_MS;
        let phase = released(CONSOLE, deadline_ms);
        let idle = |user, now_ms| LogonServiceObservation { now_ms, ..obs(user) };
        // 기한 안: 주인이 다시 잠가도 기다린다(세션이 있는 인계 대기와 같다)
        for user in [OWNER_UNLOCKED, OWNER_LOCKED] {
            let d = decide_logon_service(phase, &idle(user, deadline_ms - 1));
            assert_eq!((d.next, d.actions.as_slice(), d.owner_confirmed), (phase, &[][..], true), "{user:?}");
        }
        // 기한 넘김 = 인계 실패 → 잠그고 쉰다
        let lock_and_rest = vec![A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::DeleteHandoverFile];
        let d = decide_logon_service(phase, &idle(OWNER_UNLOCKED, deadline_ms));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, lock_and_rest.clone()));
        // 다른 사용자 → 잠그고 쉰다. 로그온 화면 → 잠글 것이 없고 다시 받는다
        let d = decide_logon_service(phase, &idle(OTHER_UNLOCKED, T0 + 1));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, lock_and_rest));
        let d = decide_logon_service(phase, &idle(NO_USER, T0 + 1));
        assert_eq!((d.next, d.actions), (receiving(), vec![A::StopNet, A::DeleteHandoverFile, A::ApplyRevokeQueue, A::StartNet]));
    }

    /// 보안 원칙: 뷰어가 스스로 끊긴 것(원격이 떠남)은 도우미가 어디 있든 지금처럼 곧바로 인계 실패 잠금 — 넘기는 것은 세션이 살아 있을 때뿐이다.
    #[test]
    fn a_viewer_leaving_during_the_handover_still_locks_at_once() {
        let failure = vec![A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet, A::DeleteHandoverFile];
        for agent in [None, Some(CONSOLE), Some(LOGON_SCREEN_SESSION)] {
            let o = LogonServiceObservation { logon_agent_session: agent, ..running(obs(OWNER_UNLOCKED), false) };
            let d = decide_logon_service(handover(), &o);
            assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, failure.clone()), "도우미 {agent:?}");
        }
        // 도우미가 이 콘솔에 있으면(같은 번호의 로그온) 인계 대기를 그대로 이어 간다 — 넘기는 것은 옛 세션의 도우미뿐
        for agent in [None, Some(CONSOLE)] {
            let o = LogonServiceObservation { logon_agent_session: agent, ..running(obs(OWNER_UNLOCKED), true) };
            let d = decide_logon_service(handover(), &o);
            assert_eq!((d.next, d.actions.as_slice()), (handover(), &[][..]), "도우미 {agent:?}");
        }
    }

    /// 인계 결과는 인계 대기(뷰어를 넘긴 것 · 그 콘솔 모름 포함)를 떠나는 판정에서 정확히 한 번 — 성공은 잠금 깃발 단 임대뿐.
    /// 0.95.12 실기: 인계 대기 1초 만에 뷰어가 떠나 도우미가 먼저 잠그면 "주인 · 잠김"이라 받음으로 가서 결과가 빠졌다.
    #[test]
    fn handover_outcome_is_reported_once_on_every_exit() {
        use LogonHandoverOutcome::{Failed, Succeeded};
        let deadline = T0 + LOGON_HANDOVER_DEADLINE_MS;
        let with = |o: LogonServiceObservation, f: &dyn Fn(&mut LogonServiceObservation)| {
            let mut o = o;
            f(&mut o);
            o
        };
        let requested = |o: &mut LogonServiceObservation| o.lease = LogonLeaseState::Requested;
        let other_console = |o: &mut LogonServiceObservation| o.console_session = Some(OWNER_SESSION);
        let no_console = |o: &mut LogonServiceObservation| o.console_session = None;
        let past_deadline = |o: &mut LogonServiceObservation| o.now_ms = deadline;
        let stopping = |o: &mut LogonServiceObservation| o.service_stopping = true;
        let on_old_session = |o: &mut LogonServiceObservation| o.logon_agent_session = Some(LOGON_SCREEN_SESSION);
        let nothing = |_: &mut LogonServiceObservation| {};
        let unknown_known = |o: &mut LogonServiceObservation| o.now_ms = T0 + 500;
        // (출발 상태, 관찰, 기대 결과, 기대 다음 상태 — 확인할 때만)
        let rows: Vec<(LogonServicePhase, LogonServiceObservation, Option<LogonHandoverOutcome>, Option<LogonServicePhase>)> = vec![
            // 0.95.12: 뷰어가 떠났고 도우미가 이미 잠갔다 → 쉼을 지나 받음
            (handover(), running(obs(OWNER_LOCKED), false), Some(Failed), Some(receiving())),
            (handover(), running(obs(OWNER_UNLOCKED), false), Some(Failed), Some(LogonServicePhase::Resting)),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &requested), Some(Succeeded), Some(LogonServicePhase::Resting)),
            (handover(), with(running(obs(OWNER_UNLOCKED), false), &requested), Some(Failed), Some(LogonServicePhase::Resting)),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &past_deadline), Some(Failed), Some(LogonServicePhase::Resting)),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &other_console), Some(Failed), None),
            (handover(), running(obs(OTHER_UNLOCKED), true), Some(Failed), Some(LogonServicePhase::Resting)),
            (handover(), running(obs(NO_USER), true), Some(Failed), Some(receiving())),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &stopping), Some(Failed), Some(LogonServicePhase::Resting)),
            // 머무름 · 뷰어를 넘긴 인계 대기 · 콘솔 모름은 아직 인계 중
            (handover(), running(obs(OWNER_UNLOCKED), true), None, Some(handover())),
            (handover(), running(obs(OWNER_LOCKED), true), None, Some(handover())),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &on_old_session), None, Some(released(CONSOLE, deadline))),
            (handover(), with(running(obs(OWNER_UNLOCKED), true), &no_console), None, Some(unknown(Some(deadline)))),
            // 뷰어를 넘긴 인계 대기
            (released(CONSOLE, deadline), with(obs(OWNER_UNLOCKED), &requested), Some(Succeeded), Some(LogonServicePhase::Resting)),
            (released(CONSOLE, deadline), with(obs(OWNER_UNLOCKED), &past_deadline), Some(Failed), Some(LogonServicePhase::Resting)),
            (released(CONSOLE, deadline), obs(NO_USER), Some(Failed), Some(receiving())),
            (released(CONSOLE, deadline), with(obs(OWNER_UNLOCKED), &nothing), None, Some(released(CONSOLE, deadline))),
            // 인계 대기의 콘솔 모름 — 결과는 번호가 정해져 떠날 때
            (unknown(Some(deadline)), with(running(obs(OWNER_UNLOCKED), true), &no_console), None, None),
            (unknown(Some(deadline)), with(obs(OWNER_UNLOCKED), &unknown_known), Some(Failed), Some(LogonServicePhase::Resting)),
            (unknown(Some(deadline)), with(running(obs(OWNER_UNLOCKED), true), &unknown_known), None, Some(handover())),
            (unknown(Some(deadline)), with(running(obs(OWNER_UNLOCKED), true), &requested), Some(Succeeded), Some(LogonServicePhase::Resting)),
            // 인계 대기보다 먼저 온 임대는 "인계됨"을 보낸 실제 인계라 성공. 그 밖에 인계 대기가 아니었으면 결과가 없다
            (receiving(), with(running(obs(OWNER_UNLOCKED), true), &requested), Some(Succeeded), Some(LogonServicePhase::Resting)),
            (receiving(), running(obs(OWNER_UNLOCKED), true), None, None),
            (receiving(), running(obs(OTHER_UNLOCKED), true), None, Some(LogonServicePhase::Resting)),
            (unknown(None), with(obs(OWNER_UNLOCKED), &unknown_known), None, Some(LogonServicePhase::Resting)),
            (LogonServicePhase::Resting, obs(NO_USER), None, Some(receiving())),
        ];
        for (phase, o, outcome, next) in rows {
            let d = decide_logon_service(phase, &o);
            assert_eq!(d.handover_outcome, outcome, "{phase:?} × {o:?} → {:?} {:?}", d.next, d.actions);
            if let Some(next) = next {
                assert_eq!(d.next, next, "{phase:?} × {o:?}");
            }
            // 중복 없음: 실행했다고 치고 같은 관찰로 다시 판정하면 결과가 다시 나오지 않는다
            let after = observation_after(o, &d.actions);
            assert_eq!(decide_logon_service(d.next, &after).handover_outcome, None, "{phase:?} × {o:?} 두 번째 판정");
        }
    }

    /// 보안 틈: 끊긴 주인 세션 복귀로 받음(새 번호)에 든 뒤 풀리기 전(잠김 0.07~0.14초) 뷰어 세션이 끝나면, 이어진 "주인 · 풀림"을 호스트 앞의
    /// 로그온으로 보고 쉬어 원격이 친 암호로 풀린 데스크톱이 잠기지 않고 남았다.
    #[test]
    fn a_remote_logon_that_loses_its_session_before_the_unlock_still_locks() {
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let gap = decide_logon_service(receiving_logon, &at(None, NO_USER, T0));
        let locked = decide_logon_service(gap.next, &at(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 100));
        let marked = LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(T0 + 100 + LOGON_REMOTE_LOGON_GRACE_MS) };
        assert_eq!((locked.next, locked.actions.as_slice()), (marked, &[][..]));

        // 원격이 떠났다(net 은 계속 받는다) — 아직 잠김이라 할 일이 없다
        let left = LogonServiceObservation { viewer_session_active: false, ..at(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 150) };
        let d = decide_logon_service(marked, &left);
        assert_eq!((d.next, d.actions.as_slice()), (marked, &[][..]));

        // 풀렸다 — 세션이 없어도 원격이 푼 데스크톱이라 잠그고 쉰다
        let unlocked = LogonServiceObservation { viewer_session_active: false, ..at(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 200) };
        let d = decide_logon_service(marked, &unlocked);
        assert_eq!(
            (d.next, d.actions),
            (LogonServicePhase::Resting, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]),
            "원격 로그온으로 다시 붙는 중의 풀림은 호스트 앞의 로그온이 아니다"
        );

        // net 까지 죽었어도(captureFailed 뒤) 같다
        let d = decide_logon_service(marked, &LogonServiceObservation { console_session: Some(OWNER_SESSION), now_ms: T0 + 200, ..obs(OWNER_UNLOCKED) });
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]));

        // 풀림과 GUI 의 임대 요청이 같이 왔다 — 잠그고, 임대는 잠금 깃발 없이(잠근 데스크톱이다)
        let asked = LogonServiceObservation { lease: LogonLeaseState::Requested, ..unlocked };
        let d = decide_logon_service(marked, &asked);
        assert_eq!(
            (d.next, d.actions),
            (
                LogonServicePhase::Resting,
                vec![
                    A::LockConsoleIfUnlocked { console_session: OWNER_SESSION },
                    A::StopNet,
                    A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None }
                ]
            )
        );
        // 아직 잠김일 때 온 요청 — 곧 원격이 푼 데스크톱이 되니 잠금 깃발을 단다
        let asked_locked = LogonServiceObservation { lease: LogonLeaseState::Requested, ..left };
        let d = decide_logon_service(marked, &asked_locked);
        assert_eq!(
            (d.next, d.actions),
            (
                LogonServicePhase::Resting,
                vec![A::StopNet, A::GrantLease { lock_on_session_end: true, lock_if_no_session_within_ms: Some(LOGON_HANDOVER_RECONNECT_LOCK_MS) }]
            )
        );

        // 모르는 사이 세션이 끝나고 잠김으로 돌아와도 표시를 싣는다(모름에 들 때 민 값)
        let ended_in_gap = LogonServiceObservation { viewer_session_active: false, ..at(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 100) };
        let d = decide_logon_service(gap.next, &ended_in_gap);
        assert_eq!(d.next, LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(T0 + LOGON_REMOTE_LOGON_GRACE_MS) });
        let d = decide_logon_service(d.next, &unlocked);
        assert_eq!(d.actions, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]);
    }

    /// 하네스 S2: 표시가 콘솔 모름 한 번에 사라지면 안 된다 — 관찰 실패(토큰 · SID · 잠김 조회)도 모름이라 다시 붙는 0.1초에 나기 쉽다.
    #[test]
    fn the_remote_logon_mark_survives_a_console_unknown() {
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let no_viewer = |console_session, user, now_ms| LogonServiceObservation { viewer_session_active: false, ..at(console_session, user, now_ms) };
        let steps = [
            at(Some(LOGON_SCREEN_SESSION), NO_USER, T0),
            at(None, NO_USER, T0 + 10),
            at(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 100),
            no_viewer(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 150),
            no_viewer(None, NO_USER, T0 + 160),
            no_viewer(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 170),
        ];
        let mut phase = receiving_logon;
        for o in &steps {
            let d = decide_logon_service(phase, o);
            assert!(!d.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. })), "{phase:?} × {o:?}: {:?}", d.actions);
            phase = d.next;
        }
        let d = decide_logon_service(phase, &no_viewer(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 200));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]), "모름 뒤 {phase:?}");

        // 변형: 표시가 있는 채 모름(세션 있음) → 모르는 사이 세션 끝 → 같은 번호로 돌아와도 표시를 잇는다
        let marked = LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(T0 + LOGON_REMOTE_LOGON_GRACE_MS) };
        let gap = decide_logon_service(marked, &at(None, NO_USER, T0 + 100));
        let back = decide_logon_service(gap.next, &no_viewer(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 200));
        assert!(matches!(back.next, LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(_) }), "{:?}", back.next);
        let d = decide_logon_service(back.next, &no_viewer(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 300));
        assert_eq!(d.actions, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]);
    }

    /// 하네스 S3 · S6: 원격이 암호를 치고 Enter 직후 뷰어를 닫으면 콘솔이 바뀌기(인증 · 프로필 적재 수 초) 전에 세션이 끝난다. 그때 도우미의 세션 끝
    /// 잠금은 로그온 화면이라 잠글 것이 없고, 이어진 "주인 · 풀림"은 세션이 없어 호스트 앞의 로그온으로 보였다.
    #[test]
    fn a_viewer_leaving_the_logon_screen_before_the_logon_still_locks() {
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let no_viewer = |console_session, user, now_ms| LogonServiceObservation { viewer_session_active: false, ..at(console_session, user, now_ms) };
        let lock_owner = |session| vec![A::LockConsoleIfUnlocked { console_session: session }, A::StopNet];
        let run = |steps: &[LogonServiceObservation]| {
            let mut phase = receiving_logon;
            for o in steps {
                let d = decide_logon_service(phase, o);
                assert!(!d.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. })), "{phase:?} × {o:?}: {:?}", d.actions);
                phase = d.next;
            }
            phase
        };
        // S3: 끊긴 주인 세션 복귀 — 4(세션) → 4(세션 끝) → None → 3 잠김 → 3 풀림
        let phase = run(&[
            at(Some(LOGON_SCREEN_SESSION), NO_USER, T0),
            no_viewer(Some(LOGON_SCREEN_SESSION), NO_USER, T0 + 5),
            no_viewer(None, NO_USER, T0 + 10),
            no_viewer(Some(OWNER_SESSION), OWNER_LOCKED, T0 + 100),
        ]);
        let d = decide_logon_service(phase, &no_viewer(Some(OWNER_SESSION), OWNER_UNLOCKED, T0 + 200));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, lock_owner(OWNER_SESSION)));
        // S6: 같은 번호의 새 로그온 — 프로필 적재 몇 초 뒤 풀림
        let phase = run(&[at(Some(LOGON_SCREEN_SESSION), NO_USER, T0), no_viewer(Some(LOGON_SCREEN_SESSION), NO_USER, T0 + 5)]);
        let d = decide_logon_service(phase, &no_viewer(Some(LOGON_SCREEN_SESSION), OWNER_UNLOCKED, T0 + 8_000));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, lock_owner(LOGON_SCREEN_SESSION)));
        // 다른 계정으로 로그온해도 같다(§9-Q14)
        let d = decide_logon_service(phase, &no_viewer(Some(LOGON_SCREEN_SESSION), OTHER_UNLOCKED, T0 + 8_000));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, lock_owner(LOGON_SCREEN_SESSION)));
        // 기한(마지막으로 세션을 본 판정 + 30초)을 넘긴 로그온 · 원격 세션이 없던 받음의 로그온은 호스트 앞의 로그온 — 잠그지 않는다
        let d = decide_logon_service(phase, &no_viewer(Some(LOGON_SCREEN_SESSION), OWNER_UNLOCKED, T0 + LOGON_REMOTE_LOGON_GRACE_MS));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        let d = decide_logon_service(receiving_logon, &no_viewer(Some(LOGON_SCREEN_SESSION), OWNER_UNLOCKED, T0 + 5));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        // 세션이 있는 동안 표시를 민다 — 오래 본 세션도 끝난 뒤 30초를 잰다
        let late = run(&[at(Some(LOGON_SCREEN_SESSION), NO_USER, T0), at(Some(LOGON_SCREEN_SESSION), NO_USER, T0 + 60_000), no_viewer(Some(LOGON_SCREEN_SESSION), NO_USER, T0 + 60_001)]);
        let d = decide_logon_service(late, &no_viewer(Some(LOGON_SCREEN_SESSION), OWNER_UNLOCKED, T0 + 65_000));
        assert_eq!(d.actions, lock_owner(LOGON_SCREEN_SESSION));
    }

    /// 하네스 관찰: 임대 분기가 사용자 판정보다 먼저라 다른 사용자의 풀린 콘솔에서 주인 GUI 의 요청이 같이 오면 잠그지 않고 뷰어를
    /// hostHandover 로 넘겼다(뷰어는 자동 재접속까지 한다).
    #[test]
    fn another_users_console_is_cut_and_locked_before_the_lease() {
        for phase in [receiving(), handover()] {
            for lease in [LogonLeaseState::Requested, LogonLeaseState::Held] {
                let o = LogonServiceObservation { lease, ..running(obs(OTHER_UNLOCKED), true) };
                let d = decide_logon_service(phase, &o);
                let mut expected = vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: CONSOLE }, A::StopNet];
                if phase == handover() {
                    expected.push(A::DeleteHandoverFile);
                }
                if lease == LogonLeaseState::Requested {
                    expected.push(A::GrantLease { lock_on_session_end: false, lock_if_no_session_within_ms: None });
                }
                assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, expected), "{phase:?} × {lease:?}");
                assert!(!d.owner_confirmed);
            }
        }
    }

    #[test]
    fn a_logon_at_the_host_still_rests_without_locking() {
        let unlocked_no_session = |console_session, now_ms| LogonServiceObservation { viewer_session_active: false, ..at(Some(console_session), OWNER_UNLOCKED, now_ms) };
        // 같은 번호의 호스트 앞 로그온(§4.5 (4))
        let d = decide_logon_service(receiving(), &unlocked_no_session(CONSOLE, T0));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        // 세션 없이 끊긴 주인 세션으로 번호가 바뀌었다 = 호스트 앞에서 그 세션에 로그온 — 표시가 없다
        let receiving_logon = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
        let locked = decide_logon_service(receiving_logon, &LogonServiceObservation { viewer_session_active: false, ..at(Some(OWNER_SESSION), OWNER_LOCKED, T0) });
        assert_eq!(locked.next, LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: None });
        let d = decide_logon_service(locked.next, &unlocked_no_session(OWNER_SESSION, T0 + 100));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        // 표시 기한을 넘긴 풀림은 다시 호스트 앞의 로그온으로 본다
        let until = T0 + LOGON_REMOTE_LOGON_GRACE_MS;
        let marked = LogonServicePhase::Receiving { console_session: OWNER_SESSION, remote_logon_until_ms: Some(until) };
        let d = decide_logon_service(marked, &unlocked_no_session(OWNER_SESSION, until));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
        let d = decide_logon_service(marked, &unlocked_no_session(OWNER_SESSION, until - 1));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::LockConsoleIfUnlocked { console_session: OWNER_SESSION }, A::StopNet]));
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
        let released_handover = released(CONSOLE, T0 + LOGON_HANDOVER_DEADLINE_MS);
        for phase in [LogonServicePhase::Resting, receiving(), handover(), released_handover, unknown(None), unknown(Some(T0 + LOGON_HANDOVER_DEADLINE_MS))] {
            for user in users {
                for lease in leases {
                    for (viewer, agent) in [(false, None), (true, None), (true, Some(CONSOLE)), (true, Some(LOGON_SCREEN_SESSION))] {
                        let mut o = running(obs(user), viewer);
                        o.lease = lease;
                        o.logon_agent_session = agent;
                        let first = decide_logon_service(phase, &o);
                        let second = decide_logon_service(first.next, &observation_after(o, &first.actions));
                        assert_eq!((second.next, second.actions.as_slice()), (first.next, &[][..]), "{phase:?} × {user:?} × {lease:?} × 세션 {viewer} × 도우미 {agent:?}");
                    }
                }
            }
        }
    }

    /// 전수 검사(R2 — 릴리스 전에 저장소 밖 하네스로 한 번 돌리던 것)의 출발 상태. 콘솔 번호 셋(CONSOLE · 주인 세션 · 로그온 화면 세션 —
    /// 관찰의 번호와 같거나 다르게) × 원격 로그온 표시(없음 · 살아 있음 · 지금 끝남) × 인계 기한(남음 · 지금 끝남) × 뷰어 넘김 × 콘솔 모름의
    /// 시작(상한 안 · 넘김).
    fn exhaustive_phases() -> Vec<LogonServicePhase> {
        let mut phases = vec![LogonServicePhase::Resting];
        for console_session in [CONSOLE, OWNER_SESSION, LOGON_SCREEN_SESSION] {
            for remote_logon_until_ms in [None, Some(T0 + 5_000), Some(T0)] {
                phases.push(LogonServicePhase::Receiving { console_session, remote_logon_until_ms });
            }
            for deadline_ms in [T0 + 100_000, T0] {
                for viewer_released in [false, true] {
                    phases.push(LogonServicePhase::HandoverPending { console_session, deadline_ms, viewer_released });
                }
            }
            for handover_deadline_ms in [None, Some(T0 + 100_000), Some(T0)] {
                for since_ms in [T0 - 1_000, T0 - 20_000] {
                    for remote_logon_until_ms in [None, Some(T0 + 5_000), Some(T0)] {
                        phases.push(LogonServicePhase::ConsoleUnknown { console_session, handover_deadline_ms, remote_logon_until_ms, since_ms });
                    }
                }
            }
        }
        phases
    }

    /// 관찰의 모든 조합. 시각은 T0 하나 — 앞뒤는 출발 상태의 기한 값이 만든다. 콘솔 번호를 모르면 사용자도 모른다(NoUser 만).
    /// 끝나는 콘솔 표시는 없음 · 기한 안 · 기한 지남 셋이고 번호는 CONSOLE 하나다 — 출발 상태 · 관찰의 콘솔 번호가 셋을 돌아 "둘 다 같다 ·
    /// 출발 상태만 · 관찰만 · 둘 다 다르다"가 모두 나온다.
    fn exhaustive_observations() -> Vec<LogonServiceObservation> {
        let users = [NO_USER, OWNER_LOCKED, OWNER_UNLOCKED, OTHER_LOCKED, OTHER_UNLOCKED];
        let mut observations = Vec::new();
        for store in [LogonStoreState::Absent, LogonStoreState::Rejected, LogonStoreState::Ready] {
            for lease_pipe_ready in [true, false] {
                for service_stopping in [false, true] {
                    for console_session in [None, Some(CONSOLE), Some(OWNER_SESSION), Some(LOGON_SCREEN_SESSION)] {
                        for console_user in users {
                            if console_session.is_none() && console_user != NO_USER {
                                continue;
                            }
                            for lease in [LogonLeaseState::Free, LogonLeaseState::Requested, LogonLeaseState::Held] {
                                for net_running in [false, true] {
                                    for viewer_session_active in [false, true] {
                                        for logon_agent_session in [None, Some(CONSOLE), Some(OWNER_SESSION), Some(LOGON_SCREEN_SESSION)] {
                                            for locked_owner_session_receivable in [true, false] {
                                                for agent_launch_held in [false, true] {
                                                    for ending_console in [None, ending(T0 + 5_000), ending(T0)] {
                                                        observations.push(LogonServiceObservation {
                                                            store,
                                                            lease_pipe_ready,
                                                            service_stopping,
                                                            console_session,
                                                            console_user,
                                                            lease,
                                                            net_running,
                                                            viewer_session_active,
                                                            logon_agent_session,
                                                            agent_launch_held,
                                                            ending_console,
                                                            locked_owner_session_receivable,
                                                            now_ms: T0,
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        observations
    }

    /// 위반을 모아 한 번에 보인다 — 첫 실패에서 멈추면 같은 결함의 다른 모양이 가려진다.
    #[derive(Default)]
    struct ExhaustiveViolations {
        count: u64,
        examples: Vec<String>,
    }

    impl ExhaustiveViolations {
        fn check(&mut self, holds: bool, describe: impl FnOnce() -> String) {
            if holds {
                return;
            }
            self.count += 1;
            if self.examples.len() < 10 {
                self.examples.push(describe());
            }
        }

        fn assert_none(&self, checked: u64) {
            assert_eq!(self.count, 0, "{checked}개 조합 중 {}개 위반. 처음 {}개:\n{}", self.count, self.examples.len(), self.examples.join("\n"));
        }
    }

    /// 출발 상태 76 × 관찰 110,592 = 8,404,992 판정(+ 고정점 확인 판정 같은 수).
    #[test]
    fn exhaustive_decisions_keep_the_state_machine_invariants() {
        let phases = exhaustive_phases();
        let observations = exhaustive_observations();
        // 열거가 줄면 이 검사가 조용히 얇아진다
        assert_eq!((phases.len(), observations.len()), (76, 110_592));
        let mut violations = ExhaustiveViolations::default();
        let mut checked = 0u64;
        for &phase in &phases {
            for o in &observations {
                checked += 1;
                let d = decide_logon_service(phase, o);
                let again = decide_logon_service(d.next, &observation_after(*o, &d.actions));
                let shown = || format!("{phase:?}\n    × {o:?}\n    → {:?} {:?} {:?}", d.next, d.actions, d.handover_outcome);

                // 고정점 — 실행했다고 치고 다시 판정하면 할 일이 없다
                violations.check(again.next == d.next && again.actions.is_empty(), || format!("고정점 아님: {}\n    다시 → {:?} {:?}", shown(), again.next, again.actions));
                violations.check(again.handover_outcome.is_none(), || format!("인계 결과가 두 번: {}", shown()));
                // 인계 결과는 인계 대기를 떠나거나 "인계됨"을 보낸 판정에서만, 그때는 반드시
                let leaves_handover = (logon_phase_is_handing_over(phase) && !logon_phase_is_handing_over(d.next)) || d.actions.contains(&A::SignalHandedOver);
                violations.check(d.handover_outcome.is_some() == leaves_handover, || format!("인계 결과 어긋남: {}", shown()));
                violations.check(d.actions.iter().filter(|a| matches!(a, A::LockConsoleIfUnlocked { .. })).count() <= 1, || format!("잠금 두 번: {}", shown()));

                // 원격이 풀었을 수 있는 데스크톱(인계 중 · 원격 로그온 표시가 살아 있음 · 세션이 있던 받기)을 쉼으로 떠나면서 잠그지도, 잠금
                // 깃발 단 임대로 넘기지도 않으면 안 된다. 임대를 이미 쥔(Held) 관찰은 뺀다 — 받기는 Free 에서만 시작하고 임대를 주는 판정은
                // 쉼으로 가므로 "받는 중 + 쥔 임대"는 이 함수로 닿지 않는 조합이다(릴리스 전 하네스 회차의 예외 12종이 모두 이것이었다)
                let session_active = o.net_running && o.viewer_session_active;
                let remote_logon_pending = matches!(
                    phase,
                    LogonServicePhase::Receiving { remote_logon_until_ms: Some(until_ms), .. } | LogonServicePhase::ConsoleUnknown { remote_logon_until_ms: Some(until_ms), .. }
                        if o.now_ms < until_ms
                );
                // 끝나는 콘솔에서 도우미 없이 기다리기만 한 세션은 뺀다 — 본 화면이 없어 그 뷰어가 풀었을 수 없다(주인 GUI 가 끝난다고
                // 알린 세션이라 주인이 직접 풀어 둔 것이다). 앞선 세션이 풀었을 수 있으면 원격 로그온 표시가 따로 책임을 남긴다
                let only_waited_on_ending_console = o.logon_agent_session.is_none() && o.ending_console.is_some_and(|ending| Some(ending.session) == o.console_session);
                let remote_responsible = logon_phase_is_handing_over(phase)
                    || remote_logon_pending
                    || (session_active && phase != LogonServicePhase::Resting && !only_waited_on_ending_console);
                if remote_responsible && o.console_session.is_some() && console_has_unlocked_user(o.console_user) && d.next == LogonServicePhase::Resting && o.lease != LogonLeaseState::Held {
                    let locked = d.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. }));
                    let lock_flag_lease = d.actions.iter().any(|a| matches!(a, A::GrantLease { lock_on_session_end: true, .. }));
                    violations.check(locked || lock_flag_lease, || format!("원격이 푼 데스크톱을 잠그지 않고 쉰다: {}", shown()));
                }
                // 풀린 사용자가 있는 콘솔을 계속 받는 것은 끝나는 콘솔뿐이다(§4.3): 주인 GUI 가 끝난다고 알린 주인 세션 · 기한 안 · 임대 없음 ·
                // 그 뷰어 세션에 띄운 도우미 없음. 그때도 그 데스크톱은 보내지 않는다 — 주인 확인이 꺼져 있고, 주인 앱을 띄우거나 "인계됨"을
                // 보내지 않는다
                let receives_unlocked =
                    matches!(d.next, LogonServicePhase::Receiving { console_session, .. } if Some(console_session) == o.console_session) && console_has_unlocked_user(o.console_user);
                if receives_unlocked {
                    let after = observation_after(*o, &d.actions);
                    let ending_here = o.ending_console.is_some_and(|ending| Some(ending.session) == o.console_session && o.now_ms < ending.until_ms);
                    let agent_was_launched = after.net_running && after.viewer_session_active && o.logon_agent_session.is_some();
                    let hands_over = d.actions.iter().any(|a| matches!(a, A::LaunchOwnerApp { .. } | A::WriteHandoverFile { .. } | A::SignalHandedOver));
                    violations.check(
                        ending_here && o.console_user == OWNER_UNLOCKED && after.lease == LogonLeaseState::Free && !agent_was_launched && !d.owner_confirmed && !hands_over,
                        || format!("풀린 콘솔을 계속 받는다: {}", shown()),
                    );
                    // 원격이 풀었을 수 있는 데스크톱(인계 중 · 원격 로그온 표시가 살아 있음)이면 받기를 잇더라도 먼저 잠근다
                    let locked = d.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. }));
                    violations.check(!(logon_phase_is_handing_over(phase) || remote_logon_pending) || locked, || format!("원격이 푼 데스크톱을 잠그지 않고 받는다: {}", shown()));
                }
            }
        }
        violations.assert_none(checked);
    }

    /// 콘솔에 **다른 사용자**(주인이 아닌 계정 — 풀림 · 잠김 둘 다)가 있으면 어느 출발 상태 · 어느 관찰에서도 받지 않는다: net 을 띄우지 않고
    /// (= 도우미도 뜨지 않는다), 떠 있던 net · 뷰어 세션은 내리며, 쉼으로 간다. 주인 앱을 그 콘솔에 띄우거나 뷰어를 `hostHandover` 로 넘기는
    /// 것(뷰어가 자동 재접속한다) · 그 사람의 데스크톱을 원격이 넘겨받은 것으로 보는 것("인계됨" · 인계 파일)도 금지. 끝나는 콘솔 표시가
    /// 있어도 같다. 출발 상태 76 × 관찰 41,472.
    #[test]
    fn exhaustive_another_users_console_is_never_received() {
        let phases = exhaustive_phases();
        let observations: Vec<_> =
            exhaustive_observations().into_iter().filter(|o| o.console_session.is_some() && matches!(o.console_user, LogonConsoleUser::OtherUser { .. })).collect();
        assert_eq!(observations.len(), 41_472);
        let mut violations = ExhaustiveViolations::default();
        let mut checked = 0u64;
        for &phase in &phases {
            for o in &observations {
                checked += 1;
                let d = decide_logon_service(phase, o);
                let after = observation_after(*o, &d.actions);
                let forbidden = d.actions.iter().find(|a| {
                    matches!(
                        a,
                        A::ApplyRevokeQueue
                            | A::StartNet
                            | A::LaunchOwnerApp { .. }
                            | A::WriteHandoverFile { .. }
                            | A::SignalHandedOver
                            | A::EndViewerSession(LogonServiceByeReason::HostHandover)
                    )
                });
                violations.check(
                    // net 이 내려가 있으면 뷰어 세션도 없다(세션 = net && 뷰어, 판정 함수와 같은 정의)
                    d.next == LogonServicePhase::Resting && forbidden.is_none() && !after.net_running && !d.owner_confirmed,
                    || format!("다른 사용자의 콘솔을 받는다: {phase:?}\n    × {o:?}\n    → {:?} {:?} (금지 동작 {forbidden:?})", d.next, d.actions),
                );
            }
        }
        violations.assert_none(checked);
    }

    /// 끝나는 콘솔 표시가 판정을 바꾸는 곳은 정해져 있다 — 그 밖의 모든 조합에서 표시 없는 판정과 글자까지 같다(출발 상태 76 × 표시 없는
    /// 관찰 36,864 × 표시 셋). 바뀌는 곳: ① 기한 안의 표시 + 그 콘솔의 "주인 · 풀림"(받기를 잇는다 · 원격 로그온 표시가 살아 있으면 쥔
    /// 세션을 끝내 잠근다) ② 기한 안의 표시 + 콘솔 모름(net 을 내리지 않는다) ③ 기한 지난 표시 + "주인 · 풀림" + 도우미를 띄운 적 없는
    /// 뷰어 세션(인계 대기 대신 끝내고 잠근다) ④ 표시(기한 무관) + "주인 · 풀림" + 그런 세션 + 주인 앱의 임대 요청(인계 대신 끝내고 잠금
    /// 깃발 없는 임대 — 원격 로그온 표시가 살아 있으면 깃발은 남는다). 바뀐 판정은 주인 확인 · 임대 · 잠금 깃발을 새로 켜거나 주지 않고,
    /// 주인 앱을 띄우거나 "인계됨"을 보내지 않는다.
    #[test]
    fn exhaustive_an_ending_mark_changes_only_the_decisions_it_is_meant_to() {
        let phases = exhaustive_phases();
        let plain: Vec<_> = exhaustive_observations().into_iter().filter(|o| o.ending_console.is_none()).collect();
        assert_eq!(plain.len(), 36_864);
        // 열거의 어느 콘솔 번호와도 다른 번호
        let elsewhere = Some(LogonEndingConsole { session: 99, until_ms: T0 + 5_000 });
        let mut violations = ExhaustiveViolations::default();
        let (mut checked, mut changed_by_live_mark, mut changed_by_expired_mark) = (0u64, 0u64, 0u64);
        for &phase in &phases {
            let phase_console = match phase {
                LogonServicePhase::Resting => None,
                LogonServicePhase::Receiving { console_session, .. }
                | LogonServicePhase::HandoverPending { console_session, .. }
                | LogonServicePhase::ConsoleUnknown { console_session, .. } => Some(console_session),
            };
            for o in &plain {
                checked += 1;
                let without = decide_logon_service(phase, o);
                let decide_with = |ending_console| decide_logon_service(phase, &LogonServiceObservation { ending_console, ..*o });
                let shown = |name: &str, with: &LogonServiceDecision| {
                    format!("{name}: {phase:?}\n    × {o:?}\n    표시 없음 → {:?} {:?}\n    표시 있음 → {:?} {:?}", without.next, without.actions, with.next, with.actions)
                };
                // 표시가 바꾼 판정은 주인 확인을 새로 켜지 않고, 주인 앱을 띄우거나 "인계됨"을 보내지 않으며, 임대 · 잠금 깃발 단 임대는
                // 표시 없는 판정도 주던 때에만 준다(원격 로그온 표시가 살아 있으면 깃발은 그대로 남는다)
                let grants = |d: &LogonServiceDecision| d.actions.iter().any(|a| matches!(a, A::GrantLease { .. }));
                let grants_with_lock = |d: &LogonServiceDecision| d.actions.iter().any(|a| matches!(a, A::GrantLease { lock_on_session_end: true, .. }));
                let quiet = |with: &LogonServiceDecision| {
                    (!with.owner_confirmed || without.owner_confirmed)
                        && !with.actions.iter().any(|a| matches!(a, A::LaunchOwnerApp { .. } | A::WriteHandoverFile { .. } | A::SignalHandedOver))
                        && (!grants(with) || grants(&without))
                        && (!grants_with_lock(with) || grants_with_lock(&without))
                };

                let other = decide_with(elsewhere);
                violations.check(other == without, || shown("다른 세션의 표시가 판정을 바꾼다", &other));

                let owner_unlocked_here = o.console_session == Some(CONSOLE) && o.console_user == OWNER_UNLOCKED;
                let live = decide_with(ending(T0 + 5_000));
                if live != without {
                    changed_by_live_mark += 1;
                    let unknown_console_of_the_ending_session = o.console_session.is_none() && phase_console == Some(CONSOLE);
                    violations.check((owner_unlocked_here || unknown_console_of_the_ending_session) && quiet(&live), || shown("기한 안의 표시", &live));
                }

                let expired = decide_with(ending(T0));
                if expired != without {
                    changed_by_expired_mark += 1;
                    // 끝내고 잠그거나, 주인 앱이 임대를 청한 판정이면 끝내고 잠금 깃발 없는 임대를 준다
                    let ends_and_rests = expired.next == LogonServicePhase::Resting
                        && expired.actions.contains(&A::EndViewerSession(R::HostHandover))
                        && (expired.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. })) || grants(&expired));
                    let waited_without_an_agent = o.viewer_session_active && o.logon_agent_session.is_none();
                    violations.check(owner_unlocked_here && waited_without_an_agent && ends_and_rests && quiet(&expired), || shown("기한 지난 표시", &expired));
                }
            }
        }
        violations.assert_none(checked);
        // 바뀌는 조합이 0 이면 위 검사는 아무것도 보지 않은 것이다
        assert!(changed_by_live_mark > 0 && changed_by_expired_mark > 0, "표시가 바꾼 판정: 기한 안 {changed_by_live_mark} · 기한 지남 {changed_by_expired_mark}");
    }

    /// 하네스의 순서 시나리오 S1~S9 — 원격이 푼 데스크톱만 잠그고, 호스트 앞의 로그온은 잠그지 않는다.
    #[test]
    fn harness_sequences_lock_only_desktops_the_remote_unlocked() {
        let step = |console_session, user, viewer: bool, now_ms| LogonServiceObservation {
            console_session,
            net_running: true,
            viewer_session_active: viewer,
            logon_agent_session: Some(LOGON_SCREEN_SESSION),
            now_ms,
            ..obs(user)
        };
        let (logon, owner) = (Some(LOGON_SCREEN_SESSION), Some(OWNER_SESSION));
        let t = |ms: u64| T0 + ms;
        let mut owner_asks_on_other_user = step(logon, OTHER_UNLOCKED, true, t(5));
        owner_asks_on_other_user.lease = LogonLeaseState::Requested;
        // (이름, 관찰 순서, 잠가야 하는가)
        let scenarios: Vec<(&str, Vec<LogonServiceObservation>, bool)> = vec![
            ("S1 잠깐 잠김 · 뷰어 떠남 · 풀림", vec![step(logon, NO_USER, true, t(0)), step(None, NO_USER, true, t(10)), step(owner, OWNER_LOCKED, true, t(100)), step(owner, OWNER_LOCKED, false, t(150)), step(owner, OWNER_UNLOCKED, false, t(200))], true),
            (
                "S2 잠깐 잠김 · 뷰어 떠남 · 모름 한 번 · 풀림",
                vec![
                    step(logon, NO_USER, true, t(0)),
                    step(None, NO_USER, true, t(10)),
                    step(owner, OWNER_LOCKED, true, t(100)),
                    step(owner, OWNER_LOCKED, false, t(150)),
                    step(None, NO_USER, false, t(160)),
                    step(owner, OWNER_LOCKED, false, t(170)),
                    step(owner, OWNER_UNLOCKED, false, t(200)),
                ],
                true,
            ),
            ("S3 콘솔 모름 전에 뷰어 떠남", vec![step(logon, NO_USER, true, t(0)), step(logon, NO_USER, false, t(5)), step(None, NO_USER, false, t(10)), step(owner, OWNER_LOCKED, false, t(100)), step(owner, OWNER_UNLOCKED, false, t(200))], true),
            (
                "S4 표시 동안 두 번째 뷰어",
                vec![
                    step(logon, NO_USER, true, t(0)),
                    step(None, NO_USER, true, t(10)),
                    step(owner, OWNER_LOCKED, true, t(100)),
                    step(owner, OWNER_LOCKED, false, t(150)),
                    step(owner, OWNER_LOCKED, true, t(3_000)),
                    step(owner, OWNER_LOCKED, false, t(4_000)),
                    step(owner, OWNER_UNLOCKED, false, t(4_100)),
                ],
                true,
            ),
            ("S5 10초 뒤 풀림(느린 VM)", vec![step(logon, NO_USER, true, t(0)), step(None, NO_USER, true, t(10)), step(owner, OWNER_LOCKED, true, t(100)), step(owner, OWNER_LOCKED, false, t(150)), step(owner, OWNER_UNLOCKED, false, t(10_101))], true),
            ("S6 뷰어가 떠난 뒤 같은 번호의 로그온", vec![step(logon, NO_USER, true, t(0)), step(logon, NO_USER, false, t(5)), step(logon, OWNER_UNLOCKED, false, t(8_000))], true),
            ("S7 표시 기한 뒤 호스트 앞 로그온", vec![step(logon, NO_USER, true, t(0)), step(logon, NO_USER, false, t(5)), step(logon, OWNER_UNLOCKED, false, t(5 + LOGON_REMOTE_LOGON_GRACE_MS))], false),
            ("S8 원격 세션 없이 호스트 앞 로그온", vec![step(logon, NO_USER, false, t(0)), step(logon, OWNER_UNLOCKED, false, t(5))], false),
            ("S9 다른 사용자 풀림 + 주인 GUI 임대 요청", vec![step(logon, NO_USER, true, t(0)), owner_asks_on_other_user], true),
        ];
        for (name, steps, want_lock) in scenarios {
            let mut phase = LogonServicePhase::Receiving { console_session: LOGON_SCREEN_SESSION, remote_logon_until_ms: None };
            let mut trace = Vec::new();
            let mut locked = false;
            for o in &steps {
                let d = decide_logon_service(phase, o);
                locked |= d.actions.iter().any(|a| matches!(a, A::LockConsoleIfUnlocked { .. }));
                trace.push(format!("{:?}/{:?}/세션 {} → {:?} {:?}", o.console_session, o.console_user, o.viewer_session_active, d.next, d.actions));
                phase = d.next;
            }
            assert_eq!(locked, want_lock, "{name}:\n{}", trace.join("\n"));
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
