//! 회선 흉내(로컬 테스트 릴레이 빌드 전용) — 원격 초당 장 수 벤치(`tests/bench/remote-fps.mjs`)가 한 PC 안에서 "2Mbps · 왕복 40ms" 같은
//! 회선을 재현한다. Windows 에는 tc/netem 같은 것이 없고 같은 PC 의 iroh 는 릴레이를 거치지 않고 루프백으로 직결하므로, 호스트 net
//! 안에서 흉내 낸다: `GPV_REMOTE_DEV_LINK=kbps:2000,rtt:40`.
//!
//! - 대역: 영상 장을 쓰기 전에 병목의 직렬화 시간만큼 쓰기 태스크를 막는다. 쓰기가 막히면 실제 QUIC 혼잡 창처럼 중계의 송신 대기
//!   (`VIDEO_SEND_QUEUE_FRAMES`)가 차므로 H.264 사다리가 보는 신호가 그대로다. 모든 화면(주 · 보조)이 한 병목을 나눈다.
//! - 지연: 왕복 전부를 뷰어 → 호스트 쪽(요청 · Ack · 입력)에 싣는다. gsc 당김 루프와 사다리가 보는 왕복은 실제와 같고, 벤치는
//!   캡쳐 → 그리기 지연에 편도(rtt/2)를 더해 적는다 — 내려가는 쪽에 싣으려면 장마다 꺼낸 시각을 실어야 해 중계 큐를 고쳐야 한다.
//! 버리는 패킷 · 흔들림(jitter)은 흉내 내지 않는다.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

const DEV_LINK_ENV: &str = "GPV_REMOTE_DEV_LINK";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DevLink {
    /// 0 = 대역을 막지 않는다.
    pub(crate) kbps: u32,
    pub(crate) rtt: Duration,
}

/// `kbps:2000,rtt:40` — 둘 다 빠져도 되고 순서는 상관없다. 모르는 키 · 숫자가 아닌 값이면 None.
pub(crate) fn parse_dev_link(text: &str) -> Option<DevLink> {
    let mut link = DevLink { kbps: 0, rtt: Duration::ZERO };
    for part in text.split(',').map(str::trim).filter(|part| !part.is_empty()) {
        let (key, value) = part.split_once(':')?;
        let value: u32 = value.trim().parse().ok()?;
        match key.trim() {
            "kbps" => link.kbps = value,
            "rtt" => link.rtt = Duration::from_millis(u64::from(value)),
            _ => return None,
        }
    }
    Some(link)
}

fn dev_link() -> Option<DevLink> {
    static LINK: OnceLock<Option<DevLink>> = OnceLock::new();
    *LINK.get_or_init(|| {
        let text = std::env::var(DEV_LINK_ENV).ok()?;
        let link = parse_dev_link(&text);
        match link {
            Some(link) => eprintln!("remote-net: link emulation {DEV_LINK_ENV}={text} → {} kbps, rtt {} ms", link.kbps, link.rtt.as_millis()),
            None => eprintln!("remote-net: {DEV_LINK_ENV}={text} is not kbps:<n>,rtt:<ms> — no link emulation"),
        }
        link
    })
}

/// 병목이 비는 시각 — 앞 장이 다 나간 때. 프로세스에 회선은 하나다.
fn link_free_at() -> &'static Mutex<Option<Instant>> {
    static FREE_AT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    FREE_AT.get_or_init(|| Mutex::new(None))
}

/// 앞 장들이 병목을 비울 때 + 이 장의 직렬화 시간까지 기다린다.
pub(crate) fn link_done_at(free_at: Option<Instant>, now: Instant, bytes: usize, kbps: u32) -> Instant {
    let start = free_at.map_or(now, |free| free.max(now));
    start + Duration::from_secs_f64(bytes as f64 * 8.0 / (f64::from(kbps) * 1000.0))
}

