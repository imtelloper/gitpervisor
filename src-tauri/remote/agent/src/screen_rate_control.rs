//! stc 캡쳐 자식의 화질 눈금 제어(계약 §2) — 순수 구조체. 재료는 "보냈는데 아직 안 그려진 장"뿐이다: 장마다 보낸 시각을 적어 두고
//! 뷰어의 `drawn` 이 오르면 그 장이 보낸 뒤 얼마 만에 그려졌는지 재고, 뷰어 안에서 쓴 시간(디코드 줄 · 디코드 · 그리기 — 요청에 실려 온다)을 뺀
//! 것을 밀림으로 본다. 실행에서 본 가장 작은 밀림을 바닥(왕복)으로 보고(요청 창이 말해 주는 왕복의 범위로 묶는다), 그것을 뺀 나머지(밀린
//! 시간)가 길면 눈금을 올리고(거칠게) 짧으면 내린다(곱게). 뷰어의 시간을 빼는 까닭: 디코드가 느린 뷰어(4K · 스칼라 판)는 장을 거칠게 해도
//! 빨라지지 않는데, 밀림에 섞이면 빠른 길에서도 가장 거친 눈금에 붙었다.
//!
//! 대역을 재서 캡쳐 시각을 정하지 않는다 — 장은 뷰어의 요청으로만 나가고, 이 구조체는 다음 장의 눈금 하나만 정한다(설계서 §8 규칙 3 · 4).
//! 숫자는 링크 모의로 골랐다(10장면 × 2 · 8 · 20Mbps, RTT 20ms, 1080p, 실제 부호화 · 디코드 시간 — 설계서 §10.3). 실제 망에서는 아직 안 쟀다.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpv_screen_codec::ScreenCodecProfile;

/// 실행의 첫 눈금. 12 로 시작하면 첫 장(초기화 장)이 사진 많은 화면에서 1.5MB 라 8Mbps 에서 1.5초 걸렸다.
const SCREEN_RATE_START_QUALITY: u8 = 40;
/// 가장 고운 눈금 — 쉬는 동안도, 빠른 길에서도 이보다 내리지 않는다. 0 까지 내리면 읽느라 멈춘 뒤 바뀌는 첫 화면이 그 눈금으로 나가,
/// 사진 많은 화면 한 장이 1.3MB · 지도 끌기(2Mbps)가 15초 밀렸다. 글자 · 단색은 눈금과 상관없이 무손실 층이 맡고, 사진은 이 눈금에서 37~41dB 다.
const SCREEN_RATE_FINEST_QUALITY: u8 = 36;
/// 가장 거친 눈금. 48 에서는 글자가 읽히지만 흰 바탕에 격자 잡음이 보였고, 멈춘 곳은 다시 보내지 않으므로 그 흠집이 화면에 남는다.
/// 모의에서 44 · 48 · 63 의 지연 차이는 잡음 안이었다.
const SCREEN_RATE_COARSEST_QUALITY: u8 = 44;
/// 큰 블록 프로필의 가장 거친 눈금 — 그림을 432p 에서 720p 로 키운 만큼 눈금이 더 거칠어져야 장 수가 남는다(52 면 2Mbps 군중 동영상이 7장이었다).
/// 멈춘 곳은 다시 보내지 않으므로 흠집이 남는 것은 같다 — 8화소 격자의 얼룩이 stc2 432p 눈금 44 를 넘지 않는 가장 거친 값이 58 이다(거르기가 지운다. 60 은 넘는다).
const SCREEN_RATE_COARSEST_QUALITY_LARGE_BLOCK: u8 = 58;
/// 초기화 장(뷰어의 [새로 고침] · 디코드 실패 뒤)의 눈금. 사진도 45dB 이상이고, 1080p 사진 전체 화면(약 1.1MB)이 2Mbps 에서도 뷰어가
/// 초기화를 다시 청하는 간격(`REMOTE_SCREEN_RESET_REPEAT_MS` 5초) 안에 닿는다.
const SCREEN_RATE_RESET_QUALITY: u8 = 28;
/// 밀린 시간이 이보다 길면 올린다. 60/20 · 200/50 은 모의에서 이 쌍(120/30)보다 나빴다.
const SCREEN_RATE_BEHIND_HIGH: Duration = Duration::from_millis(120);
/// 밀린 시간이 이보다 짧으면 내린다. 두 문턱 사이는 그대로 둔다 — 그 띠가 진동을 막는다.
const SCREEN_RATE_BEHIND_LOW: Duration = Duration::from_millis(30);
/// 한 번에 올리는 눈금 [가정]. 내릴 때는 1씩이다 — 밀리기 시작하면 빨리 빠져나오고, 여유는 천천히 쓴다.
const SCREEN_RATE_UP_STEP: u8 = 4;
/// 내린 뒤 다음으로 내리기까지 [가정].
const SCREEN_RATE_DOWN_INTERVAL: Duration = Duration::from_millis(500);
/// 보낸 장이 모두 그려진 뒤 이만큼 장을 내지 않았으면 쉬는 중이다 [가정].
const SCREEN_RATE_IDLE_AFTER: Duration = Duration::from_secs(1);
/// 쉬는 동안 한 눈금씩 내리는 간격 [가정] — 다음 변화가 고운 눈금으로 나가게.
const SCREEN_RATE_IDLE_DOWN_INTERVAL: Duration = Duration::from_millis(250);
/// 가장 거친 눈금에서도 이만큼 내내 밀리면 바닥이 낡았다고 본다 [가정].
const SCREEN_RATE_FLOOR_STALE_AFTER: Duration = Duration::from_secs(3);

