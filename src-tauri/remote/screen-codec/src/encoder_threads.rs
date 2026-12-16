//! 인코더가 한 장 안의 일을 나눠 하는 작은 스레드 풀.
//!
//! 장마다 `std::thread::scope` 로 띄우면 Windows 에서 한 번에 수백 µs 가 들어 1~2ms 짜리 단계를 나눌 수 없다 — 스레드를 세워 두고 깨운다.
//! 규칙: **나눠 했다고 결과가 달라지면 안 된다.** 스레드 수가 1이든 8이든 비트열이 바이트까지 같다(시험이 잡는다).

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

type Work<'a> = dyn Fn(usize) + Sync + 'a;

/// 지금 회차의 일. `run` 이 회차의 일을 모두 마친 뒤에야 돌아가므로 빌린 수명보다 오래 쓰이지 않는다.
#[derive(Clone, Copy)]
struct WorkPointer(*const Work<'static>);
// SAFETY: 가리키는 값은 `Sync` 이고, 위 규칙으로 살아 있는 동안만 쓰인다
unsafe impl Send for WorkPointer {}

/// 일이 끝난 돕는 스레드가 다음 회차를 잠들지 않고 기다리는 시간. 한 장 안의 회차 사이는 대개 이보다 짧다 — 잠들었다 깨는 데
/// Windows 에서 회차마다 수십 µs 가 들어, 글자 한 자 친 장(회차 열댓 번)의 시간 대부분이 깨우기였다.
const HELPER_SPIN: Duration = Duration::from_micros(300);

struct Round {
    number: u32,
    work: Option<WorkPointer>,
    jobs: usize,
    stop: bool,
}

struct Shared {
    round: Mutex<Round>,
    started: Condvar,
    /// 회차 번호(위 32비트)와 다음에 나눠 줄 일 번호(아래 32비트). 번호가 회차와 함께 움직이므로 늦게 깬 스레드가 지난 회차의 일을
    /// 집을 수 없다 — 일을 집는 것은 이 값을 바꾸는 데 성공한 스레드뿐이고, 그동안 회차는 끝나지 않는다.
    ticket: AtomicU64,
    /// 이번 회차에 끝난 일 수
    completed: AtomicUsize,
    /// 마지막으로 연 회차 번호 — 잠들지 않고 기다리는 스레드가 본다
    published: AtomicU32,
    panicked: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Round> {
        self.round.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 회차 `number` 의 일을 남은 것이 없을 때까지 집어 한다. 부르는 스레드(`caller`)는 첫 패닉을 돌려받고, 돕는 스레드의 패닉은
    /// 그 일을 끝난 것으로 세기 전에 표시한다 — `run` 이 끝난 일 수를 보고 돌아갈 때 표시가 이미 보인다.
    fn take_jobs(&self, number: u32, work: WorkPointer, jobs: usize, caller: bool) -> Option<Box<dyn std::any::Any + Send>> {
        let mut first_panic = None;
        loop {
            let ticket = self.ticket.load(Ordering::Acquire);
            let job = (ticket & u64::from(u32::MAX)) as usize;
            if (ticket >> 32) as u32 != number || job >= jobs {
                return first_panic;
            }
            if self.ticket.compare_exchange_weak(ticket, ticket + 1, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                continue;
            }
            // SAFETY: 이 회차의 일을 집었으므로 `run` 은 이 일이 끝나기(completed)를 기다린다 — 일은 살아 있다
            let work = unsafe { &*work.0 };
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| work(job))) {
                if caller {
                    first_panic.get_or_insert(panic);
                } else {
                    self.panicked.store(true, Ordering::Release);
                }
            }
            self.completed.fetch_add(1, Ordering::AcqRel);
        }
    }
}

pub(crate) struct EncoderThreads {
    shared: Arc<Shared>,
    helpers: Vec<JoinHandle<()>>,
}

