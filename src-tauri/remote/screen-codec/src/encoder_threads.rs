//! 인코더가 한 장 안의 일을 나눠 하는 작은 스레드 풀.
//!
//! 장마다 `std::thread::scope` 로 띄우면 Windows 에서 한 번에 수백 µs 가 들어 1~2ms 짜리 단계를 나눌 수 없다 — 스레드를 세워 두고 깨운다.
//! 규칙: **나눠 했다고 결과가 달라지면 안 된다.** 스레드 수가 1이든 8이든 비트열이 바이트까지 같다(시험이 잡는다).
//!
//! 풀 하나에 회차 장부(레인)가 여럿이다 — 화면을 기둥으로 나누면 바깥 레인이 기둥들을 띄우고 기둥마다 제 레인에서 회차를 연다. 돕는 스레드는
//! 레인에 묶이지 않고 일이 남은 레인을 골라 돕는다. 그래서 동시에 도는 스레드가 풀의 수를 넘지 않으면서 먼저 끝난 기둥의 스레드가 남은 기둥을 돕는다.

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

/// 풀 하나의 레인(회차 장부) 수 — 기둥 최대 넷 + 기둥들을 띄우는 바깥 레인 하나 + 여유. 미리 잡아 두어 돕는 스레드가 잠그지 않고 훑는다.
const LANES: usize = 8;

struct Round {
    number: u32,
    work: Option<WorkPointer>,
    jobs: usize,
}

/// 회차 장부 하나. 한 레인의 회차는 한 번에 하나만 열리고, 레인끼리는 동시에 열려 있을 수 있다.
struct Lane {
    round: Mutex<Round>,
    /// 회차 번호(위 32비트)와 다음에 나눠 줄 일 번호(아래 32비트). 번호가 회차와 함께 움직이므로 늦게 깬 스레드가 지난 회차의 일을
    /// 집을 수 없다 — 일을 집는 것은 이 값을 바꾸는 데 성공한 스레드뿐이고, 그동안 회차는 끝나지 않는다.
    ticket: AtomicU64,
    /// 열린 회차의 일 수(닫혀 있으면 0) — 돕는 스레드가 잠그지 않고 남은 일을 어림한다. 집을 때는 `round` 와 `ticket` 으로 다시 본다
    open_jobs: AtomicUsize,
    /// 이번 회차에 끝난 일 수
    completed: AtomicUsize,
    /// 지금 이 레인의 일을 집고 있는 스레드 수
    workers: AtomicUsize,
    panicked: AtomicBool,
}

