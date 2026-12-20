//! 인코더 후보 전이(설계서 §6.1, §6.9). 별도 시험 없이 **실제 캡쳐**로 고른다 — 시험 결과를 캐시하면
//! 로컬 LLM 이 VRAM 을 채운 뒤 시작한 세션에서 죽은 하드웨어 인코더에 계속 매달린다.
//!
//! 횟수는 세션 누적이 아니라 **연속 실패**로 센다. 캡쳐 자식은 정상 상황에서도 죽으므로(해상도·모니터
//! 변경, UAC) 누적으로 세면 긴 세션이 저절로 끝난다.

/// 캡쳐를 띄운 뒤 첫 FLV 영상 태그를 기다리는 시간. 넘으면 부르는 쪽이 자식을 죽이고 `on_first_frame_timeout`.
pub const ENCODER_FIRST_FRAME_TIMEOUT_MS: u64 = 2_000;
const FAILURES_BEFORE_NEXT_CANDIDATE: u32 = 2;
const FAILURES_BEFORE_END_ON_LAST_CANDIDATE: u32 = 5;
/// 같은 후보를 다시 띄우기 전 대기 — 연속 실패 1·2·3·4회째. 상한 2초.
const RESTART_BACKOFF_MS: [u64; 4] = [200, 500, 1_000, 2_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderFallbackStep {
    /// 같은 후보를 `delay_ms` 뒤에 다시 띄운다.
    Retry { delay_ms: u64 },
    /// `candidate` 번 후보로 내려가 바로 띄운다 — 뷰어에 `HostNotice { encoderFallback }` 를 보낸다.
    NextCandidate { candidate: usize },
    /// 마지막 후보까지 실패 — 세션을 끝내며 사유를 보낸다.
    EndSession,
}

/// 후보 목록(예: Windows 의 gsc → h264_mf → h264_mf_sw)은 도우미가 갖고, 여기는 번호만 다룬다. 채택 결과는 세션 동안만 산다.
#[derive(Debug, Clone)]
pub struct EncoderFallback {
    candidate_count: usize,
    candidate: usize,
    /// 지금 후보가 이 세션에서 프레임을 낸 적이 있는가. 없으면 실패 한 번에 바로 내려간다(§6.1 채택 단계).
    candidate_proven: bool,
    consecutive_failures: u32,
}

impl EncoderFallback {
    pub fn new(candidate_count: usize) -> Self {
        Self { candidate_count: candidate_count.max(1), candidate: 0, candidate_proven: false, consecutive_failures: 0 }
    }

    pub fn candidate(&self) -> usize {
        self.candidate
    }

    /// 지금 후보의 연속 실패 수 — 로그에 "몇 번째 다시 띄우기인가"를 적는다(다음 후보로 넘어가면 0).
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// 지금 후보가 이만큼 연속으로 실패하면 다음 후보로(마지막 후보면 세션 끝으로) 간다 — 로그의 "retry n/m" 의 m.
    pub fn failures_allowed(&self) -> u32 {
        if self.candidate + 1 >= self.candidate_count {
            FAILURES_BEFORE_END_ON_LAST_CANDIDATE
        } else {
            FAILURES_BEFORE_NEXT_CANDIDATE
        }
    }

    pub fn on_first_frame(&mut self) {
        self.candidate_proven = true;
        self.consecutive_failures = 0;
    }

    /// 첫 프레임이 2초 안에 오지 않았다 — 다음 후보가 있으면 횟수와 무관하게 내려간다.
    pub fn on_first_frame_timeout(&mut self) -> EncoderFallbackStep {
        self.on_failure(true)
    }

    /// 캡쳐 자식이 종료했다(프레임을 내던 중이든 내기 전이든).
    pub fn on_capture_exited(&mut self) -> EncoderFallbackStep {
        self.on_failure(!self.candidate_proven)
    }

    fn on_failure(&mut self, give_up_on_candidate_now: bool) -> EncoderFallbackStep {
        self.consecutive_failures += 1;
        let on_last_candidate = self.candidate + 1 >= self.candidate_count;
        if on_last_candidate {
            if self.consecutive_failures >= FAILURES_BEFORE_END_ON_LAST_CANDIDATE {
                return EncoderFallbackStep::EndSession;
            }
        } else if give_up_on_candidate_now || self.consecutive_failures >= FAILURES_BEFORE_NEXT_CANDIDATE {
            self.candidate += 1;
            self.candidate_proven = false;
            self.consecutive_failures = 0;
            return EncoderFallbackStep::NextCandidate { candidate: self.candidate };
        }
        let backoff_index = (self.consecutive_failures as usize - 1).min(RESTART_BACKOFF_MS.len() - 1);
        EncoderFallbackStep::Retry { delay_ms: RESTART_BACKOFF_MS[backoff_index] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use EncoderFallbackStep::{EndSession, NextCandidate, Retry};

    #[test]
    fn first_frame_timeout_moves_to_the_next_candidate() {
        let mut fallback = EncoderFallback::new(4);
        assert_eq!(fallback.candidate(), 0);
        assert_eq!(fallback.on_first_frame_timeout(), NextCandidate { candidate: 1 });
        // 채택 단계에서는 프레임을 못 내고 죽은 후보도 한 번에 넘긴다
        assert_eq!(fallback.on_capture_exited(), NextCandidate { candidate: 2 });
        fallback.on_first_frame();
        // 프레임을 내던 후보가 다시 띄운 뒤 2초를 넘겨도 마찬가지다
        assert_eq!(fallback.on_first_frame_timeout(), NextCandidate { candidate: 3 });
        assert_eq!(fallback.candidate(), 3);
    }

    #[test]
    fn two_consecutive_failures_move_to_the_next_candidate() {
        let mut fallback = EncoderFallback::new(3);
        fallback.on_first_frame();
        assert_eq!(fallback.failures_allowed(), 2);
        assert_eq!(fallback.on_capture_exited(), Retry { delay_ms: 200 });
        assert_eq!(fallback.on_capture_exited(), NextCandidate { candidate: 1 });
        assert_eq!(fallback.on_capture_exited(), NextCandidate { candidate: 2 });
        assert_eq!(fallback.failures_allowed(), 5, "the last candidate");
    }

    #[test]
    fn a_first_frame_resets_the_consecutive_count() {
        let mut fallback = EncoderFallback::new(3);
        fallback.on_first_frame();
        // 긴 세션의 모니터 변경 다섯 번 — 매번 다시 프레임이 나오면 후보도 세션도 그대로다
        for _ in 0..5 {
            assert_eq!(fallback.on_capture_exited(), Retry { delay_ms: 200 });
            fallback.on_first_frame();
        }
        assert_eq!(fallback.candidate(), 0);
    }

    #[test]
    fn five_consecutive_failures_on_the_last_candidate_end_the_session() {
        let mut fallback = EncoderFallback::new(2);
        assert_eq!(fallback.on_first_frame_timeout(), NextCandidate { candidate: 1 });
        fallback.on_first_frame();
        let steps: Vec<_> = (0..4).map(|_| fallback.on_capture_exited()).collect();
        assert_eq!(steps, [Retry { delay_ms: 200 }, Retry { delay_ms: 500 }, Retry { delay_ms: 1_000 }, Retry { delay_ms: 2_000 }]);
        assert_eq!(fallback.on_capture_exited(), EndSession);

        // 마지막 후보는 프레임을 한 번도 못 내도 넘길 곳이 없다 — 시간 초과도 같은 계수로 센다
        let mut only_x264 = EncoderFallback::new(1);
        for _ in 0..4 {
            assert!(matches!(only_x264.on_first_frame_timeout(), Retry { .. }));
        }
        assert_eq!(only_x264.on_first_frame_timeout(), EndSession);
    }
}
