//! 뷰어가 재는 링크 상태(DOCS/remote-rustdesk-adoption-design.md §2 B-1 · conn-1).
//!
//! 정지 화면에서는 호스트가 프레임을 보내지 않아 영상 도착만으로는 끊김과 멈춘 화면을 가를 수 없다. 뷰어 net 이 1초마다
//! `Ping` 을 보내고, 호스트가 `Pong` 으로 답하는 동안은 화면이 멈춰 있어도 링크는 살아 있다. 끊는 시점은 QUIC idle(30초)
//! 그대로다 — 이것은 표시일 뿐이다(multipath · migration 이 같은 연결을 살릴 수 있다).
//!
//! `Ping.nonce` 에 보낸 시각(이 세션의 ms, u32 로 자른 값)을 싣는다 — 호스트가 그대로 돌려주므로 따로 장부를 두지 않고 RTT 를 잰다.

/// 뷰어 net 이 `Ping` 을 보내는 주기(경로 폴링 틱에 얹는다).
pub const VIEWER_PING_INTERVAL_MS: u64 = 1_000;
/// 호스트에서 아무것도(제어 메시지 · 영상) 이만큼 받지 못하면 "연결 불안정"이다. [가정 — 실측 없음] 짧으면 Wi-Fi 순간 끊김에도 깜빡인다.
pub const VIEWER_LINK_UNSTABLE_SILENCE_MS: u64 = 2_500;
/// 상태가 그대로여도 RTT 가 바뀌었으면 이 간격으로 다시 알린다.
pub const VIEWER_LINK_RTT_REPORT_MS: u64 = 2_000;
/// 이보다 오래된(또는 미래의) nonce 를 실은 Pong 은 RTT 로 치지 않는다 — 늦게 닿은 옛 답 · 호스트가 지어낸 값.
const VIEWER_PONG_MAX_RTT_MS: u32 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerLinkHealth {
    Ok { rtt_ms: u32 },
    Unstable { silent_ms: u64 },
}

/// 판정(순수). `rtt_ms` = 마지막 Pong 의 왕복 — None 이면 Pong 을 한 번도 못 받았다(옛 호스트) → 판정하지 않는다.
/// 정지 화면이어도 Pong 이 오면 `last_heard_ms` 가 나아가 Ok 다 — 이것이 정지와 끊김을 가른다.
pub fn judge_viewer_link(now_ms: u64, last_heard_ms: u64, rtt_ms: Option<u32>) -> Option<ViewerLinkHealth> {
    let rtt_ms = rtt_ms?;
    let silent_ms = now_ms.saturating_sub(last_heard_ms);
    Some(if silent_ms >= VIEWER_LINK_UNSTABLE_SILENCE_MS { ViewerLinkHealth::Unstable { silent_ms } } else { ViewerLinkHealth::Ok { rtt_ms } })
}

/// 세션 하나의 링크 상태 장부. 시각은 부르는 쪽이 넣는다(이 세션이 시작된 뒤의 ms).
#[derive(Debug, Default)]
pub struct ViewerLinkHealthTracker {
    last_heard_ms: u64,
    rtt_ms: Option<u32>,
    /// GUI 에 마지막으로 **넣은** 상태와 그 시각 — 못 넣었으면 다음 틱이 다시 낸다.
    reported: Option<(ViewerLinkHealth, u64)>,
}

impl ViewerLinkHealthTracker {
    pub fn ping_nonce(now_ms: u64) -> u32 {
        now_ms as u32
    }

    /// 호스트에서 무엇이든(제어 메시지 · 영상 프레임) 받았다.
    pub fn on_heard(&mut self, now_ms: u64) {
        self.last_heard_ms = self.last_heard_ms.max(now_ms);
    }

    /// Pong 하나 — 그럴듯한 nonce 면 왕복(ms)을 돌려준다. 어떤 Pong 이든 들은 것으로는 친다.
    pub fn on_pong(&mut self, now_ms: u64, nonce: u32) -> Option<u32> {
        self.on_heard(now_ms);
        let rtt_ms = (now_ms as u32).wrapping_sub(nonce);
        if rtt_ms > VIEWER_PONG_MAX_RTT_MS {
            return None;
        }
        self.rtt_ms = Some(rtt_ms);
        Some(rtt_ms)
    }

    pub fn rtt_ms(&self) -> Option<u32> {
        self.rtt_ms
    }

    pub fn health(&self, now_ms: u64) -> Option<ViewerLinkHealth> {
        judge_viewer_link(now_ms, self.last_heard_ms, self.rtt_ms)
    }

    /// GUI 에 알릴 것이 있는가 — Ok ↔ Unstable 이 바뀌었거나, Ok 의 RTT 가 바뀐 채 `VIEWER_LINK_RTT_REPORT_MS` 가 지났다.
    pub fn report_due(&self, now_ms: u64) -> Option<ViewerLinkHealth> {
        let health = self.health(now_ms)?;
        let due = match (self.reported, health) {
            (None, _) => true,
            (Some((ViewerLinkHealth::Ok { rtt_ms: before }, at)), ViewerLinkHealth::Ok { rtt_ms }) => before != rtt_ms && now_ms.saturating_sub(at) >= VIEWER_LINK_RTT_REPORT_MS,
            (Some((ViewerLinkHealth::Unstable { .. }, _)), ViewerLinkHealth::Unstable { .. }) => false,
            (Some(_), _) => true,
        };
        due.then_some(health)
    }

