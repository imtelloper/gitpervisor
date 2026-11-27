//! 품질 사다리의 상태 전이(설계서 §6.7). 품질은 인코더를 다시 띄워 바꾼다 — 여기서는 "언제"만 정한다.
//!
//! 판단 신호는 절대 지연이 아니라 **밀린 정도**다. 절대 지연은 RTT 를 그대로 포함해서, RTT 150~200ms 인
//! 중계·원거리 링크에서는 파이프라인이 완벽해도 문턱 아래로 내려가지 않아 한 번 내려간 단에서 영영 못
//! 올라온다. 그래서 `지연 − 이 세션에서 본 최소 지연` 을 쓴다.

/// 단 0 이 원본 품질, 숫자가 클수록 낮다.
pub const QUALITY_RUNG_TOP: u8 = 0;
pub const QUALITY_RUNG_BOTTOM: u8 = 2;

// 아래 넷은 설계서의 [가정] 값이다 — M0 실측으로 고친다.
const STEP_DOWN_EXCESS_MS: u32 = 600;
const STEP_DOWN_AFTER_MS: u64 = 2_000;
const STEP_UP_EXCESS_MS: u32 = 100;
const STEP_UP_AFTER_MS: u64 = 20_000;

/// `VideoAck` 를 받은 순간에만 뜨는 표본. Ack 사이의 값은 Ack 주기만큼 톱니로 올라 판단에 쓸 수 없다.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityAckSample {
    pub at_ms: u64,
    /// 호스트의 최신 캡쳐 시각 − 뷰어가 그렸다고 알린 프레임의 시각.
    pub delay_ms: u32,
    /// 호스트 net 의 송신 대기 프레임 수.
    pub send_queue_frames: u32,
    /// 뷰어의 `VideoAck.decodeQueue`.
    pub decode_queue: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityLadderDecision {
    Hold,
    /// 쓰던 영상 스트림을 reset 하고 `rung()` 으로 다시 띄운다(새 키프레임).
    StepDown,
    StepUp,
}

#[derive(Debug, Clone, Default)]
pub struct QualityLadder {
    rung: u8,
    min_delay_ms: Option<u32>,
    last_backlog: u32,
    congested_since_ms: Option<u64>,
    calm_since_ms: Option<u64>,
}