/// 요청 창(`up_to − drawn`)이 말해 주는 바닥의 범위 — 자식은 왕복을 모르지만 뷰어가 왕복으로 창을 정한다(`screen-codec-client.ts` 의
/// `screenRequestWindow`: 40ms 아래면 2, 그 위로 33ms 마다 하나씩, 많아야 5). 아래는 그 창이 뜻하는 가장 짧은 왕복, 위는 가장 긴 왕복 +
/// 파이프 · 창 사이의 전달 몫 33ms [가정] 다. 위가 없으면 큰 장만 오가는 느린 길에서 "가장 작은 밀림"도 전송 시간이라 바닥이 초 단위로 굳어 눈금이 오르지 않았고
/// (슬라이드 2Mbps 에서 11.8초 밀림), 아래가 없으면 왕복이 길어진 길(직결 → 중계)을 막힌 길로 본다.
fn lag_floor_bounds(request_window: u32) -> (Duration, Option<Duration>) {
    let ms = |ms: u32| Duration::from_millis(u64::from(ms));
    match request_window {
        0..=2 => (Duration::ZERO, Some(ms(40 + 33))),
        3..=4 => (ms(40 + 33 * (request_window - 3)), Some(ms(40 + 33 * (request_window - 2) + 33))),
        _ => (ms(40 + 33 * 2), None),
    }
}

#[derive(Debug)]
struct ScreenFrameInFlight {
    sent_at: Instant,
    quality: u8,
    is_reset: bool,
    /// 초기화 장이거나 그 뒤에 줄 선 장 — 화면 전체를 나르는 시간이 밀림에 들어 있어 눈금 판단에 쓰지 않는다.
    waits_for_a_reset: bool,
}