    pub fn note_reported(&mut self, health: ViewerLinkHealth, now_ms: u64) {
        self.reported = Some((health, now_ms));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_that_never_answers_ping_is_not_judged() {
        // 옛 호스트: Pong 이 없으면 아무리 조용해도 판정하지 않는다(지금 동작 그대로)
        let mut link = ViewerLinkHealthTracker::default();
        link.on_heard(1_000);
        assert_eq!(link.health(60_000), None);
        assert_eq!(link.report_due(60_000), None);
        assert_eq!(judge_viewer_link(60_000, 0, None), None);
    }

    #[test]
    fn silence_past_the_threshold_is_unstable_and_any_receipt_restores_it_at_once() {
        let mut link = ViewerLinkHealthTracker::default();
        let nonce = ViewerLinkHealthTracker::ping_nonce(1_000);
        assert_eq!(link.on_pong(1_040, nonce), Some(40));
        assert_eq!(link.health(1_040 + VIEWER_LINK_UNSTABLE_SILENCE_MS - 1), Some(ViewerLinkHealth::Ok { rtt_ms: 40 }));
        assert_eq!(link.health(1_040 + VIEWER_LINK_UNSTABLE_SILENCE_MS), Some(ViewerLinkHealth::Unstable { silent_ms: VIEWER_LINK_UNSTABLE_SILENCE_MS }));
        // 영상 프레임 하나 · Pong 하나 — 무엇이든 받으면 곧바로 Ok
        link.on_heard(5_000);
        assert_eq!(link.health(5_000), Some(ViewerLinkHealth::Ok { rtt_ms: 40 }));
        // 정지 화면: 영상은 없어도 1초마다 Pong 이 오면 내내 Ok 다
        for second in 6..20u64 {
            let sent = second * 1_000;
            link.on_pong(sent + 30, ViewerLinkHealthTracker::ping_nonce(sent));
            assert_eq!(link.health(sent + 999), Some(ViewerLinkHealth::Ok { rtt_ms: 30 }));
        }
    }

    #[test]
    fn implausible_pongs_count_as_heard_but_not_as_rtt() {
        let mut link = ViewerLinkHealthTracker::default();
        link.on_pong(10_000, ViewerLinkHealthTracker::ping_nonce(9_950));
        // 미래의 nonce · 1분 넘은 nonce
        assert_eq!(link.on_pong(80_000, ViewerLinkHealthTracker::ping_nonce(90_000)), None);
        assert_eq!(link.on_pong(80_000, ViewerLinkHealthTracker::ping_nonce(10_000)), None);
        assert_eq!(link.rtt_ms(), Some(50));
        assert_eq!(link.health(80_000), Some(ViewerLinkHealth::Ok { rtt_ms: 50 }));
        // u32 로 자른 시각이 한 바퀴 돌아도 왕복은 맞다
        let sent = u64::from(u32::MAX) - 10;
        assert_eq!(link.on_pong(sent + 25, ViewerLinkHealthTracker::ping_nonce(sent)), Some(25));
    }

    #[test]
    fn reports_go_out_on_change_and_rtt_refreshes_at_most_every_two_seconds() {
        let mut link = ViewerLinkHealthTracker::default();
        link.on_pong(1_020, ViewerLinkHealthTracker::ping_nonce(1_000));
        let first = link.report_due(1_020).unwrap();
        assert_eq!(first, ViewerLinkHealth::Ok { rtt_ms: 20 });
        // 못 넣었으면(note_reported 없음) 다음 틱에도 낸다
        assert_eq!(link.report_due(1_500), Some(first));
        link.note_reported(first, 1_500);
        // RTT 가 그대로면 내지 않는다 · 바뀌어도 2초 전에는 내지 않는다
        assert_eq!(link.report_due(3_000), None);
        link.on_pong(2_035, ViewerLinkHealthTracker::ping_nonce(2_000));
        assert_eq!(link.report_due(2_035), None);
        assert_eq!(link.report_due(1_500 + VIEWER_LINK_RTT_REPORT_MS), Some(ViewerLinkHealth::Ok { rtt_ms: 35 }));
        link.note_reported(ViewerLinkHealth::Ok { rtt_ms: 35 }, 3_500);
        // 불안정으로 바뀌면 곧바로 · 불안정이 이어지는 동안은 다시 내지 않는다
        let unstable_at = 2_035 + VIEWER_LINK_UNSTABLE_SILENCE_MS;
        let unstable = link.report_due(unstable_at).unwrap();
        assert!(matches!(unstable, ViewerLinkHealth::Unstable { .. }));
        link.note_reported(unstable, unstable_at);
        assert_eq!(link.report_due(unstable_at + 5_000), None);
        // 돌아오면 곧바로
        link.on_heard(unstable_at + 6_000);
        assert_eq!(link.report_due(unstable_at + 6_000), Some(ViewerLinkHealth::Ok { rtt_ms: 35 }));
    }
}
