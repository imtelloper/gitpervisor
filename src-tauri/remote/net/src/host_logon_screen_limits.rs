//! net `--logon-mode` 의 로그온 화면 상한(DOCS/remote-logon-screen-design.md §4.6 · 검토 M4 · §9-Q13).
//!
//! 로그온 화면에서 원격이 할 수 있는 것은 그 PC 앞에 앉은 사람과 같다(다른 계정 암호 추측 · 보안 질문 재설정 …) — 기기 키를
//! 훔친 사람의 시도 속도를 기기마다 묶는다. 둘 다 `[가정]` 값이라 실사용감은 VM 실기에서 다시 본다.

// P3 의 `--logon-mode` 세션 시작부가 쓴다.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{HashMap, VecDeque};

use crate::host::ViewerKey;

pub const LOGON_SCREEN_SESSIONS_PER_PEER_PER_HOUR: usize = 6;
pub const LOGON_SCREEN_SESSION_WINDOW_MS: u64 = 60 * 60 * 1000;
/// 사용자 데스크톱(주인 확인 · 인계)에 닿지 못한 채 이만큼 지나면 세션을 끝낸다.
pub const LOGON_SCREEN_MAX_UNREACHED_MS: u64 = 15 * 60 * 1000;

/// 기기별 최근 한 시간의 세션 시작 시각. 핸드셰이크를 통과한 허용 기기만 여기 오므로 키 수는 사본의 기기 수를 넘지 않는다.
#[derive(Debug, Default)]
pub struct LogonScreenSessionLimiter {
    starts_by_peer: HashMap<ViewerKey, VecDeque<u64>>,
}

impl LogonScreenSessionLimiter {
    /// 상한 안이면 시작을 세고 참. 거절한 시도는 세지 않는다 — 거절이 창을 밀어 영영 못 들어오게 하지 않는다.
    pub fn try_start_session(&mut self, peer: &ViewerKey, now_ms: u64) -> bool {
        let starts = self.starts_by_peer.entry(*peer).or_default();
        while starts.front().is_some_and(|&started| now_ms.saturating_sub(started) >= LOGON_SCREEN_SESSION_WINDOW_MS) {
            starts.pop_front();
        }
        if starts.len() >= LOGON_SCREEN_SESSIONS_PER_PEER_PER_HOUR {
            return false;
        }
        starts.push_back(now_ms);
        true
    }
}

pub fn logon_screen_session_overdue(session_started_ms: u64, reached_user_desktop: bool, now_ms: u64) -> bool {
    !reached_user_desktop && now_ms.saturating_sub(session_started_ms) >= LOGON_SCREEN_MAX_UNREACHED_MS
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpv_remote_core::host_address::ENDPOINT_ID_BYTES;

    const DESK: ViewerKey = [1u8; ENDPOINT_ID_BYTES];
    const LAPTOP: ViewerKey = [2u8; ENDPOINT_ID_BYTES];
    const T0: u64 = 10_000_000;

    #[test]
    fn six_sessions_per_peer_per_sliding_hour() {
        let mut limiter = LogonScreenSessionLimiter::default();
        for i in 0..LOGON_SCREEN_SESSIONS_PER_PEER_PER_HOUR as u64 {
            assert!(limiter.try_start_session(&DESK, T0 + i * 60_000), "{i}번째");
        }
        assert!(!limiter.try_start_session(&DESK, T0 + 10 * 60_000), "일곱 번째는 거절");
        assert!(limiter.try_start_session(&LAPTOP, T0 + 10 * 60_000), "기기마다 따로 센다");
        // 거절은 세지 않으므로 첫 시작이 한 시간을 벗어나는 순간 한 자리가 난다
        assert!(!limiter.try_start_session(&DESK, T0 + LOGON_SCREEN_SESSION_WINDOW_MS - 1));
        assert!(limiter.try_start_session(&DESK, T0 + LOGON_SCREEN_SESSION_WINDOW_MS));
        assert!(!limiter.try_start_session(&DESK, T0 + LOGON_SCREEN_SESSION_WINDOW_MS), "자리는 하나만 났다");
        assert!(limiter.try_start_session(&DESK, T0 + LOGON_SCREEN_SESSION_WINDOW_MS + 60_000));
    }

    #[test]
    fn unreached_session_ends_after_fifteen_minutes() {
        assert!(!logon_screen_session_overdue(T0, false, T0 + LOGON_SCREEN_MAX_UNREACHED_MS - 1));
        assert!(logon_screen_session_overdue(T0, false, T0 + LOGON_SCREEN_MAX_UNREACHED_MS));
        assert!(!logon_screen_session_overdue(T0, true, T0 + 10 * LOGON_SCREEN_MAX_UNREACHED_MS), "사용자 데스크톱에 닿았으면 끝내지 않는다");
        assert!(!logon_screen_session_overdue(T0, false, T0 - 5), "시계가 뒤로 가도 끝내지 않는다");
    }
}
