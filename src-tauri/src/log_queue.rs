//! 로그 대기열 — 로그를 남기는 스레드는 줄을 대기열에 넣기만 하고, 파일 쓰기는 `log-writer` 스레드 하나가 한다.
//!
//! 왜: 2026-12-08 설치본 v0.23.0 이 하루 11번 창이 11~35초 "응답 없음"이 됐다가 풀렸다. tauri-plugin-log(fern)는
//! 출력마다 뮤텍스 하나로 모든 스레드의 쓰기를 줄 세우는데, 맨 앞 스레드의 파일 쓰기가 10~40초 막히자 메인 스레드
//! (웹뷰가 보낸 로그를 동기 커맨드 `plugin:log|log` 로 직접 쓴다)·원격 화면 수신·UI 멈춤 감시 스레드가 전부 그 줄에
//! 섰다. 로그 파일에서 13:06:30 에 찍힌 메인 스레드 줄이 12초 뒤 줄들보다 뒤에 적혀 있었고, 감시 스레드의 덤프는
//! 멈춤이 풀린 뒤에야 찍혔다. 이제 어떤 스레드도 로그 때문에 서지 않는다 — 줄 머리의 시각도 **호출한 순간**이다.
//!
//! 대가: 강제 종료(작업 관리자·AppHang·SIGKILL) 순간 대기열에 남은 줄은 사라진다. 패닉은 `panic.log` 에 따로 동기
//! 기록되므로 상관없고, 정상 종료와 패닉 훅은 [`drain_log_queue`] 로 비우고 나간다.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const LOG_QUEUE_CAPACITY: usize = 8192;
/// 안쪽 로거의 `log()` 한 번이 이보다 오래 걸리면 따로 한 줄 남긴다 — "파일 쓰기가 언제 얼마나 막히나"의 유일한 계측.
const SLOW_LOG_WRITE_AFTER: Duration = Duration::from_secs(1);
const LOG_FLUSH_TIMEOUT: Duration = Duration::from_secs(1);
const LOG_WRITER_THREAD_NAME: &str = "log-writer";

static INSTALLED_QUEUED_LOGGER: OnceLock<&'static QueuedLogger> = OnceLock::new();

struct QueuedLine {
    level: log::Level,
    target: String,
    line: String,
}

enum QueueItem {
    Line(QueuedLine),
    Drain(SyncSender<()>),
}

#[derive(Default)]
struct LogQueueCounters {
    dropped: AtomicU64,
    pending: AtomicU64,
}

pub struct QueuedLogger {
    inner: Arc<Box<dyn log::Log>>,
    tx: SyncSender<QueueItem>,
    counters: Arc<LogQueueCounters>,
}

fn format_queued_log_line(at: chrono::DateTime<chrono::Utc>, level: log::Level, target: &str, message: &dyn fmt::Display) -> String {
    format!("{}[{target}][{level}] {message}", at.format("[%Y-%m-%d][%H:%M:%S]"))
}

fn write_queued_line(inner: &dyn log::Log, queued: &QueuedLine) {
    inner.log(&log::Record::builder().level(queued.level).target(&queued.target).args(format_args!("{}", queued.line)).build());
}

/// 쓰기 스레드 자신의 알림은 안쪽 로거에 직접 쓴다 — `log::` 매크로를 쓰면 자기 대기열에 다시 들어간다.
fn write_log_queue_note(inner: &dyn log::Log, message: fmt::Arguments) {
    let target = module_path!();
    let line = format_queued_log_line(chrono::Utc::now(), log::Level::Warn, target, &message);
    write_queued_line(inner, &QueuedLine { level: log::Level::Warn, target: target.to_owned(), line });
}