impl Lane {
    fn new() -> Lane {
        Lane {
            round: Mutex::new(Round { number: 0, work: None, jobs: 0 }),
            ticket: AtomicU64::new(0),
            open_jobs: AtomicUsize::new(0),
            completed: AtomicUsize::new(0),
            workers: AtomicUsize::new(0),
            panicked: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Round> {
        self.round.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn untaken(&self) -> usize {
        let next = (self.ticket.load(Ordering::Acquire) & u64::from(u32::MAX)) as usize;
        self.open_jobs.load(Ordering::Acquire).saturating_sub(next)
    }

    /// 회차 `number` 의 일을 남은 것이 없을 때까지 집어 한다. 부르는 스레드(`caller`)는 첫 패닉을 돌려받고, 돕는 스레드의 패닉은
    /// 그 일을 끝난 것으로 세기 전에 표시한다 — `run` 이 끝난 일 수를 보고 돌아갈 때 표시가 이미 보인다.
    fn take_jobs(&self, number: u32, work: WorkPointer, jobs: usize, caller: bool) -> Option<Box<dyn std::any::Any + Send>> {
        let mut first_panic = None;
        self.workers.fetch_add(1, Ordering::Relaxed);
        loop {
            let ticket = self.ticket.load(Ordering::Acquire);
            let job = (ticket & u64::from(u32::MAX)) as usize;
            if (ticket >> 32) as u32 != number || job >= jobs {
                break;
            }
            if self.ticket.compare_exchange_weak(ticket, ticket + 1, Ordering::AcqRel, Ordering::Relaxed).is_err() {
                continue;
            }
            // SAFETY: 이 회차의 일을 집었으므로 `run` 은 이 일이 끝나기(completed)를 기다린다 — 일은 살아 있다
            let work = unsafe { &*work.0 };
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| {
                #[cfg(feature = "thread-accounting")]
                let _working = crate::thread_accounting::enter(crate::thread_accounting::Category::Work);
                work(job)
            })) {
                if caller {
                    first_panic.get_or_insert(panic);
                } else {
                    self.panicked.store(true, Ordering::Release);
                }
            }
            self.completed.fetch_add(1, Ordering::AcqRel);
        }
        self.workers.fetch_sub(1, Ordering::Relaxed);
        first_panic
    }
}

/// 돕는 스레드들이 함께 보는 것. 돕는 스레드가 이것만 쥐어(`PoolOwner` 는 쥐지 않는다) 손잡이가 모두 사라지면 풀이 내려간다.
struct Pool {
    lanes: [Lane; LANES],
    /// 손잡이를 내준 레인 수(0번부터)
    handed: AtomicUsize,
    /// 그 가운데 `lane_beside` 로 내준 것
    handed_beside: AtomicUsize,
    /// 어느 레인이든 회차를 열 때마다 오른다 — 잠들지 않고 기다리는 스레드가 본다
    generation: AtomicU32,
    /// 멈춤 표시. 잠들 때는 이것을 잠그고 `generation` 을 다시 본다
    stop: Mutex<bool>,
    started: Condvar,
}

impl Pool {
    fn lock_stop(&self) -> MutexGuard<'_, bool> {
        self.stop.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 돕는 스레드가 갈 레인: 레인이 여럿이면 바깥 레인(0)에 아직 아무도 몰지 않는 일(기둥)부터 — 모는 스레드가 없는 기둥은 전혀
    /// 나아가지 못한다. 그 밖에는 지금 일하는 스레드가 가장 적은 레인, 같으면 남은 일이 많은 레인.
    fn pick_lane(&self) -> Option<&Lane> {
        let handed = self.handed.load(Ordering::Acquire);
        let mut best: Option<(&Lane, usize, usize)> = None;
        for (index, lane) in self.lanes[..handed].iter().enumerate() {
            let untaken = lane.untaken();
            if untaken == 0 {
                continue;
            }
            if index == 0 && handed > 1 {
                return Some(lane);
            }
            let workers = lane.workers.load(Ordering::Relaxed);
            if best.is_none_or(|(_, best_workers, best_untaken)| workers < best_workers || (workers == best_workers && untaken > best_untaken)) {
                best = Some((lane, workers, untaken));
            }
        }
        best.map(|(lane, _, _)| lane)
    }

    /// 일이 남은 레인 하나를 골라 그 회차의 일을 남은 것이 없을 때까지 한다. 고른 레인이 없으면 false. 일 안의 패닉은 그 레인에 표시된다.
    fn help(&self) -> bool {
        let Some(lane) = self.pick_lane() else { return false };
        let (number, work, jobs) = {
            let round = lane.lock();
            match round.work {
                Some(work) => (round.number, work, round.jobs),
                None => return false,
            }
        };
        lane.take_jobs(number, work, jobs, false);
        true
    }
}

/// 돕는 스레드의 주인 — 마지막 손잡이가 사라질 때 멈추고 거둔다.
struct PoolOwner {
    pool: Arc<Pool>,
    helpers: Vec<JoinHandle<()>>,
}

impl Drop for PoolOwner {
    fn drop(&mut self) {
        *self.pool.lock_stop() = true;
        self.pool.started.notify_all();
        for helper in self.helpers.drain(..) {
            // 일 안의 패닉은 이미 잡아 넘겼다 — 여기서 실패할 것이 없다
            let _ = helper.join();
        }
    }
}

/// 풀 하나의 레인 하나를 가리키는 손잡이. `new` 가 풀과 0번 레인을, `lane` 이 같은 풀의 다음 레인을 낸다. 레인이 여럿이면 돕는 스레드들이
/// 레인들의 회차를 오가며 돕는다 — 기둥마다 스레드를 묶어 두면 먼저 끝난 기둥의 스레드가 놀고 가장 느린 기둥을 모두가 기다린다.
pub(crate) struct EncoderThreads {
    owner: Arc<PoolOwner>,
    lane: usize,
}

impl EncoderThreads {
    /// `threads` 는 부르는 스레드까지 센 수다. 스레드를 못 띄우면 그만큼 적게 쓴다(1이면 그냥 차례로 한다).
    pub(crate) fn new(threads: usize) -> EncoderThreads {
        let pool = Arc::new(Pool {
            lanes: std::array::from_fn(|_| Lane::new()),
            handed: AtomicUsize::new(1),
            handed_beside: AtomicUsize::new(0),
            generation: AtomicU32::new(0),
            stop: Mutex::new(false),
            started: Condvar::new(),
        });
        let helpers = (1..threads)
            .map_while(|i| {
                let pool = pool.clone();
                std::thread::Builder::new().name(format!("screen-encoder-{i}")).spawn(move || helper_loop(&pool)).ok()
            })
            .collect();
        EncoderThreads { owner: Arc::new(PoolOwner { pool, helpers }), lane: 0 }
    }

