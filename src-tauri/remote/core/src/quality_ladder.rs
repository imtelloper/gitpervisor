//! 품질 사다리의 상태 전이(설계서 §6.7). 품질은 인코더를 다시 띄워 바꾼다 — 여기서는 "언제"만 정한다.
//!
//! 판단 신호는 절대 지연이 아니라 **밀린 정도**다. 절대 지연은 RTT 를 그대로 포함해서, RTT 150~200ms 인
//! 중계·원거리 링크에서는 파이프라인이 완벽해도 문턱 아래로 내려가지 않아 한 번 내려간 단에서 영영 못
//! 올라온다. 그래서 `지연 − 이 세션에서 본 최소 지연` 을 쓴다.
//!
//! 밀려도 뷰어가 **받고는 있어야** 혼잡이다 — `VideoAck` 의 마지막 프레임 시각이 표본 사이에 그대로면(뷰어 앱이 섰다 · 링크가
//! 끊겼다) 화질을 내려도 풀리지 않으니 혼잡 타이머를 끊는다. 2026-12-08 실사용: 뷰어 앱이 4~50초씩 멈출 때마다 1080p 호스트가
//! 720p · 540p 로 내려가 20~40초씩 글자가 흐렸다.

/// 단 0 이 원본 품질, 숫자가 클수록 낮다.
pub const QUALITY_RUNG_TOP: u8 = 0;
pub const QUALITY_RUNG_BOTTOM: u8 = 2;

// 아래 넷은 설계서의 [가정] 값이다 — M0 실측으로 고친다.
const STEP_DOWN_EXCESS_MS: u32 = 600;
const STEP_DOWN_AFTER_MS: u64 = 2_000;
const STEP_UP_EXCESS_MS: u32 = 100;
const STEP_UP_AFTER_MS: u64 = 20_000;
/// 직결 최고 상한(단 0 위의 `peak_boost`)을 다시 시도하기까지의 잔잔한 시간 상한과, 이 세션에서 그만두는 실패 횟수.
/// 8~16Mbps 사이의 직결 링크(가정용 업로드)가 20초마다 올렸다 밀리기를 되풀이하지 않게 — 실패할수록 두 배씩 오래 기다리고 세 번이면 그만둔다.
const PEAK_BOOST_RETRY_MAX_MS: u64 = 320_000;
const PEAK_BOOST_FAILURES_MAX: u8 = 3;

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
    /// 뷰어가 `VideoAck` 로 알린 "마지막으로 넘겨받은 프레임의 시각". 표본 사이에 그대로면 그동안 한 장도 못 받은 것이다.
    pub acked_ts_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityLadderDecision {
    Hold,
    /// 쓰던 영상 스트림을 reset 하고 `rung()` 으로 다시 띄운다(새 키프레임).
    StepDown,
    StepUp,
}

#[derive(Debug, Clone)]
pub struct QualityLadder {
    rung: u8,
    /// 단 0 에서 비트레이트 상한을 두 배로 올렸다(직결 최고 상한 — 단 번호와 그 뜻은 그대로 둔다).
    peak_boost: bool,
    /// 경로가 직결이다(net 이 `set_peak_boost_allowed` 로 알린다). 중계 서버는 공유 자원이라 올리지 않는다.
    peak_boost_allowed: bool,
    peak_boost_calm_ms: u64,
    peak_boost_failures: u8,
    min_delay_ms: Option<u32>,
    last_backlog: u32,
    last_acked_ts_ms: Option<u32>,
    congested_since_ms: Option<u64>,
    calm_since_ms: Option<u64>,
}

impl Default for QualityLadder {
    fn default() -> Self {
        Self {
            rung: QUALITY_RUNG_TOP,
            peak_boost: false,
            peak_boost_allowed: false,
            peak_boost_calm_ms: STEP_UP_AFTER_MS,
            peak_boost_failures: 0,
            min_delay_ms: None,
            last_backlog: 0,
            last_acked_ts_ms: None,
            congested_since_ms: None,
            calm_since_ms: None,
        }
    }
}