fn run_log_writer(rx: Receiver<QueueItem>, inner: &dyn log::Log, counters: &LogQueueCounters, slow_after: Duration) {
    for item in rx {
        let dropped = counters.dropped.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            write_log_queue_note(inner, format_args!("[log-queue] {dropped}줄을 버렸다 — 대기열이 찼다")); // i18n-ok: 로그
        }
        match item {
            QueueItem::Line(queued) => {
                counters.pending.fetch_sub(1, Ordering::Relaxed);
                let started = Instant::now();
                write_queued_line(inner, &queued);
                let took = started.elapsed();
                if took > slow_after {
                    let waited = counters.pending.load(Ordering::Relaxed);
                    write_log_queue_note(
                        inner,
                        format_args!("[log-queue] 로그 쓰기 한 번에 {:.1}초 걸렸다 — 그동안 {waited}줄이 기다렸다", took.as_secs_f64()), // i18n-ok: 로그
                    );
                }
            }
            QueueItem::Drain(reply) => {
                inner.flush();
                // 기다리던 쪽이 한도를 넘겨 이미 떠났으면 받을 이가 없다 — 비우기 자체는 끝났다.
                let _ = reply.send(());
            }
        }
    }
}

impl QueuedLogger {
    fn with_limits(inner: Box<dyn log::Log>, capacity: usize, slow_after: Duration) -> Self {
        let inner: Arc<Box<dyn log::Log>> = Arc::new(inner);
        let counters = Arc::new(LogQueueCounters::default());
        let (tx, rx) = mpsc::sync_channel(capacity);
        let (writer_inner, writer_counters) = (inner.clone(), counters.clone());
        let spawned = std::thread::Builder::new()
            .name(LOG_WRITER_THREAD_NAME.into())
            .spawn(move || run_log_writer(rx, &**writer_inner, &writer_counters, slow_after));
        // 못 띄우면 수신자가 함께 버려져 모든 줄이 `log()` 의 동기 폴백으로 간다 — 로그는 남고 줄 세우기만 예전대로다.
        if let Err(e) = spawned {
            write_log_queue_note(&**inner, format_args!("[log-queue] 쓰기 스레드를 띄우지 못해 동기로 쓴다: {e}")); // i18n-ok: 로그
        }
        Self { inner, tx, counters }
    }

    fn drain(&self, timeout: Duration) -> bool {
        // 패닉 훅이 쓰기 스레드에서 돌 수 있다 — 자기 자신이 표식까지 쓰기를 기다리면 영영 안 끝난다.
        if std::thread::current().name() == Some(LOG_WRITER_THREAD_NAME) {
            return false;
        }
        let deadline = Instant::now() + timeout;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let mut item = QueueItem::Drain(reply_tx);
        loop {
            match self.tx.try_send(item) {
                Ok(()) => break,
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    item = back;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TrySendError::Disconnected(_)) => {
                    // 쓰기 스레드가 없다 — 그 뒤의 줄은 동기 폴백으로 이미 써졌다. 안쪽만 비운다.
                    self.inner.flush();
                    return false;
                }
            }
        }
        reply_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok()
    }
}

impl log::Log for QueuedLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_queued_log_line(chrono::Utc::now(), record.level(), record.target(), record.args());
        let queued = QueuedLine { level: record.level(), target: record.target().to_owned(), line };
        // 보내기 전에 센다 — 쓰기 스레드가 먼저 받아 빼면 0 아래로 내려간다.
        self.counters.pending.fetch_add(1, Ordering::Relaxed);
        match self.tx.try_send(QueueItem::Line(queued)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.counters.pending.fetch_sub(1, Ordering::Relaxed);
                self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(item)) => {
                self.counters.pending.fetch_sub(1, Ordering::Relaxed);
                // 쓰기 스레드가 죽었다(안쪽 로거의 패닉 등) — 버리면 그 뒤 로그가 영영 사라지니 이 스레드에서 직접 쓴다.
                if let QueueItem::Line(queued) = item {
                    write_queued_line(&**self.inner, &queued);
                }
            }
        }
    }

    fn flush(&self) {
        self.drain(LOG_FLUSH_TIMEOUT);
    }
}

pub fn drain_log_queue(timeout: Duration) -> bool {
    INSTALLED_QUEUED_LOGGER.get().map_or(true, |logger| logger.drain(timeout))
}