impl QualityLadder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rung(&self) -> u8 {
        self.rung
    }

    pub fn on_ack_sample(&mut self, sample: QualityAckSample) -> QualityLadderDecision {
        let min_delay = self.min_delay_ms.map_or(sample.delay_ms, |min| min.min(sample.delay_ms));
        self.min_delay_ms = Some(min_delay);
        let excess_ms = sample.delay_ms - min_delay;
        let backlog = sample.send_queue_frames.saturating_add(sample.decode_queue);
        let backlog_growing = backlog > self.last_backlog;
        self.last_backlog = backlog;

        let congested = excess_ms > STEP_DOWN_EXCESS_MS || backlog_growing;
        let calm = excess_ms < STEP_UP_EXCESS_MS && sample.send_queue_frames == 0;
        let congested_since = congested.then(|| *self.congested_since_ms.get_or_insert(sample.at_ms));
        let calm_since = calm.then(|| *self.calm_since_ms.get_or_insert(sample.at_ms));
        if !congested {
            self.congested_since_ms = None;
        }
        if !calm {
            self.calm_since_ms = None;
        }

        let lasted = |since: Option<u64>, needed_ms: u64| since.is_some_and(|since| sample.at_ms.saturating_sub(since) >= needed_ms);
        if lasted(congested_since, STEP_DOWN_AFTER_MS) && self.rung < QUALITY_RUNG_BOTTOM {
            self.rung += 1;
            self.restart_timers();
            return QualityLadderDecision::StepDown;
        }
        if lasted(calm_since, STEP_UP_AFTER_MS) && self.rung > QUALITY_RUNG_TOP {
            self.rung -= 1;
            self.restart_timers();
            return QualityLadderDecision::StepUp;
        }
        QualityLadderDecision::Hold
    }

    /// 단을 바꾼 직후의 표본은 옛 실행의 것이다 — 새 단에서 처음부터 다시 잰다.
    fn restart_timers(&mut self) {
        self.congested_since_ms = None;
        self.calm_since_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use QualityLadderDecision::{Hold, StepDown, StepUp};

    /// 500ms 마다(Ack 주기) `duration_ms` 동안 같은 표본을 넣고 Hold 가 아닌 결정만 모은다.
    fn feed(ladder: &mut QualityLadder, clock_ms: &mut u64, duration_ms: u64, delay_ms: u32, send_queue_frames: u32) -> Vec<QualityLadderDecision> {
        let mut decisions = Vec::new();
        let end = *clock_ms + duration_ms;
        while *clock_ms < end {
            let decision = ladder.on_ack_sample(QualityAckSample { at_ms: *clock_ms, delay_ms, send_queue_frames, decode_queue: 0 });
            if decision != Hold {
                decisions.push(decision);
            }
            *clock_ms += 500;
        }
        decisions
    }

    #[test]
    fn stepping_has_hysteresis_and_stops_at_floor_and_ceiling() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        // 천장: 아무리 잔잔해도 단 0 위로는 안 간다
        assert_eq!(feed(&mut ladder, &mut clock, 60_000, 80, 0), []);
        assert_eq!(ladder.rung(), 0);
        // 두 문턱 사이(증가분 300ms)는 어느 쪽으로도 안 움직인다
        assert_eq!(feed(&mut ladder, &mut clock, 60_000, 380, 0), []);
        // 2초에 못 미치는 튐은 내려가지 않는다
        assert_eq!(feed(&mut ladder, &mut clock, 1_500, 900, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 80, 0), []);
        // 2초를 넘기면 한 단, 이어지면 또 한 단, 바닥에서는 멈춘다
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(ladder.rung(), 1);
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(ladder.rung(), QUALITY_RUNG_BOTTOM);
        assert_eq!(feed(&mut ladder, &mut clock, 30_000, 900, 0), []);
        assert_eq!(ladder.rung(), QUALITY_RUNG_BOTTOM);
        // 올라가기는 20초가 끊기지 않아야 한다 — 19.5초에 한 번 튀면 처음부터 다시 센다
        assert_eq!(feed(&mut ladder, &mut clock, 19_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 500, 380, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 19_500, 80, 0), []);
        // 송신 대기가 남아 있으면 지연이 낮아도 올라가지 않는다
        assert_eq!(feed(&mut ladder, &mut clock, 30_000, 80, 3), []);
        assert_eq!(feed(&mut ladder, &mut clock, 20_500, 80, 0), [StepUp]);
        assert_eq!(ladder.rung(), 1);
    }

    #[test]
    fn growing_backlog_steps_down_even_when_delay_looks_fine() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        let mut decisions = Vec::new();
        for queue in 0..=5 {
            decisions.push(ladder.on_ack_sample(QualityAckSample { at_ms: clock, delay_ms: 80, send_queue_frames: queue, decode_queue: queue }));
            clock += 500;
        }
        assert_eq!(decisions, [Hold, Hold, Hold, Hold, Hold, StepDown]);
    }

    #[test]
    fn stable_200ms_rtt_link_returns_to_rung_zero() {
        // RTT 200ms 인 중계 링크: 파이프라인이 완벽해도 지연은 250ms 아래로 내려가지 않는다
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 250, 0), []);
        // 혼잡으로 바닥까지 내려간다
        assert_eq!(feed(&mut ladder, &mut clock, 6_000, 1_400, 4), [StepDown, StepDown]);
        assert_eq!(ladder.rung(), QUALITY_RUNG_BOTTOM);
        // 혼잡이 걷히면 지연은 다시 250~290ms. 절대 지연 규칙(< 100ms)이면 여기서 영영 못 올라온다
        let mut ups = Vec::new();
        for _ in 0..50 {
            ups.extend(feed(&mut ladder, &mut clock, 500, 250, 0));
            ups.extend(feed(&mut ladder, &mut clock, 500, 290, 0));
        }
        assert_eq!(ups, [StepUp, StepUp]);
        assert_eq!(ladder.rung(), QUALITY_RUNG_TOP);
    }
}