pub(crate) async fn pace_video_bytes(bytes: usize) {
    let Some(kbps) = dev_link().map(|link| link.kbps).filter(|&kbps| kbps > 0) else { return };
    let done = {
        let mut free_at = link_free_at().lock().unwrap_or_else(|e| e.into_inner());
        let done = link_done_at(*free_at, Instant::now(), bytes, kbps);
        *free_at = Some(done);
        done
    };
    tokio::time::sleep_until(done).await;
}

/// 뷰어 메시지를 왕복 시간만큼 늦게 넘기는 줄. 흉내가 없으면 `out` 을 그대로 돌려준다. 받는 태스크는 기다리지 않고 도착 시각을 찍어
/// 넘기기만 한다 — 넘기는 태스크가 앞 메시지를 기다리는 동안 도착한 메시지의 시각이 밀리지 않게.
pub(crate) fn delay_viewer_messages<T: Send + 'static>(out: mpsc::Sender<T>, capacity: usize) -> mpsc::Sender<T> {
    match dev_link().map(|link| link.rtt).filter(|rtt| !rtt.is_zero()) {
        Some(rtt) => delay_line(out, capacity, rtt),
        None => out,
    }
}

fn delay_line<T: Send + 'static>(out: mpsc::Sender<T>, capacity: usize, rtt: Duration) -> mpsc::Sender<T> {
    let (input, mut arrivals) = mpsc::channel::<T>(capacity);
    let (stamped_tx, mut stamped) = mpsc::unbounded_channel::<(Instant, T)>();
    tokio::spawn(async move {
        while let Some(message) = arrivals.recv().await {
            if stamped_tx.send((Instant::now() + rtt, message)).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        while let Some((due, message)) = stamped.recv().await {
            tokio::time::sleep_until(due).await;
            if out.send(message).await.is_err() {
                break;
            }
        }
    });
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_link_text_is_kbps_and_rtt_in_any_order() {
        assert_eq!(parse_dev_link("kbps:2000,rtt:40"), Some(DevLink { kbps: 2000, rtt: Duration::from_millis(40) }));
        assert_eq!(parse_dev_link(" rtt:10 "), Some(DevLink { kbps: 0, rtt: Duration::from_millis(10) }));
        assert_eq!(parse_dev_link("kbps:2m"), None);
        assert_eq!(parse_dev_link("loss:1"), None);
    }

    #[test]
    fn frames_queue_behind_the_bottleneck_at_its_rate() {
        let now = Instant::now();
        // 2000 kbps = 250 B/ms: 25000 B 는 100ms
        let first = link_done_at(None, now, 25_000, 2_000);
        assert_eq!(first - now, Duration::from_millis(100));
        // 앞 장이 아직 나가는 중이면 그 뒤에 줄 선다
        let second = link_done_at(Some(first), now + Duration::from_millis(10), 25_000, 2_000);
        assert_eq!(second - now, Duration::from_millis(200));
        // 병목이 비어 있었으면 지금부터
        let later = link_done_at(Some(second), now + Duration::from_millis(500), 2_500, 2_000);
        assert_eq!(later - now, Duration::from_millis(510));
    }

    #[tokio::test(start_paused = true)]
    async fn viewer_messages_arrive_one_round_trip_late_without_bunching() {
        let rtt = Duration::from_millis(40);
        let (out, mut delivered) = mpsc::channel::<u32>(8);
        let input = delay_line(out, 8, rtt);
        let start = Instant::now();
        input.send(1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        input.send(2).await.unwrap();
        assert_eq!(delivered.recv().await, Some(1));
        assert_eq!(Instant::now() - start, rtt);
        // 둘째는 첫째가 넘겨진 뒤가 아니라 자기가 온 때 + 왕복이다(몰려 나오지 않는다)
        assert_eq!(delivered.recv().await, Some(2));
        assert_eq!(Instant::now() - start, rtt + Duration::from_millis(5));
    }
}
