//! 원격 입력이 닿지 않는 상태를 뷰어에 알리는 규칙(설계서 §7.5). 재는 것은 OS 백엔드(`control_reach_windows`)이고
//! 여기는 "언제 무엇을 알리는가"만 정한다.
//!
//! 언제 재는가: 세션 동안 `CONTROL_REACH_PROBE_INTERVAL_MS` 마다 주 루프가 한 번(입력이 올 때마다 재지 않는다 — 입력은 초당
//! 수백 건이고, 보기 전용 세션은 입력이 없어도 보안 화면을 알아야 한다). 그 간격이 알림의 상한이기도 하다: 상태가 재는 족족
//! 뒤집혀도 초당 한 건이라, 뷰어 net 이 호스트를 끊는 기준(10초에 50건 — net 의 `VIEWER_HOST_NOTICES_PER_WINDOW_MAX`)에 닿지 않는다.

use gpv_remote_core::wire::{RemoteHostNoticeKind, RemotePermission};

pub(crate) const CONTROL_REACH_PROBE_INTERVAL_MS: u64 = 1_000;

// 닿지 않는 상태를 재는 백엔드는 아직 Windows 뿐이다 — 다른 OS 의 빌드에서는 두 변형을 만드는 곳이 테스트밖에 없다.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesktopControlReach {
    Reachable,
    /// 전경 창의 프로세스가 도우미보다 높은 무결성 수준이다(또는 그 토큰을 열지 못했다) — 넣은 입력을 OS 가 조용히 버린다.
    ElevatedWindowInFront,
    /// 입력 데스크톱을 열지 못한다(UAC 확인 · 잠금 화면) — 입력이 닿지 않고 화면도 잡히지 않는다.
    SecureDesktop,
}

/// 세션 하나가 뷰어에 마지막으로 알린 상태. 세션마다 새로 만든다 — 새 세션의 뷰어는 앞 세션이 들은 것을 모른다.
pub(crate) struct ControlReachNotices {
    told: DesktopControlReach,
}

impl ControlReachNotices {
    pub(crate) fn new() -> Self {
        Self { told: DesktopControlReach::Reachable }
    }

    /// 방금 잰 상태를 넣는다. 돌려주는 것은 뷰어에 보낼 알림 — 같은 상태가 이어지는 동안에는 다시 보내지 않고, 풀리면
    /// `ControlRestored` 를 한 번 보낸다(뷰어의 표시는 스스로 사라지지 않는다).
    pub(crate) fn observe(&mut self, observed: DesktopControlReach, permission: RemotePermission) -> Option<RemoteHostNoticeKind> {
        // 보기 전용 세션은 넣는 입력이 없고 승격 창도 화면에는 그대로 보인다 — 알릴 일이 아니다.
        let state = match (observed, permission) {
            (DesktopControlReach::ElevatedWindowInFront, RemotePermission::View) => DesktopControlReach::Reachable,
            _ => observed,
        };
        if state == self.told {
            return None;
        }
        self.told = state;
        Some(match state {
            DesktopControlReach::Reachable => RemoteHostNoticeKind::ControlRestored,
            DesktopControlReach::ElevatedWindowInFront => RemoteHostNoticeKind::ElevatedWindow,
            DesktopControlReach::SecureDesktop => RemoteHostNoticeKind::SecureDesktop,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DesktopControlReach::{ElevatedWindowInFront, Reachable, SecureDesktop};

    #[test]
    fn a_state_is_told_once_and_its_end_is_told_once() {
        let mut notices = ControlReachNotices::new();
        let mut told = |observed| notices.observe(observed, RemotePermission::Control);
        // 닿는 상태로 시작한다 — 알릴 것이 없다
        assert_eq!(told(Reachable), None);
        assert_eq!(told(ElevatedWindowInFront), Some(RemoteHostNoticeKind::ElevatedWindow));
        // 승격 창이 앞에 있는 동안 잴 때마다 다시 보내지 않는다
        assert_eq!(told(ElevatedWindowInFront), None);
        assert_eq!(told(ElevatedWindowInFront), None);
        assert_eq!(told(Reachable), Some(RemoteHostNoticeKind::ControlRestored));
        assert_eq!(told(Reachable), None);
        // 다시 생기면 다시 알린다
        assert_eq!(told(ElevatedWindowInFront), Some(RemoteHostNoticeKind::ElevatedWindow));
        // UAC 창이 뜨고(보안 화면) 허용한 뒤 승격 창이 앞에 남는 흐름 — 바뀔 때마다 한 번씩
        assert_eq!(told(SecureDesktop), Some(RemoteHostNoticeKind::SecureDesktop));
        assert_eq!(told(SecureDesktop), None);
        assert_eq!(told(ElevatedWindowInFront), Some(RemoteHostNoticeKind::ElevatedWindow));
        assert_eq!(told(Reachable), Some(RemoteHostNoticeKind::ControlRestored));
    }

    #[test]
    fn a_view_only_session_hears_about_the_secure_desktop_but_not_about_elevated_windows() {
        let mut notices = ControlReachNotices::new();
        let mut told = |observed| notices.observe(observed, RemotePermission::View);
        assert_eq!(told(ElevatedWindowInFront), None);
        assert_eq!(told(SecureDesktop), Some(RemoteHostNoticeKind::SecureDesktop));
        // 보안 화면에서 승격 창으로 넘어가면 보기 전용 세션에는 "풀렸다"다 — 화면이 다시 보인다
        assert_eq!(told(ElevatedWindowInFront), Some(RemoteHostNoticeKind::ControlRestored));
        assert_eq!(told(Reachable), None);
    }

    #[test]
    fn a_flapping_state_stays_under_the_viewers_notice_limit() {
        // 뷰어 net 은 10초에 50건을 넘기는 호스트를 끊는다(gpv-remote-net 의 viewer.rs — 이 크레이트는 그 값을 링크하지 않는다)
        const VIEWER_NOTICES_PER_10S_MAX: u64 = 50;
        let mut notices = ControlReachNotices::new();
        let probes_in_10s = 10_000 / CONTROL_REACH_PROBE_INTERVAL_MS;
        let sent = (0..probes_in_10s)
            .filter(|probe| notices.observe(if probe % 2 == 0 { ElevatedWindowInFront } else { Reachable }, RemotePermission::Control).is_some())
            .count() as u64;
        // 잴 때마다 뒤집히는 최악에서 잰 횟수만큼 나간다
        assert_eq!(sent, probes_in_10s);
        assert!(sent * 2 <= VIEWER_NOTICES_PER_10S_MAX, "{sent} notices in 10 s leave no room for the other notice kinds");
    }
}