#[derive(Debug)]
pub(crate) struct ScreenRateControl {
    quality: u8,
    /// 가장 거친 눈금 — 스트림 프로필이 정한다. 측정 틀(가짜 도우미 빌드)만 바꾼다.
    coarsest: u8,
    /// 보냈는데 아직 그려졌다는 소식이 없는 장. 앞이 가장 오래된 장이다.
    in_flight: VecDeque<ScreenFrameInFlight>,
    /// 지금까지 그려진 장 수(누계). `in_flight` 의 앞 장 번호와 같다.
    drawn: u32,
    /// 이 실행에서 본 가장 작은 밀림 — 낡으면 `stuck` 이 다시 잡는다.
    floor: Option<Duration>,
    /// 가장 거친 눈금에서 HIGH 넘게 밀리기 시작한 시각과 그 뒤 본 가장 작은 밀림.
    stuck: Option<(Instant, Duration)>,
    last_change: Instant,
    /// 길이 빈(보낸 장이 모두 그려진) 시각 — 쉬는 시간은 여기부터 센다. 보낸 때부터 세면 느린 길에서 소식을 기다린 시간이 쉰 시간이 되어,
    /// 밀렸다는 소식이 온 바로 그때 눈금이 고와졌다.
    link_empty_since: Instant,
}

impl ScreenRateControl {
    pub(crate) fn new(now: Instant, profile: ScreenCodecProfile) -> Self {
        let coarsest = if profile == ScreenCodecProfile::LargeBlock { SCREEN_RATE_COARSEST_QUALITY_LARGE_BLOCK } else { SCREEN_RATE_COARSEST_QUALITY };
        #[cfg(feature = "fake-agent")]
        let coarsest = crate::capture_corpus::fake_coarsest_quality().unwrap_or(coarsest);
        Self { quality: SCREEN_RATE_START_QUALITY, coarsest, in_flight: VecDeque::new(), drawn: 0, floor: None, stuck: None, last_change: now, link_empty_since: now }
    }

    pub(crate) fn quality(&self) -> u8 {
        self.quality
    }

    /// 초기화 장의 눈금 — 밀려서 더 거칠어진 실행에서도 사용자가 청한 장은 선명하게 간다.
    pub(crate) fn reset_quality(&self) -> u8 {
        SCREEN_RATE_RESET_QUALITY
    }

    /// `quality` = 이 장을 실제로 만든 눈금(초기화 장 · 상한을 넘어 다시 만든 장은 `quality()` 와 다르다).
    pub(crate) fn on_frame_sent(&mut self, quality: u8, is_reset: bool, now: Instant) {
        let waits_for_a_reset = is_reset || self.in_flight.iter().any(|frame| frame.is_reset);
        self.in_flight.push_back(ScreenFrameInFlight { sent_at: now, quality, is_reset, waits_for_a_reset });
    }

