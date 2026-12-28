//! macOS 감독이 받기 상태 기계(`logon_service_decision`)에 넣을 콘솔 관찰을 만드는 순수 변환(DOCS/remote-logon-screen-design.md §7.1 · §8.2 L1).
//!
//! 입력은 `SCDynamicStore` 의 `State:/Users/ConsoleUser` 한 번 읽은 값이다(실제 읽기 · 알림은 L2 감독 몫). 상태 기계는 Windows 와
//! 같은 함수 하나다 — 맥의 차이는 이 어댑터가 만드는 값(uid 문자열 · 세션 번호 · "잠긴 주인 세션은 받지 않는다")으로만 들어간다.
//! OS 호출이 없어 어느 OS 에서나 테스트된다.

// L2 감독이 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use crate::logon_service_decision::{classify_logon_console_user, LogonConsoleUser};

/// 맥의 잠금 화면은 사용자 세션 안이라 로그인 창 에이전트가 없다(§7.1 끝) — `LogonServiceObservation.locked_owner_session_receivable` 에 넣는다.
pub const MACOS_LOCKED_OWNER_SESSION_RECEIVABLE: bool = false;
// [미확인] 로그인 창에서 콘솔 사용자 이름이 이 값(또는 없음)으로 온다는 것은 공개 보고 기준 — L0 실기에서 확인(ⓔ)
pub const MACOS_LOGIN_WINDOW_CONSOLE_USER_NAME: &str = "loginwindow";

/// 맥 콘솔은 하나뿐이고 세션 번호 대신 이 고정값을 쓴다. Windows 상태 기계는 "번호가 바뀜"을 로그오프 → 새 로그온 화면으로 보고
/// 인계 없이 끊는데, 맥에서 로그인 때 `SessionInfo` 의 세션 번호가 바뀌면 인계(`hostHandover`)가 통째로 사라진다 — 그 번호는 미실측이라
/// 기대지 않는다. 맥의 전환은 전부 콘솔 사용자(로그인 창 · 주인 · 다른 사용자)로 드러난다.
pub const MACOS_CONSOLE_SESSION: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacosConsoleUserSnapshot<'a> {
    /// `None` = 키가 없거나 콘솔 사용자가 없다.
    pub name: Option<&'a str>,
    pub uid: Option<u32>,
    /// 주인 세션이 잠겼는가 — 맥에서는 잠긴 주인 세션을 받지 않으므로 이 값은 "인계(풀림)인가 끊기(잠김)인가"만 가른다.
    // [미확인] root 감독이 사용자 세션의 잠김을 읽는 수단 — 모르면 거짓(로그인 직후는 풀려 있다). L0 실기에서 확인(ⓔ · ⓕ)
    pub screen_locked: bool,
}