impl EncoderThreads {
    /// `threads` 는 부르는 스레드까지 센 수다. 스레드를 못 띄우면 그만큼 적게 쓴다(1이면 그냥 차례로 한다).
    pub(crate) fn new(threads: usize) -> EncoderThreads {
        let shared = Arc::new(Shared {
            round: Mutex::new(Round { number: 0, work: None, jobs: 0, stop: false }),
            started: Condvar::new(),
            ticket: AtomicU64::new(0),
            completed: AtomicUsize::new(0),
            published: AtomicU32::new(0),
            panicked: AtomicBool::new(false),
        });
        let helpers = (1..threads)
            .map_while(|i| {
                let shared = shared.clone();
                std::thread::Builder::new().name(format!("screen-encoder-{i}")).spawn(move || helper_loop(&shared)).ok()
            })
            .collect();
        EncoderThreads { shared, helpers }
    }

    pub(crate) fn count(&self) -> usize {
        self.helpers.len() + 1
    }

    /// `work(0)..work(jobs-1)` 을 나눠 하고 모두 끝나면 돌아온다. 번호는 작은 것부터 나눠 준다(파면 진행이 이 순서에 기댄다).
    /// `work` 안에서 같은 풀의 `run` 을 다시 부르면 안 된다 — 회차 장부가 하나라 영원히 기다린다.
    pub(crate) fn run(&self, jobs: usize, work: &Work<'_>) {
        if self.helpers.is_empty() || jobs < 2 {
            (0..jobs).for_each(work);
            return;
        }
        assert!(jobs < u32::MAX as usize, "too many jobs in one round");
        // SAFETY: 수명만 늘린다. 아래에서 모든 일이 끝날 때까지 기다리므로 `work` 가 먼저 사라지지 않는다(이쪽이 패닉해도 기다린다)
        let pointer = WorkPointer(unsafe { std::mem::transmute::<*const Work<'_>, *const Work<'static>>(work) });
        let number = {
            let mut round = self.shared.lock();
            round.number = round.number.wrapping_add(1);
            round.work = Some(pointer);
            round.jobs = jobs;
            self.shared.completed.store(0, Ordering::Relaxed);
            self.shared.ticket.store(u64::from(round.number) << 32, Ordering::Release);
            self.shared.published.store(round.number, Ordering::Release);
            round.number
        };
        self.shared.started.notify_all();
        let mine = self.shared.take_jobs(number, pointer, jobs, true);
        wait_until(&self.shared.completed, jobs);
        self.shared.lock().work = None;
        if let Some(panic) = mine {
            self.shared.panicked.store(false, Ordering::Relaxed);
            resume_unwind(panic);
        }
        if self.shared.panicked.swap(false, Ordering::Acquire) {
            panic!("a screen encoder thread panicked");
        }
    }

    /// 파면 진행: `cell(x, y)` 는 왼쪽 칸 전부와 윗줄의 `x + ahead` 칸까지 끝난 뒤에 불린다. 윗줄을 보는 예측(벡터 · DC)을 줄마다 나눠 할 때 쓴다.
    pub(crate) fn run_wavefront(&self, columns: usize, rows: usize, ahead: usize, cell: &(dyn Fn(usize, usize) + Sync)) {
        if self.helpers.is_empty() || rows < 2 {
            (0..rows).for_each(|y| (0..columns).for_each(|x| cell(x, y)));
            return;
        }
        let done: Vec<AtomicUsize> = (0..rows).map(|_| AtomicUsize::new(0)).collect();
        self.run(rows, &|y| {
            // 한 줄이 패닉해도 아랫줄이 영영 기다리지 않게 — 패닉은 run 이 다시 던진다
            let _open_row = OpenRowOnDrop { done: &done[y], columns };
            for x in 0..columns {
                if y > 0 {
                    wait_until(&done[y - 1], (x + ahead + 1).min(columns));
                }
                cell(x, y);
                done[y].store(x + 1, Ordering::Release);
            }
        });
    }
}