    /// `drawn` = 뷰어가 그렸거나 버린 장 수(누계 — 줄어든 값 · 보낸 것보다 큰 값은 무시하고 자른다), `request_window` = 같은 요청의 창,
    /// `in_viewer` = 마지막으로 끝낸 장이 뷰어에 닿은 뒤 그려지기까지. 뷰어가 부풀려 적어도 자기 화면이 고와질 뿐이다.
    pub(crate) fn on_drawn(&mut self, drawn: u32, request_window: u32, in_viewer: Duration, now: Instant) {
        let (least_floor, most_floor) = lag_floor_bounds(request_window);
        while drawn > self.drawn {
            let Some(ScreenFrameInFlight { sent_at, quality, waits_for_a_reset, .. }) = self.in_flight.pop_front() else { break };
            self.drawn += 1;
            if self.in_flight.is_empty() {
                self.link_empty_since = now;
            }
            let lag = now.saturating_duration_since(sent_at).saturating_sub(in_viewer);
            let seen = self.floor.map_or(lag, |floor| floor.min(lag));
            self.floor = Some(seen);
            let floor = most_floor.map_or(seen, |most| seen.min(most)).max(least_floor);
            // 지금 눈금으로 만든 장만 본다 — 바꾸기 전에 길에 올라 있던 장의 밀림으로 한 번 더 바꾸면 그 효과를 보기 전에 끝까지 간다.
            if quality != self.quality || waits_for_a_reset {
                continue;
            }
            let mut behind = lag.saturating_sub(floor);
            // 가장 거친 눈금으로도 못 따라잡은 채 STALE 동안 갔다 — 길이 막힌 것이 아니라 왕복 자체가 길어졌다(직결 → 중계 · 망 바뀜).
            // 바닥은 줄어들기만 하므로 그대로 두면 실행이 끝날 때까지 가장 거친 눈금에 붙는다. 그동안 본 가장 작은 밀림을 새 바닥으로 삼는다.
            // ponytail: 왕복이 HIGH 보다 덜 길어지면 두 문턱 사이에 머물러 그때 눈금에 남는다 — 밀림만으로는 대역에 맞춘 자리와 가를 수 없다.
            // 장 크기와 밀림을 함께 보면(크기와 상관없는 몫 = 왕복) 가를 수 있다.
            if self.quality >= self.coarsest && behind > SCREEN_RATE_BEHIND_HIGH {
                let (since, least) = self.stuck.get_or_insert((now, lag));
                *least = (*least).min(lag);
                if now.saturating_duration_since(*since) >= SCREEN_RATE_FLOOR_STALE_AFTER {
                    let least = *least;
                    self.stuck = None;
                    // 창이 왕복의 위를 말해 주면 그보다 긴 밀림은 왕복이 아니라 막힌 길이다 — 바닥을 올리지 않는다.
                    if most_floor.is_none() {
                        self.floor = Some(least);
                        behind = lag - least;
                    }
                }
            } else {
                self.stuck = None;
            }
            if behind > SCREEN_RATE_BEHIND_HIGH && self.quality < self.coarsest {
                self.change_to(self.quality.saturating_add(SCREEN_RATE_UP_STEP).min(self.coarsest), now);
            } else if behind < SCREEN_RATE_BEHIND_LOW && self.quality > SCREEN_RATE_FINEST_QUALITY && now.saturating_duration_since(self.last_change) >= SCREEN_RATE_DOWN_INTERVAL {
                self.change_to(self.quality - 1, now);
            }
        }
    }

    /// 장을 내지 않는 동안 주기적으로 부른다(부르는 간격은 상관없다).
    pub(crate) fn on_idle_tick(&mut self, now: Instant) {
        let idle = self.in_flight.is_empty() && now.saturating_duration_since(self.link_empty_since) >= SCREEN_RATE_IDLE_AFTER;
        if idle && self.quality > SCREEN_RATE_FINEST_QUALITY && now.saturating_duration_since(self.last_change) >= SCREEN_RATE_IDLE_DOWN_INTERVAL {
            self.change_to(self.quality - 1, now);
        }
    }

    /// 한 장이 상한을 넘어 더 거친 눈금으로 다시 부호화했다 — 다음 장도 그 눈금부터다(이 제어의 가장 거친 눈금까지만. 그 장 하나는 코덱의
    /// 가장 거친 눈금까지 갈 수 있다).
    pub(crate) fn raise_to(&mut self, quality: u8, now: Instant) {
        let quality = quality.min(self.coarsest);
        if quality > self.quality {
            self.change_to(quality, now);
        }
    }