/// `(console_session, console_user)` — 그대로 `LogonServiceObservation` 의 두 칸이 된다. 사용자 이름은 있는데 uid 가 없으면 누구인지
/// 모르므로 콘솔을 모름(전환 중)으로 둔다 — 받는 쪽으로 기울지 않고, 잠글 대상을 모르니 잠그지도 않는다.
pub fn macos_logon_console_observation(snapshot: &MacosConsoleUserSnapshot, owner_uid: u32) -> (Option<u32>, LogonConsoleUser) {
    let at_login_window = match snapshot.name.map(str::trim) {
        None | Some("") => true,
        Some(name) => name == MACOS_LOGIN_WINDOW_CONSOLE_USER_NAME,
    };
    if at_login_window {
        return (Some(MACOS_CONSOLE_SESSION), LogonConsoleUser::NoUser);
    }
    let Some(uid) = snapshot.uid else { return (None, LogonConsoleUser::NoUser) };
    (Some(MACOS_CONSOLE_SESSION), classify_logon_console_user(Some(&uid.to_string()), &owner_uid.to_string(), snapshot.screen_locked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logon_service_decision::{
        decide_logon_service, LogonLeaseState, LogonServiceAction as A, LogonServiceByeReason as R, LogonServiceObservation, LogonServicePhase,
        LogonStoreState, LOGON_HANDOVER_DEADLINE_MS, LOGON_REMOTE_LOGON_GRACE_MS,
    };

    const OWNER_UID: u32 = 501;
    const T0: u64 = 1_000_000;
    const CONSOLE: Option<u32> = Some(MACOS_CONSOLE_SESSION);

    fn snapshot(name: Option<&'static str>, uid: Option<u32>, screen_locked: bool) -> MacosConsoleUserSnapshot<'static> {
        MacosConsoleUserSnapshot { name, uid, screen_locked }
    }

    #[test]
    fn console_snapshot_table() {
        let table = [
            (snapshot(None, None, false), (CONSOLE, LogonConsoleUser::NoUser)),
            (snapshot(Some("loginwindow"), Some(0), false), (CONSOLE, LogonConsoleUser::NoUser)),
            (snapshot(Some(" "), None, false), (CONSOLE, LogonConsoleUser::NoUser)),
            (snapshot(Some("kim"), Some(OWNER_UID), false), (CONSOLE, LogonConsoleUser::Owner { locked: false })),
            (snapshot(Some("kim"), Some(OWNER_UID), true), (CONSOLE, LogonConsoleUser::Owner { locked: true })),
            (snapshot(Some("lee"), Some(502), false), (CONSOLE, LogonConsoleUser::OtherUser { locked: false })),
            // GUI 로 로그인한 root 는 주인이 아니다
            (snapshot(Some("root"), Some(0), false), (CONSOLE, LogonConsoleUser::OtherUser { locked: false })),
            // 누구인지 모르면 콘솔도 모름
            (snapshot(Some("kim"), None, false), (None, LogonConsoleUser::NoUser)),
        ];
        for (input, expected) in table {
            assert_eq!(macos_logon_console_observation(&input, OWNER_UID), expected, "{input:?}");
        }
    }

    fn observe(input: MacosConsoleUserSnapshot, net_running: bool, viewer_session_active: bool) -> LogonServiceObservation {
        let (console_session, console_user) = macos_logon_console_observation(&input, OWNER_UID);
        LogonServiceObservation {
            store: LogonStoreState::Ready,
            lease_pipe_ready: true,
            service_stopping: false,
            console_session,
            console_user,
            lease: LogonLeaseState::Free,
            net_running,
            viewer_session_active,
            logon_agent_session: None,
            agent_launch_held: false,
            ending_console: None,
            locked_owner_session_receivable: MACOS_LOCKED_OWNER_SESSION_RECEIVABLE,
            now_ms: T0,
        }
    }

    /// §4.3 표의 맥 줄 — Windows 와 같은 상태 기계에 어댑터 출력을 넣는다.
    #[test]
    fn mac_rows_of_the_receive_table() {
        let login_window = snapshot(Some("loginwindow"), Some(0), false);
        let owner = |locked| snapshot(Some("kim"), Some(OWNER_UID), locked);
        let receiving = LogonServicePhase::Receiving { console_session: MACOS_CONSOLE_SESSION, remote_logon_until_ms: None };

        // 로그인 창 → 받는다
        let d = decide_logon_service(LogonServicePhase::Resting, &observe(login_window, false, false));
        assert_eq!((d.next, d.actions), (receiving, vec![A::ApplyRevokeQueue, A::StartNet]));

        // 잠긴 주인 세션은 맥에서 받지 않는다(Windows 는 받는다) · 풀린 주인 · 다른 사용자도 쉼
        for user in [owner(true), owner(false), snapshot(Some("lee"), Some(502), false)] {
            let d = decide_logon_service(LogonServicePhase::Resting, &observe(user, false, false));
            assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![]), "{user:?}");
        }

        // 원격으로 주인이 로그인 → 인계 대기 + 앱 기동(§7.1 로그인 뒤 인계)
        let d = decide_logon_service(receiving, &observe(owner(false), true, true));
        let deadline_ms = T0 + LOGON_HANDOVER_DEADLINE_MS;
        assert_eq!(d.next, LogonServicePhase::HandoverPending { console_session: MACOS_CONSOLE_SESSION, deadline_ms, viewer_released: false });
        assert_eq!(d.actions, vec![A::WriteHandoverFile { console_session: MACOS_CONSOLE_SESSION, deadline_ms }, A::LaunchOwnerApp { console_session: MACOS_CONSOLE_SESSION }]);
        assert!(d.owner_confirmed);

        // 받는 중 잠긴 주인 → 잠그지 않고 끝낸다(이미 잠겼다)
        let d = decide_logon_service(receiving, &observe(owner(true), true, true));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::EndViewerSession(R::ConsoleUserChanged), A::StopNet]));

        // 다른 사용자 → consoleUserChanged 로 끝내고 풀려 있으면 잠근다
        let d = decide_logon_service(receiving, &observe(snapshot(Some("lee"), Some(502), false), true, true));
        assert_eq!(d.next, LogonServicePhase::Resting);
        assert_eq!(
            d.actions,
            vec![A::EndViewerSession(R::ConsoleUserChanged), A::LockConsoleIfUnlocked { console_session: MACOS_CONSOLE_SESSION }, A::StopNet]
        );

        // 누구인지 모름(전환 중) → 세션을 이어 간 채 기다린다 — 맥은 번호가 고정이라 정해지면 같은 번호로 돌아와 다시 판정한다
        let d = decide_logon_service(receiving, &observe(snapshot(Some("kim"), None, false), true, true));
        let unknown = LogonServicePhase::ConsoleUnknown { console_session: MACOS_CONSOLE_SESSION, handover_deadline_ms: None, remote_logon_until_ms: Some(T0 + LOGON_REMOTE_LOGON_GRACE_MS), since_ms: T0 };
        assert_eq!((d.next, d.actions), (unknown, vec![]));
        let d = decide_logon_service(unknown, &observe(owner(false), true, true));
        assert_eq!(d.next, LogonServicePhase::HandoverPending { console_session: MACOS_CONSOLE_SESSION, deadline_ms, viewer_released: false });

        // 앞의 사람이 로그인 창에서 직접 로그인(뷰어 없음) → 인계할 것이 없다
        let d = decide_logon_service(receiving, &observe(owner(false), true, false));
        assert_eq!((d.next, d.actions), (LogonServicePhase::Resting, vec![A::StopNet]));
    }
}