struct OpenRowOnDrop<'a> {
    done: &'a AtomicUsize,
    columns: usize,
}

impl Drop for OpenRowOnDrop<'_> {
    fn drop(&mut self) {
        self.done.store(self.columns, Ordering::Release);
    }
}

fn wait_until(progress: &AtomicUsize, wanted: usize) {
    let mut spins = 0u32;
    while progress.load(Ordering::Acquire) < wanted {
        spins += 1;
        // 코어보다 스레드가 많거나 앞줄의 스레드가 밀려났으면 양보해야 그 줄이 나아간다
        if spins % 64 == 0 {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
    }
}

fn helper_loop(shared: &Shared) {
    let mut seen = 0u32;
    loop {
        // 다음 회차를 잠시 잠들지 않고 기다린다 — 그사이 회차가 열리면 깨우는 값을 치르지 않는다
        let spin_start = Instant::now();
        let mut spins = 0u32;
        while shared.published.load(Ordering::Acquire) == seen {
            spins += 1;
            if spins.is_multiple_of(64) && spin_start.elapsed() > HELPER_SPIN {
                break;
            }
            std::hint::spin_loop();
        }
        let (number, work, jobs) = {
            let mut round = shared.lock();
            loop {
                if round.stop {
                    return;
                }
                if round.number != seen {
                    match round.work {
                        Some(work) => break (round.number, work, round.jobs),
                        // 이미 끝난 회차 — 다음 회차를 기다린다
                        None => seen = round.number,
                    }
                    continue;
                }
                round = shared.started.wait(round).unwrap_or_else(|e| e.into_inner());
            }
        };
        seen = number;
        shared.take_jobs(number, work, jobs, false);
    }
}

impl Drop for EncoderThreads {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.started.notify_all();
        for helper in self.helpers.drain(..) {
            // 일 안의 패닉은 이미 잡아 넘겼다 — 여기서 실패할 것이 없다
            let _ = helper.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_job_runs_once_in_every_round() {
        for threads in [1, 2, 8] {
            let pool = EncoderThreads::new(threads);
            assert_eq!(pool.count(), threads);
            for jobs in [0usize, 1, 2, 7, 100] {
                for _ in 0..200 {
                    let hits: Vec<AtomicUsize> = (0..jobs).map(|_| AtomicUsize::new(0)).collect();
                    pool.run(jobs, &|i| {
                        hits[i].fetch_add(1, Ordering::Relaxed);
                    });
                    assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
                }
            }
        }
    }

    #[test]
    fn a_wavefront_cell_sees_its_left_and_upper_neighbours_done() {
        let pool = EncoderThreads::new(8);
        let (columns, rows) = (37, 23);
        for _ in 0..50 {
            let done: Vec<AtomicBool> = (0..columns * rows).map(|_| AtomicBool::new(false)).collect();
            pool.run_wavefront(columns, rows, 1, &|x, y| {
                assert!(x == 0 || done[y * columns + x - 1].load(Ordering::Acquire));
                assert!(y == 0 || (0..=(x + 1).min(columns - 1)).all(|u| done[(y - 1) * columns + u].load(Ordering::Acquire)));
                done[y * columns + x].store(true, Ordering::Release);
            });
            assert!(done.iter().all(|d| d.load(Ordering::Acquire)));
        }
    }

    #[test]
    fn a_panicking_job_is_reported_and_the_pool_still_works() {
        let pool = EncoderThreads::new(4);
        for _ in 0..20 {
            assert!(catch_unwind(AssertUnwindSafe(|| pool.run_wavefront(50, 20, 1, &|x, y| assert!((x, y) != (30, 3))))).is_err());
            let sum = AtomicUsize::new(0);
            pool.run(100, &|i| {
                sum.fetch_add(i, Ordering::Relaxed);
            });
            assert_eq!(sum.into_inner(), 4950);
        }
    }
}