    fn change_to(&mut self, quality: u8, now: Instant) {
        self.quality = quality;
        self.last_change = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 가짜 길 하나: 송신은 한 줄(FIFO)로 `bytes_per_ms` 씩 내보내고, 편도 `one_way_ms` 뒤 닿아 하나씩 `decode_ms` 걸려 그려진다. 뷰어는 그릴 때마다
    /// 요청(drawn, drawn + 창)을 보내고 그것이 편도 뒤 호스트에 닿는다. 호스트는 몫이 있고 화면이 바뀌는 동안 fps 간격으로 장을 낸다.
    struct FakeLink {
        bytes_per_ms: f64,
        one_way_ms: u64,
        decode_ms: u64,
        /// (이 시각부터, 편도) — 실행 도중 길이 바뀐다(직결 → 중계).
        one_way_later: Option<(u64, u64)>,
    }

    /// 뷰어의 `screenRequestWindow` 와 같은 식(왕복 ms → 창).
    fn viewer_window(rtt_ms: u64) -> u32 {
        if rtt_ms < 40 { 2 } else { (3 + (rtt_ms - 40) / 33).min(5) as u32 }
    }

    /// 장 크기 — 눈금이 하나 오를 때마다 8% 작아진다(사진 · 영상 조각이 섞인 화면의 꼴).
    fn frame_bytes(quality: u8) -> f64 {
        1_600_000.0 * 0.92f64.powi(i32::from(quality))
    }

    /// `changing_ms` 동안 화면이 바뀌고 그 뒤 `idle_ms` 동안 멈춘다. 돌려주는 것은 1ms 마다의 눈금.
    fn run(link: &FakeLink, changing_ms: u64, idle_ms: u64) -> Vec<u8> {
        run_with_window_extra(link, 0, changing_ms, idle_ms)
    }

    /// `window_extra` = [화면] 단계의 보정 — 캡쳐 자식(`ScreenPullState`)처럼 청한 창보다 그만큼 더 내고, 눈금 제어에는 뷰어가 청한 창을 넘긴다.
    fn run_with_window_extra(link: &FakeLink, window_extra: u32, changing_ms: u64, idle_ms: u64) -> Vec<u8> {
        const FRAME_INTERVAL_MS: u64 = 33;
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut control = ScreenRateControl::new(start, ScreenCodecProfile::Screen);
        let (mut sent, mut up_to, mut link_free_ms, mut viewer_free_ms, mut next_capture_ms) = (0u32, 2 + window_extra, 0u64, 0u64, 0u64);
        // 호스트에 닿을 요청: (닿는 시각, drawn, 창, 뷰어 안에서 쓴 ms)
        let mut requests: VecDeque<(u64, u32, u32, u64)> = VecDeque::new();
        let mut drawn_count = 0u32;
        let mut qualities = Vec::new();
        for now_ms in 0..changing_ms + idle_ms {
            while requests.front().is_some_and(|&(arrives, ..)| arrives <= now_ms) {
                let (_, drawn, window, in_viewer_ms) = requests.pop_front().unwrap();
                up_to = up_to.max(drawn + window + window_extra);
                control.on_drawn(drawn, window, Duration::from_millis(in_viewer_ms), at(now_ms));
            }
            let changing = now_ms < changing_ms;
            let one_way_ms = match link.one_way_later {
                Some((from_ms, later)) if now_ms >= from_ms => later,
                _ => link.one_way_ms,
            };
            if changing && sent < up_to && now_ms >= next_capture_ms {
                let bytes = frame_bytes(control.quality());
                control.on_frame_sent(control.quality(), sent == 0, at(now_ms));
                sent += 1;
                next_capture_ms = now_ms + FRAME_INTERVAL_MS;
                link_free_ms = link_free_ms.max(now_ms) + (bytes / link.bytes_per_ms).ceil() as u64;
                let arrived_ms = link_free_ms + one_way_ms;
                viewer_free_ms = viewer_free_ms.max(arrived_ms) + link.decode_ms;
                drawn_count += 1;
                requests.push_back((viewer_free_ms + one_way_ms, drawn_count, viewer_window(2 * one_way_ms), viewer_free_ms - arrived_ms));
            } else if !changing {
                control.on_idle_tick(at(now_ms));
            }
            qualities.push(control.quality());
        }
        qualities
    }

    fn changes(qualities: &[u8]) -> usize {
        qualities.windows(2).filter(|pair| pair[0] != pair[1]).count()
    }

    #[test]
    fn a_fast_link_settles_on_the_finest_quality_and_stays() {
        // 800Mbps · RTT 20ms — 1080p 한 장도 몇 ms 면 간다
        let qualities = run(&FakeLink { bytes_per_ms: 100_000.0, one_way_ms: 10, decode_ms: 5, one_way_later: None }, 20_000, 0);
        assert_eq!(*qualities.last().unwrap(), SCREEN_RATE_FINEST_QUALITY, "{:?}", &qualities[qualities.len() - 10..]);
        // 처음 눈금에서 내려가기만 했다
        assert!(qualities.windows(2).all(|pair| pair[1] <= pair[0]));
        assert_eq!(changes(&qualities), usize::from(SCREEN_RATE_START_QUALITY - SCREEN_RATE_FINEST_QUALITY));
    }

    #[test]
    fn a_slow_link_climbs_to_a_coarser_quality_and_holds_it_without_oscillating() {
        // 2Mbps · RTT 100ms
        let qualities = run(&FakeLink { bytes_per_ms: 250.0, one_way_ms: 50, decode_ms: 5, one_way_later: None }, 30_000, 0);
        let settled = *qualities.last().unwrap();
        assert!(settled > SCREEN_RATE_START_QUALITY, "settled at {settled}");
        // 마지막 15초 동안 눈금이 움직이지 않는다
        let tail = &qualities[15_000..];
        assert_eq!(changes(tail), 0, "{:?}", tail.iter().copied().collect::<std::collections::BTreeSet<_>>());
    }

    #[test]
    fn a_middle_link_settles_between_the_fast_and_slow_ones() {
        // 8Mbps · RTT 60ms
        let qualities = run(&FakeLink { bytes_per_ms: 1_000.0, one_way_ms: 30, decode_ms: 5, one_way_later: None }, 30_000, 0);
        let settled = *qualities.last().unwrap();
        let slow = *run(&FakeLink { bytes_per_ms: 250.0, one_way_ms: 50, decode_ms: 5, one_way_later: None }, 30_000, 0).last().unwrap();
        assert!(settled > SCREEN_RATE_FINEST_QUALITY && settled < slow, "middle {settled}, slow {slow}");
        assert!(changes(&qualities[15_000..]) <= 1, "middle link kept moving");
    }

    /// [화면] 단계가 창을 넓힌 실행(부드럽게 +1 — 길에 장이 하나 더 있다)도 눈금은 지금처럼 움직인다 — 빠른 길은 가장 고운 눈금, 느린 길은
    /// 거칠게 올라가 멈추고, 중간 길은 그 사이.
    #[test]
    fn a_viewer_that_widens_the_window_moves_the_quality_like_before() {
        let fast = run_with_window_extra(&FakeLink { bytes_per_ms: 100_000.0, one_way_ms: 10, decode_ms: 5, one_way_later: None }, 1, 20_000, 0);
        assert_eq!(*fast.last().unwrap(), SCREEN_RATE_FINEST_QUALITY);
        assert!(fast.windows(2).all(|pair| pair[1] <= pair[0]));
        let slow = run_with_window_extra(&FakeLink { bytes_per_ms: 250.0, one_way_ms: 50, decode_ms: 5, one_way_later: None }, 1, 30_000, 0);
        let slow_settled = *slow.last().unwrap();
        assert!(slow_settled > SCREEN_RATE_START_QUALITY, "slow settled at {slow_settled}");
        assert_eq!(changes(&slow[15_000..]), 0);
        let middle = run_with_window_extra(&FakeLink { bytes_per_ms: 1_000.0, one_way_ms: 30, decode_ms: 5, one_way_later: None }, 1, 30_000, 0);
        let middle_settled = *middle.last().unwrap();
        assert!(middle_settled > SCREEN_RATE_FINEST_QUALITY && middle_settled < slow_settled, "middle {middle_settled}, slow {slow_settled}");
        assert!(changes(&middle[15_000..]) <= 1, "middle link kept moving");
    }

    #[test]
    fn a_link_that_only_carries_lone_big_frames_still_climbs() {
        // 1초에 한 장, 장마다 400ms — 줄은 안 서지만 느린 길이다. 가장 작은 밀림을 그대로 바닥으로 쓰면 밀린 시간이 0 으로 보여 거꾸로 내려갔다.
        let start = Instant::now();
        let mut control = ScreenRateControl::new(start, ScreenCodecProfile::Screen);
        for n in 0..5u32 {
            let sent = start + Duration::from_secs(u64::from(n));
            control.on_frame_sent(control.quality(), false, sent);
            control.on_drawn(n + 1, 2, Duration::ZERO, sent + Duration::from_millis(400));
        }
        assert_eq!(control.quality(), SCREEN_RATE_COARSEST_QUALITY);
    }

    #[test]
    fn an_idle_screen_slowly_returns_to_the_finest_quality_and_not_below() {
        let qualities = run(&FakeLink { bytes_per_ms: 250.0, one_way_ms: 50, decode_ms: 5, one_way_later: None }, 30_000, 20_000);
        let busy = qualities[29_999];
        assert!(busy > SCREEN_RATE_START_QUALITY, "{busy}");
        // 한 눈금씩, 간격을 두고 내려간다 — 한 번에 뛰지 않는다
        let steps: Vec<usize> = (30_001..qualities.len()).filter(|&ms| qualities[ms] != qualities[ms - 1]).collect();
        assert!(steps.iter().all(|&ms| qualities[ms] + 1 == qualities[ms - 1]), "{steps:?}");
        assert!(steps.windows(2).all(|pair| pair[1] - pair[0] >= SCREEN_RATE_IDLE_DOWN_INTERVAL.as_millis() as usize), "{steps:?}");
        assert_eq!(steps.len(), usize::from(busy - SCREEN_RATE_FINEST_QUALITY));
        assert_eq!(*qualities.last().unwrap(), SCREEN_RATE_FINEST_QUALITY);
    }

    #[test]
    fn waiting_for_the_viewer_is_not_idle_time() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut control = ScreenRateControl::new(start, ScreenCodecProfile::Screen);
        control.raise_to(SCREEN_RATE_COARSEST_QUALITY, start);
        control.on_frame_sent(control.quality(), false, start);
        // 보낸 지 3초 만에 그려졌다는 소식 — 그 3초는 길이 막혀 기다린 것이지 쉰 것이 아니다
        control.on_drawn(1, 2, Duration::ZERO, at(3_000));
        for ms in [3_000, 3_999] {
            control.on_idle_tick(at(ms));
            assert_eq!(control.quality(), SCREEN_RATE_COARSEST_QUALITY, "at {ms} ms");
        }
        control.on_idle_tick(at(4_000));
        assert_eq!(control.quality(), SCREEN_RATE_COARSEST_QUALITY - 1);
    }