    /// 같은 풀의 새 레인 손잡이. 그 `run` 은 다른 레인의 회차가 열려 있는 동안, 다른 레인의 일 안에서도 부를 수 있다.
    pub(crate) fn lane(&self) -> EncoderThreads {
        // 자리가 있을 때만 센다 — 세고 나서 거절하면 `handed` 가 레인 수를 넘어 돕는 스레드가 없는 레인을 훑는다
        let lane = self.owner.pool.handed.fetch_update(Ordering::AcqRel, Ordering::Acquire, |handed| (handed < LANES).then_some(handed + 1));
        EncoderThreads { owner: self.owner.clone(), lane: lane.expect("too many lanes in one encoder pool") }
    }

    /// 기둥 하나가 두 일을 겹칠 때 둘째 일이 쓰는 레인 — 기둥 수에는 넣지 않는다(`share`).
    pub(crate) fn lane_beside(&self) -> EncoderThreads {
        self.owner.pool.handed_beside.fetch_add(1, Ordering::AcqRel);
        self.lane()
    }

    /// 풀의 스레드 수(레인이 여럿이면 레인들이 나눠 쓴다).
    pub(crate) fn count(&self) -> usize {
        self.owner.helpers.len() + 1
    }

    /// 스레드마다 상태를 잡는 일이 쓸 수: 기둥 레인이면 풀을 기둥 수로 나눈 몫(올림), 아니면 풀의 수. 무손실 층의 띠 묶음은 묶음마다
    /// 모델(9MB 남짓)을 두고 장마다 내용 기억을 베끼며 첫 띠 앞을 다시 훑는다 — 풀의 수를 기둥마다 쓰면 1080p 기둥 넷 10스레드에서
    /// 화면 전체가 무손실인 장의 모델이 기둥마다 7 ~ 8개(합 29개)로, 기둥마다 풀을 따로 둔 때(합 10개)의 세 배다. 몫으로 줄이자 매 장
    /// 초기화한 에디터 화면이 장당 −8.6%, 최대 작업 집합 611 → 562MB(2026-12-21 실측). 비트열은 묶음 수와 무관하다.
    pub(crate) fn share(&self) -> usize {
        let pool = &self.owner.pool;
        let column_lanes = pool.handed.load(Ordering::Acquire) - 1 - pool.handed_beside.load(Ordering::Acquire);
        if self.lane == 0 || column_lanes == 0 {
            self.count()
        } else {
            self.count().div_ceil(column_lanes)
        }
    }