impl QualityLadder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rung(&self) -> u8 {
        self.rung
    }

    pub fn peak_boost(&self) -> bool {
        self.peak_boost
    }

    /// 경로가 바뀔 때 net 이 부른다(직결 = true). 올려 둔 채 중계로 떨어지면 곧바로 내린다 — 경로 탓이지 실패가 아니라 재시도 대기는
    /// 늘리지 않는다. 다시 허용되면 잔잔함은 그때부터 잰다: 중계에서 잰 잔잔함은 직결 링크의 여유를 말해 주지 않는다.
    pub fn set_peak_boost_allowed(&mut self, allowed: bool) -> QualityLadderDecision {
        let newly_allowed = allowed && !self.peak_boost_allowed;
        if allowed != self.peak_boost_allowed {
            // 경로가 바뀌면 RTT 가 달라진다 — 직결 30ms 에서 잡은 기준선으로 중계 250ms 를 재면 영구 혼잡으로 보인다.
            self.min_delay_ms = None;
        }
        self.peak_boost_allowed = allowed;
        if newly_allowed {
            self.calm_since_ms = None;
        }
        if !allowed && self.peak_boost {
            self.peak_boost = false;
            self.restart_timers();
            return QualityLadderDecision::StepDown;
        }
        QualityLadderDecision::Hold
    }

    pub fn on_ack_sample(&mut self, sample: QualityAckSample) -> QualityLadderDecision {
        // 지연 0 은 정지 화면(새 프레임이 없어 잴 게 없다)이지 빠른 링크가 아니다 — 기준선을 0 으로 굳히면 excess 가 원시 지연(≈RTT)이 되어
        // 중계 링크에서 올라가지 못한다. calm 판정에는 그대로 쓴다.
        // ponytail: 프레임이 드물면(커서 깜빡임 · macOS 1초 재전송) delay 가 프레임 간격만큼 뛴다 — 기준선이 낮게 잡힌 뒤라면 그만큼 excess 로 보인다.
        if sample.delay_ms > 0 {
            self.min_delay_ms = Some(self.min_delay_ms.map_or(sample.delay_ms, |min| min.min(sample.delay_ms)));
        }
        let excess_ms = self.min_delay_ms.map_or(0, |min| sample.delay_ms.saturating_sub(min));
        let backlog = sample.send_queue_frames.saturating_add(sample.decode_queue);
        let backlog_growing = backlog > self.last_backlog;
        self.last_backlog = backlog;
        let viewer_progressed = self.last_acked_ts_ms != Some(sample.acked_ts_ms);
        self.last_acked_ts_ms = Some(sample.acked_ts_ms);

        // 오래 멈추면 혼잡으로 치는 상한은 두지 않는다 — 사다리 바닥이 1.5Mbps 라 500ms 동안 한 장도 못 보내는 링크는 단을 내려도 못 구한다.
        let congested = (excess_ms > STEP_DOWN_EXCESS_MS || backlog_growing) && viewer_progressed;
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
        // 올린 상한이 밀렸으면 단은 그대로 두고 그것부터 내린다 — 이번 실패만큼 다음 시도는 오래 기다린다.
        if lasted(congested_since, STEP_DOWN_AFTER_MS) && self.peak_boost {
            self.peak_boost = false;
            self.peak_boost_failures += 1;
            self.peak_boost_calm_ms = (self.peak_boost_calm_ms * 2).min(PEAK_BOOST_RETRY_MAX_MS);
            self.restart_timers();
            return QualityLadderDecision::StepDown;
        }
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
        let may_boost = self.rung == QUALITY_RUNG_TOP && !self.peak_boost && self.peak_boost_allowed && self.peak_boost_failures < PEAK_BOOST_FAILURES_MAX;
        if may_boost && lasted(calm_since, self.peak_boost_calm_ms) {
            self.peak_boost = true;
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

    /// 500ms 마다(Ack 주기) `duration_ms` 동안 `sample_at(시계)` 가 낸 (지연, 송신 대기, 넘겨받은 프레임 시각)을 넣고 Hold 가 아닌 결정만 모은다.
    fn feed_with(ladder: &mut QualityLadder, clock_ms: &mut u64, duration_ms: u64, sample_at: impl Fn(u64) -> (u32, u32, u32)) -> Vec<QualityLadderDecision> {
        let mut decisions = Vec::new();
        let end = *clock_ms + duration_ms;
        while *clock_ms < end {
            let (delay_ms, send_queue_frames, acked_ts_ms) = sample_at(*clock_ms);
            let decision = ladder.on_ack_sample(QualityAckSample { at_ms: *clock_ms, delay_ms, send_queue_frames, decode_queue: 0, acked_ts_ms });
            if decision != Hold {
                decisions.push(decision);
            }
            *clock_ms += 500;
        }
        decisions
    }

    /// 같은 표본을 넣는다 — 받기는 하는데 밀리는 뷰어라 넘겨받은 프레임 시각이 표본마다 나아간다.
    fn feed(ladder: &mut QualityLadder, clock_ms: &mut u64, duration_ms: u64, delay_ms: u32, send_queue_frames: u32) -> Vec<QualityLadderDecision> {
        feed_with(ladder, clock_ms, duration_ms, |at_ms| (delay_ms, send_queue_frames, at_ms as u32))
    }

    /// 뷰어가 한 장도 못 받는다(뷰어 앱이 섰다): Ack 는 오지만 넘겨받은 프레임 시각이 `acked_ts_ms` 그대로고, 호스트의 최신 캡쳐 시각만
    /// 흘러 지연이 900ms 에서 시계만큼 커지며 송신 대기가 차 있다.
    fn feed_stalled(ladder: &mut QualityLadder, clock_ms: &mut u64, duration_ms: u64, acked_ts_ms: u32) -> Vec<QualityLadderDecision> {
        feed_with(ladder, clock_ms, duration_ms, |at_ms| (900 + (at_ms as u32).saturating_sub(acked_ts_ms), 8, acked_ts_ms))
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
            decisions.push(ladder.on_ack_sample(QualityAckSample { at_ms: clock, delay_ms: 80, send_queue_frames: queue, decode_queue: queue, acked_ts_ms: clock as u32 }));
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

    #[test]
    fn a_viewer_that_receives_nothing_never_steps_the_ladder_down() {
        // 2026-12-08 실사용: 뷰어 앱이 멈춘 동안 지연이 끝없이 커져 1080p 호스트가 720p · 540p 로 내려갔다
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 80, 0), []);
        let stalled_at = clock as u32;
        assert_eq!(feed_stalled(&mut ladder, &mut clock, 30_000, stalled_at), []);
        assert_eq!(ladder.rung(), QUALITY_RUNG_TOP);
    }

    #[test]
    fn congestion_is_timed_again_from_when_the_viewer_resumes() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 80, 0), []);
        // 받으면서 밀리기 1.5초 → 멈춤 5초 → 다시 받으면서 밀리기 1.5초: 앞의 1.5초를 이어 셌다면 여기서 내려갔다
        assert_eq!(feed(&mut ladder, &mut clock, 1_500, 900, 0), []);
        let stalled_at = clock as u32;
        assert_eq!(feed_stalled(&mut ladder, &mut clock, 5_000, stalled_at), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_500, 900, 0), []);
        // 멈춤이 풀린 뒤로 2초를 넘기면 내려간다
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 900, 0), [StepDown]);
        assert_eq!(ladder.rung(), 1);
    }

    #[test]
    fn peak_boost_rises_only_where_allowed_and_backs_off_after_each_failure() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        // 허용 전(중계)에는 아무리 잔잔해도 안 올린다
        assert_eq!(feed(&mut ladder, &mut clock, 60_000, 80, 0), []);
        assert!(!ladder.peak_boost());
        // 직결: 20초 잔잔하면 한 번 올린다 — 단은 0 그대로
        assert_eq!(ladder.set_peak_boost_allowed(true), Hold);
        assert_eq!(feed(&mut ladder, &mut clock, 19_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 30_000, 80, 0), [StepUp]);
        assert!(ladder.peak_boost());
        assert_eq!(ladder.rung(), 0);
        // 밀리면 단은 그대로 두고 그것부터 내린다
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!((ladder.rung(), ladder.peak_boost()), (0, false));
        // 한 번 실패하면 40초, 두 번이면 80초를 기다린다
        assert_eq!(feed(&mut ladder, &mut clock, 39_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 80, 0), [StepUp]);
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(feed(&mut ladder, &mut clock, 79_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 80, 0), [StepUp]);
        // 세 번 실패하면 이 세션에서는 그만둔다
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(feed(&mut ladder, &mut clock, 600_000, 80, 0), []);
        assert_eq!((ladder.rung(), ladder.peak_boost()), (0, false));
    }

    #[test]
    fn falling_back_to_the_relay_drops_peak_boost_without_counting_a_failure() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        ladder.set_peak_boost_allowed(true);
        assert_eq!(feed(&mut ladder, &mut clock, 20_500, 80, 0), [StepUp]);
        assert_eq!(ladder.set_peak_boost_allowed(false), StepDown);
        assert!(!ladder.peak_boost());
        // 이미 내려 있으면 할 일이 없다
        assert_eq!(ladder.set_peak_boost_allowed(false), Hold);
        // 중계 동안 잰 잔잔함은 세지 않는다 · 경로 탓이라 대기는 20초 그대로다
        assert_eq!(feed(&mut ladder, &mut clock, 60_000, 80, 0), []);
        assert_eq!(ladder.set_peak_boost_allowed(true), Hold);
        assert_eq!(feed(&mut ladder, &mut clock, 19_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 80, 0), [StepUp]);
        assert!(ladder.peak_boost());
    }

    #[test]
    fn peak_boost_waits_for_rung_zero() {
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        ladder.set_peak_boost_allowed(true);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(ladder.rung(), 1);
        // 단 1 의 20초 잔잔함은 단 0 으로 올라가는 데 쓰이고, 올린 상한은 단 0 에서 다시 20초 뒤다
        assert_eq!(feed(&mut ladder, &mut clock, 20_500, 80, 0), [StepUp]);
        assert_eq!((ladder.rung(), ladder.peak_boost()), (0, false));
        assert_eq!(feed(&mut ladder, &mut clock, 19_500, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 1_000, 80, 0), [StepUp]);
        assert_eq!((ladder.rung(), ladder.peak_boost()), (0, true));
    }

    #[test]
    fn a_still_screen_without_new_frames_still_steps_up() {
        // 정지 화면은 새 프레임이 없어 넘겨받은 프레임 시각이 그대로지만 지연도 0 이다 — 잔잔한 것이다
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 80, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 2_500, 900, 0), [StepDown]);
        assert_eq!(ladder.rung(), 1);
        let still_since = clock as u32;
        assert_eq!(feed_with(&mut ladder, &mut clock, 20_500, |_| (0, 0, still_since)), [StepUp]);
        assert_eq!(ladder.rung(), QUALITY_RUNG_TOP);
    }

    #[test]
    fn a_still_screen_at_the_start_does_not_pin_the_baseline_to_zero() {
        // 정지 5초(지연 0) 뒤 RTT 250ms 영상: 기준선이 0 이면 excess 250ms 라 올라오지 못한다
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        assert_eq!(feed_with(&mut ladder, &mut clock, 5_000, |_| (0, 0, 0)), []);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 250, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 6_000, 1_400, 4), [StepDown, StepDown]);
        let mut ups = Vec::new();
        for _ in 0..50 {
            ups.extend(feed(&mut ladder, &mut clock, 500, 250, 0));
            ups.extend(feed(&mut ladder, &mut clock, 500, 290, 0));
        }
        assert_eq!(ups, [StepUp, StepUp]);
        assert_eq!(ladder.rung(), QUALITY_RUNG_TOP);
    }

    #[test]
    fn the_baseline_is_learned_again_after_a_path_change() {
        // 직결 30ms 로 기준선을 잡고 중계 250ms 로 바뀌면 기준선을 새로 잡아야 한다
        let (mut ladder, mut clock) = (QualityLadder::new(), 0);
        ladder.set_peak_boost_allowed(true);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 30, 0), []);
        ladder.set_peak_boost_allowed(false);
        assert_eq!(feed(&mut ladder, &mut clock, 5_000, 250, 0), []);
        assert_eq!(feed(&mut ladder, &mut clock, 6_000, 1_400, 4), [StepDown, StepDown]);
        let mut ups = Vec::new();
        for _ in 0..50 {
            ups.extend(feed(&mut ladder, &mut clock, 500, 250, 0));
            ups.extend(feed(&mut ladder, &mut clock, 500, 290, 0));
        }
        assert_eq!(ups, [StepUp, StepUp]);
    }
}