    #[test]
    fn a_longer_round_trip_in_the_middle_of_a_run_does_not_pin_the_coarsest_quality() {
        // 800Mbps — 막히지 않는 길. 10초에 RTT 20ms → 160ms(중계로 떨어짐): 창이 왕복을 말해 주므로 눈금이 거칠어지지 않는다
        let relayed = FakeLink { bytes_per_ms: 100_000.0, one_way_ms: 10, decode_ms: 5, one_way_later: Some((10_000, 80)) };
        let qualities = run(&relayed, 60_000, 0);
        assert!(qualities[9_999..].iter().all(|&q| q == SCREEN_RATE_FINEST_QUALITY), "{:?}", qualities.iter().step_by(5_000).collect::<Vec<_>>());
        // 20ms → 400ms: 창의 상한(5)이 말해 주는 106ms 보다 훨씬 길다 — 밀린 것처럼 보여 올라간 뒤 바닥을 다시 잡고 내려온다
        let far = FakeLink { one_way_later: Some((10_000, 200)), ..relayed };
        let qualities = run(&far, 60_000, 0);
        assert!(qualities[10_000..20_000].iter().any(|&q| q == SCREEN_RATE_COARSEST_QUALITY));
        assert_eq!(*qualities.last().unwrap(), SCREEN_RATE_FINEST_QUALITY, "{:?}", qualities.iter().step_by(5_000).collect::<Vec<_>>());
    }