pub fn install_queued_logger(inner: Box<dyn log::Log>, max_level: log::LevelFilter) -> Result<(), log::SetLoggerError> {
    // set_boxed_logger 와 같은 일(Box::leak + set_logger)이다 — drain_log_queue 가 쓸 &'static 을 손에 쥐려고 직접 한다.
    let logger: &'static QueuedLogger =
        Box::leak(Box::new(QueuedLogger::with_limits(inner, LOG_QUEUE_CAPACITY, SLOW_LOG_WRITE_AFTER)));
    log::set_logger(logger)?;
    log::set_max_level(max_level);
    // set_logger 는 프로세스에서 한 번만 성공하므로 여기도 한 번뿐이다 — 실패할 수 없다.
    let _ = INSTALLED_QUEUED_LOGGER.set(logger);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Log;
    use std::sync::Mutex;

    struct FakeInnerLogger {
        got: Arc<Mutex<Vec<String>>>,
        gate: Mutex<Option<Receiver<()>>>,
        slow_on: Option<(&'static str, Duration)>,
        panic_on: Option<&'static str>,
    }

    impl FakeInnerLogger {
        fn new(got: &Arc<Mutex<Vec<String>>>) -> Self {
            Self { got: got.clone(), gate: Mutex::new(None), slow_on: None, panic_on: None }
        }
    }

    impl log::Log for FakeInnerLogger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.target() != "noisy"
        }

        fn log(&self, record: &log::Record) {
            let msg = record.args().to_string();
            let gate = self.gate.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(rx) = gate {
                // 한도를 둔다 — 감싼 로거가 동기로 부르는 변이에서도 테스트가 멈추지 않고 빨개져야 한다.
                let _ = rx.recv_timeout(Duration::from_secs(3));
            }
            if self.panic_on.is_some_and(|p| msg.ends_with(&format!("] {p}"))) {
                panic!("가짜 안쪽 로거 패닉");
            }
            if let Some((word, dur)) = self.slow_on {
                if msg.ends_with(&format!("] {word}")) {
                    std::thread::sleep(dur);
                }
            }
            self.got.lock().unwrap_or_else(|e| e.into_inner()).push(msg);
        }

        fn flush(&self) {}
    }

    fn send(logger: &QueuedLogger, target: &str, msg: &str) {
        logger.log(&log::Record::builder().level(log::Level::Info).target(target).args(format_args!("{msg}")).build());
    }

    fn lines(got: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        got.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    #[test]
    fn log_returns_at_once_while_the_writer_is_blocked() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let (open_gate, gate) = mpsc::channel();
        let fake = FakeInnerLogger::new(&got);
        *fake.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
        // 느린 쓰기 보고는 따로 잰다 — 여기서는 문을 늦게 여는 1.1초가 그 보고를 끼워 넣지 않게 기준을 크게 둔다.
        let logger = QueuedLogger::with_limits(Box::new(fake), LOG_QUEUE_CAPACITY, Duration::from_secs(60));

        let called = chrono::Utc::now();
        let started = Instant::now();
        for i in 0..100 {
            send(&logger, "t", &format!("line-{i}"));
        }
        let took = started.elapsed();
        let called_end = chrono::Utc::now();
        assert!(took < Duration::from_millis(200), "쓰기가 막힌 동안 log() 가 {took:?} 걸렸다 — 호출 스레드가 줄에 섰다");

        // 쓴 시각이 아니라 호출 시각이 머리에 남는지 보려고 초가 바뀔 만큼 문을 늦게 연다.
        std::thread::sleep(Duration::from_millis(1100));
        open_gate.send(()).unwrap();
        assert!(logger.drain(Duration::from_secs(2)), "비우기가 한도 안에 끝나야 한다");

        let got = lines(&got);
        assert_eq!(got.len(), 100, "{got:?}");
        let heads = [called.format("[%Y-%m-%d][%H:%M:%S]").to_string(), called_end.format("[%Y-%m-%d][%H:%M:%S]").to_string()];
        for (i, line) in got.iter().enumerate() {
            assert!(line.ends_with(&format!("[t][INFO] line-{i}")), "순서·형식: {line}");
            assert!(heads.iter().any(|h| line.starts_with(h.as_str())), "호출 시각 머리여야 한다 {heads:?}: {line}");
        }
    }

    #[test]
    fn full_queue_drops_lines_and_reports_the_count() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let (open_gate, gate) = mpsc::channel();
        let fake = FakeInnerLogger::new(&got);
        *fake.gate.lock().unwrap_or_else(|e| e.into_inner()) = Some(gate);
        let logger = QueuedLogger::with_limits(Box::new(fake), 4, SLOW_LOG_WRITE_AFTER);
        for i in 0..20 {
            send(&logger, "t", &format!("line-{i}"));
        }
        open_gate.send(()).unwrap();
        assert!(logger.drain(Duration::from_secs(2)));

        let got = lines(&got);
        let delivered = got.iter().filter(|l| l.contains("[t][INFO] line-")).count() as u64;
        // 버림 보고는 쓰기 스레드가 줄을 집을 때마다 그때까지의 수로 낸다 — 스레드가 보내는 도중에 깨면 보고가 둘로 갈린다
        // (2026-12-08 병렬 실행에서 첫 보고만 보고 빨갰다). 합이 버린 줄 수와 맞아야 한다.
        let reports: Vec<&String> = got.iter().filter(|l| l.contains("[log-queue] ") && l.contains("줄을 버렸다")).collect();
        let reported: u64 = reports
            .iter()
            .map(|l| l.split("[log-queue] ").nth(1).and_then(|rest| rest.split('줄').next()).and_then(|n| n.parse::<u64>().ok()).unwrap_or_else(|| panic!("버림 보고의 줄 수를 못 읽었다: {l}")))
            .sum();
        let dropped = 20 - delivered;
        assert!(dropped >= 15, "용량 4 + 쓰는 중 1 을 넘는 줄은 버려야 한다: {got:?}");
        assert!(!reports.is_empty() && reports.iter().all(|l| l.contains("[WARN]")), "버림 보고가 없거나 WARN 이 아니다: {got:?}");
        assert_eq!(reported, dropped, "버림 보고의 합이 버린 줄 수와 다르다: {got:?}");
    }

    #[test]
    fn disabled_records_never_enter_the_queue() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let logger = QueuedLogger::with_limits(Box::new(FakeInnerLogger::new(&got)), LOG_QUEUE_CAPACITY, SLOW_LOG_WRITE_AFTER);
        send(&logger, "noisy", "hidden");
        send(&logger, "t", "shown");
        assert!(logger.drain(Duration::from_secs(2)));
        let got = lines(&got);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].ends_with("[t][INFO] shown"));
    }

    #[test]
    fn queued_line_matches_the_disk_format() {
        use chrono::TimeZone;
        let at = chrono::Utc.with_ymd_and_hms(2026, 12, 8, 4, 30, 1).unwrap();
        assert_eq!(
            format_queued_log_line(at, log::Level::Warn, "gitpervisor_lib::health", &"메시지"),
            "[2026-12-08][04:30:01][gitpervisor_lib::health][WARN] 메시지"
        );
    }

    #[test]
    fn slow_inner_write_is_reported() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let mut fake = FakeInnerLogger::new(&got);
        fake.slow_on = Some(("slow", Duration::from_millis(80)));
        let logger = QueuedLogger::with_limits(Box::new(fake), LOG_QUEUE_CAPACITY, Duration::from_millis(30));
        send(&logger, "t", "slow");
        send(&logger, "t", "after");
        assert!(logger.drain(Duration::from_secs(2)));
        let got = lines(&got);
        assert!(got[0].ends_with("] slow"), "{got:?}");
        assert!(got[1].contains("[WARN] [log-queue] 로그 쓰기 한 번에 ") && got[1].contains("초 걸렸다 — 그동안 1줄이 기다렸다"), "{got:?}");
        assert!(got[2].ends_with("] after"), "{got:?}");
    }

    #[test]
    fn lines_still_arrive_after_the_writer_died() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let mut fake = FakeInnerLogger::new(&got);
        fake.panic_on = Some("boom");
        let logger = QueuedLogger::with_limits(Box::new(fake), LOG_QUEUE_CAPACITY, SLOW_LOG_WRITE_AFTER);
        send(&logger, "t", "boom");
        // 쓰기 스레드가 패닉으로 내려가기 전에 넣은 줄은 대기열과 함께 사라진다 — 내려간 뒤부터 동기로 도착해야 한다.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut n = 0;
        loop {
            send(&logger, "t", &format!("after-{n}"));
            if lines(&got).iter().any(|l| l.contains("] after-")) {
                break;
            }
            assert!(Instant::now() < deadline, "쓰기 스레드가 죽은 뒤 줄이 안쪽 로거에 도착하지 않는다");
            n += 1;
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