    /// `work(0)..work(jobs-1)` 을 나눠 하고 모두 끝나면 돌아온다. 번호는 작은 것부터 나눠 준다(파면 진행이 이 순서에 기댄다).
    /// `work` 안에서 같은 레인의 `run` 을 다시 부르면 안 된다 — 회차 장부가 하나라 영원히 기다린다. 다른 레인의 `run` 은 된다.
    pub(crate) fn run(&self, jobs: usize, work: &Work<'_>) {
        if self.owner.helpers.is_empty() || jobs < 2 {
            (0..jobs).for_each(work);
            return;
        }
        assert!(jobs < u32::MAX as usize, "too many jobs in one round");
        let pool = &*self.owner.pool;
        let lane = &pool.lanes[self.lane];
        // SAFETY: 수명만 늘린다. 아래에서 모든 일이 끝날 때까지 기다리므로 `work` 가 먼저 사라지지 않는다(이쪽이 패닉해도 기다린다)
        let pointer = WorkPointer(unsafe { std::mem::transmute::<*const Work<'_>, *const Work<'static>>(work) });
        let number = {
            let mut round = lane.lock();
            round.number = round.number.wrapping_add(1);
            round.work = Some(pointer);
            round.jobs = jobs;
            lane.completed.store(0, Ordering::Relaxed);
            lane.ticket.store(u64::from(round.number) << 32, Ordering::Release);
            lane.open_jobs.store(jobs, Ordering::Release);
            round.number
        };
        // 잠든 스레드는 `stop` 을 잠근 채 세대를 보고 잠든다 — 그 잠금 안에서 올려야 깨우기를 놓치지 않는다
        {
            let _stop = pool.lock_stop();
            pool.generation.fetch_add(1, Ordering::AcqRel);
        }
        pool.started.notify_all();
        let mine = lane.take_jobs(number, pointer, jobs, true);
        if self.lane == 0 && pool.handed.load(Ordering::Acquire) > 1 {
            // 바깥 레인(기둥들을 띄운 회차)을 연 스레드는 기둥들을 기다리는 동안 다른 레인을 돕는다 — 기다리기만 하면 스레드 하나가 논다
            #[cfg(feature = "thread-accounting")]
            let _idle = crate::thread_accounting::enter(crate::thread_accounting::Category::OuterIdle);
            let mut spins = 0u32;
            while lane.completed.load(Ordering::Acquire) < jobs {
                if pool.help() {
                    continue;
                }
                spins += 1;
                if spins.is_multiple_of(64) {
                    std::thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            }
        } else {
            #[cfg(feature = "thread-accounting")]
            let _waiting = crate::thread_accounting::enter(crate::thread_accounting::Category::RoundEnd);
            wait_until(&lane.completed, jobs);
        }
        lane.open_jobs.store(0, Ordering::Release);
        lane.lock().work = None;
        if let Some(panic) = mine {
            lane.panicked.store(false, Ordering::Relaxed);
            resume_unwind(panic);
        }
        if lane.panicked.swap(false, Ordering::Acquire) {
            panic!("a screen encoder thread panicked");
        }
    }

    /// 파면 진행: `cell(x, y)` 는 왼쪽 칸 전부와 윗줄의 `x + ahead` 칸까지 끝난 뒤에 불린다. 윗줄을 보는 예측(벡터 · DC)을 줄마다 나눠 할 때 쓴다.
    pub(crate) fn run_wavefront(&self, columns: usize, rows: usize, ahead: usize, cell: &(dyn Fn(usize, usize) + Sync)) {
        if self.owner.helpers.is_empty() || rows < 2 {
            (0..rows).for_each(|y| (0..columns).for_each(|x| cell(x, y)));
            return;
        }
        let done: Vec<AtomicUsize> = (0..rows).map(|_| AtomicUsize::new(0)).collect();
        self.run(rows, &|y| {
            // 한 줄이 패닉해도 아랫줄이 영영 기다리지 않게 — 패닉은 run 이 다시 던진다
            let _open_row = OpenRowOnDrop { done: &done[y], columns };
            for x in 0..columns {
                if y > 0 {
                    // 기다리지 않는 칸(대부분)에서 시계를 읽지 않게 먼저 본다
                    #[cfg(feature = "thread-accounting")]
                    let _waiting = (done[y - 1].load(Ordering::Acquire) < (x + ahead + 1).min(columns))
                        .then(|| crate::thread_accounting::enter(crate::thread_accounting::Category::Wavefront));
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

fn helper_loop(pool: &Pool) {
    #[cfg(feature = "thread-accounting")]
    let _helper = crate::thread_accounting::enter(crate::thread_accounting::Category::HelperIdle);
    loop {
        // 세대를 먼저 읽고 훑는다 — 훑은 뒤에 열린 회차는 세대가 달라져 다시 훑게 한다
        let seen = pool.generation.load(Ordering::Acquire);
        if pool.help() {
            continue;
        }
        // 다음 회차를 잠시 잠들지 않고 기다린다 — 그사이 회차가 열리면 깨우는 값을 치르지 않는다. 레인이 여럿이면 어느 레인이든 회차가 열릴 때마다
        // 다시 돌아 거의 잠들지 않으므로 가끔 양보한다: 스레드가 코어보다 많을 때 일하는 스레드의 자리를 뺏지 않게(1080p 기둥 넷 10스레드를
        // 8코어에 묶고 양보하는 판이 양보 없는 판보다 장당 −8.2%, 같은 프로세스에서 번갈아 2026-12-21 실측)
        let spin_start = Instant::now();
        let mut spins = 0u32;
        while pool.generation.load(Ordering::Acquire) == seen {
            spins += 1;
            if spins.is_multiple_of(64) {
                if spin_start.elapsed() > HELPER_SPIN {
                    break;
                }
                std::thread::yield_now();
            } else {
                std::hint::spin_loop();
            }
        }
        #[cfg(feature = "thread-accounting")]
        let sleeping = crate::thread_accounting::enter(crate::thread_accounting::Category::Sleep);
        let mut stop = pool.lock_stop();
        while !*stop && pool.generation.load(Ordering::Acquire) == seen {
            stop = pool.started.wait(stop).unwrap_or_else(|e| e.into_inner());
        }
        #[cfg(feature = "thread-accounting")]
        drop(sleeping);
        if *stop {
            return;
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

    /// 기둥 넷을 흉내 낸다: 바깥 레인의 일 하나가 안쪽 레인 하나를 끝까지 몬다(파면 + 보통 회차). 일마다 한 번, 동시에 일하는 스레드는 풀의 수 이하.
    /// 돌려주는 것: 안쪽 레인 가운데 그 레인의 일을 가장 많은 스레드가 한 레인의 스레드 수.
    fn run_nested_lanes(outer: &EncoderThreads, inner: &[EncoderThreads], active: &AtomicUsize, most: &AtomicUsize) -> usize {
        run_nested_lanes_held(outer, inner, active, most, None)
    }

    /// `held_until` 이 있으면 안쪽 레인의 일은 그 레인에 두 번째 스레드가 올 때까지(늦어도 그 시각까지) 붙든다 — 일이 짧으면(release) 돕는 스레드가
    /// 깨기 전에 회차가 끝나, 돕기를 보는 단언이 스케줄 운에 달린다(다른 시험과 함께 돌 때 8번에 4번 빨갰다, 2026-12-21).
    fn run_nested_lanes_held(outer: &EncoderThreads, inner: &[EncoderThreads], active: &AtomicUsize, most: &AtomicUsize, held_until: Option<Instant>) -> usize {
        let hits: Vec<Vec<AtomicUsize>> = inner.iter().map(|_| (0..64).map(|_| AtomicUsize::new(0)).collect()).collect();
        let workers: Vec<Mutex<Vec<std::thread::ThreadId>>> = inner.iter().map(|_| Mutex::new(Vec::new())).collect();
        let leaf = |lane: usize, job: usize| {
            let now = active.fetch_add(1, Ordering::AcqRel) + 1;
            most.fetch_max(now, Ordering::AcqRel);
            hits[lane][job].fetch_add(1, Ordering::Relaxed);
            let mut seen = workers[lane].lock().unwrap_or_else(|e| e.into_inner());
            let me = std::thread::current().id();
            if !seen.contains(&me) {
                seen.push(me);
            }
            drop(seen);
            while held_until.is_some_and(|until| Instant::now() < until) && workers[lane].lock().unwrap_or_else(|e| e.into_inner()).len() < 2 {
                std::thread::yield_now();
            }
            std::hint::black_box((0..200 * (lane + 1)).sum::<usize>());
            active.fetch_sub(1, Ordering::AcqRel);
        };
        outer.run(inner.len(), &|lane| {
            inner[lane].run(64, &|job| leaf(lane, job));
            let done: Vec<AtomicBool> = (0..8 * 8).map(|_| AtomicBool::new(false)).collect();
            inner[lane].run_wavefront(8, 8, 1, &|x, y| {
                assert!(x == 0 || done[y * 8 + x - 1].load(Ordering::Acquire));
                assert!(y == 0 || (0..=(x + 1).min(7)).all(|u| done[(y - 1) * 8 + u].load(Ordering::Acquire)));
                done[y * 8 + x].store(true, Ordering::Release);
            });
        });
        assert!(hits.iter().flatten().all(|h| h.load(Ordering::Relaxed) == 1));
        workers.iter().map(|seen| seen.lock().unwrap_or_else(|e| e.into_inner()).len()).max().unwrap_or(0)
    }

    #[test]
    fn lanes_of_one_pool_run_nested_inside_the_outer_lane() {
        // 바깥 레인 하나 + 기둥마다 하나
        assert!(crate::screen_columns::SCREEN_COLUMNS_MAX < LANES);
        for threads in [1, 2, 3, 8] {
            let outer = EncoderThreads::new(threads);
            let inner: Vec<EncoderThreads> = (0..4).map(|_| outer.lane()).collect();
            assert!(inner.iter().all(|lane| lane.count() == threads));
            let (active, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            for _ in 0..200 {
                run_nested_lanes(&outer, &inner, &active, &most);
            }
            // 도울 스레드가 남을 때만 붙든다 — 남지 않으면 올 스레드가 없어 시각까지 기다리기만 한다
            let held_until = (threads > inner.len()).then(|| Instant::now() + Duration::from_secs(10));
            let helped = run_nested_lanes_held(&outer, &inner, &active, &most, held_until);
            assert!(most.load(Ordering::Relaxed) <= threads, "{threads} threads: {} jobs ran at once", most.load(Ordering::Relaxed));
            // 스레드가 기둥보다 많으면 남는 스레드가 기둥의 회차를 돕는다 — 레인마다 그 레인을 연 스레드 하나만 일하면 묶어 둔 것과 같다
            if threads > inner.len() {
                assert!(helped >= 2, "{threads} threads: no inner lane was helped by another thread");
            }
        }
    }

    #[test]
    fn column_lanes_size_their_per_thread_state_by_their_share() {
        for (threads, share) in [(1, 1), (3, 1), (5, 2), (7, 2), (8, 2), (10, 3), (16, 4)] {
            let outer = EncoderThreads::new(threads);
            assert_eq!(outer.share(), threads, "a pool with one lane uses all of it");
            let inner: Vec<EncoderThreads> = (0..4).map(|_| outer.lane()).collect();
            assert_eq!(outer.share(), threads, "the outer lane keeps the whole pool");
            assert!(inner.iter().all(|lane| lane.share() == share), "{threads} threads in four columns");
        }
    }

    #[test]
    fn a_refused_lane_leaves_the_pool_working() {
        let outer = EncoderThreads::new(4);
        let inner: Vec<EncoderThreads> = (1..LANES).map(|_| outer.lane()).collect();
        for _ in 0..3 {
            assert!(catch_unwind(AssertUnwindSafe(|| outer.lane())).is_err());
        }
        assert_eq!(outer.owner.pool.handed.load(Ordering::Acquire), LANES);
        let (active, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        for _ in 0..20 {
            run_nested_lanes(&outer, &inner[..4], &active, &most);
        }
    }

    #[test]
    fn lanes_of_one_pool_run_from_several_threads_at_once() {
        let pool = EncoderThreads::new(4);
        let lanes: Vec<EncoderThreads> = (0..4).map(|_| pool.lane()).collect();
        std::thread::scope(|scope| {
            for lane in &lanes {
                scope.spawn(move || {
                    for jobs in (0..300).map(|i| i % 40) {
                        let hits: Vec<AtomicUsize> = (0..jobs).map(|_| AtomicUsize::new(0)).collect();
                        lane.run(jobs, &|i| {
                            hits[i].fetch_add(1, Ordering::Relaxed);
                        });
                        assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
                    }
                });
            }
        });
    }

    #[test]
    fn a_panic_in_an_inner_lane_reaches_the_outer_caller_and_the_pool_still_works() {
        for threads in [2, 3, 8] {
            let outer = EncoderThreads::new(threads);
            let inner: Vec<EncoderThreads> = (0..4).map(|_| outer.lane()).collect();
            for round in 0..20 {
                let broken = round % 4;
                let result = catch_unwind(AssertUnwindSafe(|| outer.run(4, &|lane| inner[lane].run_wavefront(20, 10, 1, &|x, y| assert!(lane != broken || (x, y) != (11, 4))))));
                assert!(result.is_err(), "{threads} threads: the inner panic of lane {broken} was lost");
                let (active, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
                run_nested_lanes(&outer, &inner, &active, &most);
            }
        }
    }

    #[test]
    fn dropping_every_handle_stops_the_helpers() {
        for threads in [2, 8] {
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let outer = EncoderThreads::new(threads);
                let inner: Vec<EncoderThreads> = (0..4).map(|_| outer.lane()).collect();
                let (active, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
                run_nested_lanes(&outer, &inner, &active, &most);
                // 바깥 손잡이를 먼저 버려도 안쪽 손잡이가 남으면 풀은 산다
                drop(outer);
                inner[3].run(10, &|_| {});
                drop(inner);
                sent.send(()).unwrap();
            });
            received.recv_timeout(Duration::from_secs(20)).unwrap_or_else(|_| panic!("{threads} threads: dropping the handles did not stop the helpers"));
        }
    }
}