    #[test]
    fn a_viewer_that_decodes_slowly_on_a_fast_link_still_gets_the_finest_quality() {
        // 800Mbps 인데 디코드가 100ms(4K · 스칼라 판) — 두 장이 줄 서서 보낸 지 200ms 만에 그려진다. 거칠게 해도 빨라지지 않으니 화질만 잃는다
        let qualities = run(&FakeLink { bytes_per_ms: 100_000.0, one_way_ms: 1, decode_ms: 100, one_way_later: None }, 20_000, 0);
        assert!(qualities.windows(2).all(|pair| pair[1] <= pair[0]), "{:?}", qualities.iter().step_by(1_000).collect::<Vec<_>>());
        assert_eq!(*qualities.last().unwrap(), SCREEN_RATE_FINEST_QUALITY);
    }

    #[test]
    fn a_big_reset_frame_and_the_frames_queued_behind_it_do_not_make_the_screen_coarser() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut control = ScreenRateControl::new(start, ScreenCodecProfile::Screen);
        // 첫 장(초기화 장)이 400ms, 그동안 친 글자 한 장이 그 뒤에 줄을 섰다
        control.on_frame_sent(control.quality(), true, at(0));
        control.on_frame_sent(control.quality(), false, at(50));
        control.on_drawn(1, 2, Duration::ZERO, at(400));
        control.on_drawn(2, 2, Duration::ZERO, at(405));
        assert_eq!(control.quality(), SCREEN_RATE_START_QUALITY);
        // 초기화 장이 그려진 뒤에 보낸 장은 다시 본다
        control.on_frame_sent(control.quality(), false, at(500));
        control.on_drawn(3, 2, Duration::ZERO, at(900));
        assert!(control.quality() > SCREEN_RATE_START_QUALITY);
    }

    /// 창 → 왕복 범위는 뷰어의 `screenRequestWindow` 를 거꾸로 읽은 것이다 — 한쪽만 고치면 바닥이 틀어진다.
    #[test]
    fn lag_floor_bounds_invert_the_viewers_request_window() {
        let client = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../src/lib/screen-codec-client.ts")).unwrap();
        for constant in ["REMOTE_SCREEN_WINDOW_MIN = 2;", "REMOTE_SCREEN_WINDOW_MAX = 5;", "REMOTE_SCREEN_WINDOW_FLAT_RTT_MS = 40;", "REMOTE_SCREEN_WINDOW_STEP_RTT_MS = 33;"] {
            assert!(client.contains(constant), "{constant}");
        }
        for rtt_ms in 0..400u64 {
            let (least, most) = lag_floor_bounds(viewer_window(rtt_ms));
            let rtt = Duration::from_millis(rtt_ms);
            assert!(least <= rtt && most.is_none_or(|most| rtt + Duration::from_millis(33) <= most), "rtt {rtt_ms}");
        }
    }

    #[test]
    fn drawn_counts_are_clamped_and_a_raise_only_goes_up() {
        let start = Instant::now();
        let mut control = ScreenRateControl::new(start, ScreenCodecProfile::Screen);
        // 보내지 않은 장의 drawn · 줄어든 drawn 은 아무것도 하지 않는다
        control.on_drawn(5, 2, Duration::ZERO, start);
        assert_eq!((control.drawn, control.quality()), (0, SCREEN_RATE_START_QUALITY));
        control.on_frame_sent(control.quality(), false, start);
        control.on_drawn(9, 2, Duration::ZERO, start + Duration::from_millis(10));
        assert_eq!(control.drawn, 1);
        control.on_drawn(0, 2, Duration::ZERO, start + Duration::from_millis(20));
        assert_eq!(control.drawn, 1);
        control.raise_to(44, start);
        assert_eq!(control.quality(), 44);
        control.raise_to(36, start);
        assert_eq!(control.quality(), 44);
        control.raise_to(200, start);
        assert_eq!(control.quality(), SCREEN_RATE_COARSEST_QUALITY);
        // 가장 거친 눈금은 스트림 프로필이 정한다
        let mut large_block = ScreenRateControl::new(start, ScreenCodecProfile::LargeBlock);
        large_block.raise_to(200, start);
        assert_eq!(large_block.quality(), SCREEN_RATE_COARSEST_QUALITY_LARGE_BLOCK);
    }
}
