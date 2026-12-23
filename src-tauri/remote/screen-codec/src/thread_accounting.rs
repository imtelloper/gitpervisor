//! 인코더 스레드 회계(기능 `thread-accounting`, 기본 꺼짐) — 스레드마다 벽시계를 "지금 무엇을 하나"로 나눠 더한다. 여러 스레드에서 덜 빨라지는
//! 까닭이 기다리며 도는 시간인지, 기둥 몰이 스레드의 직렬 구간인지, 여러 스레드라서 부푼 일인지를 가르려고 둔다. 측정 전용이다 — 기능을 끈
//! 빌드에는 이 모듈도, 부르는 자리도 없다(`encoder_threads` · `lib` 의 `#[cfg]` 문).
//!
//! 스레드는 늘 갈래 하나에 있고, 갈래를 바꿀 때 지난 갈래에 그사이 시간을 더한다(겹쳐 세지 않는다 — 일 안에서 기다리면 그동안은 기다림이다).
//! 읽는 쪽은 "지금까지 더한 값 + 지금 갈래에 머문 시간"을 스레드마다 모은다 — 잠든 돕는 스레드는 깰 때까지 더하지 않으므로, 장의 앞뒤에서
//! 이 값을 떠 빼야 장 안의 몫이 맞는다. 스레드 자리마다 시퀀스 잠금을 두어 반쯤 바꾼 값을 읽지 않는다(쓰는 쪽은 그 스레드 하나뿐이다).

use std::sync::atomic::{fence, AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// 갈래. `Serial` 은 기둥 몰이 스레드가 회차 밖에서 혼자 하는 일(기둥 번호마다), `Work` 는 회차의 일 하나를 하는 동안이다.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Category {
    /// 인코더 밖(부르는 스레드가 장 사이에 있을 때) — 세지 않는다
    Outside,
    Work,
    /// W1 — 파면 줄이 윗줄을 기다린다
    Wavefront,
    /// W2 — 안쪽 레인을 연 스레드가 회차의 마지막 일을 기다린다
    RoundEnd,
    /// W3 — 바깥 레인(기둥들)을 연 스레드가 도울 일 없이 돈다
    OuterIdle,
    /// W4 — 돕는 스레드가 새 회차를 기다리며 돈다(레인 고르기 포함)
    HelperIdle,
    /// 돕는 스레드가 condvar 에서 잔다
    Sleep,
    Serial(usize),
}

const SERIAL_SLOTS: usize = 8;
/// 갈래 칸: 0 = Outside, 1..=6 = 위 차례, 7.. = 기둥마다 Serial
const CATEGORY_SLOTS: usize = 7 + SERIAL_SLOTS;
/// 동시에 세는 스레드 수 상한 — 인코더 풀(스레드 16 남짓)과 부르는 스레드들이면 넉넉하다. 넘는 스레드는 세지 않는다.
const THREAD_SLOTS: usize = 64;

impl Category {
    fn slot(self) -> usize {
        match self {
            Category::Outside => 0,
            Category::Work => 1,
            Category::Wavefront => 2,
            Category::RoundEnd => 3,
            Category::OuterIdle => 4,
            Category::HelperIdle => 5,
            Category::Sleep => 6,
            Category::Serial(column) => 7 + column.min(SERIAL_SLOTS - 1),
        }
    }
}

struct ThreadSlot {
    taken: AtomicBool,
    /// 홀수면 쓰는 중
    sequence: AtomicU64,
    category: AtomicU64,
    since: AtomicU64,
    totals: [AtomicU64; CATEGORY_SLOTS],
}

static THREADS: [ThreadSlot; THREAD_SLOTS] = [const {
    ThreadSlot {
        taken: AtomicBool::new(false),
        sequence: AtomicU64::new(0),
        category: AtomicU64::new(0),
        since: AtomicU64::new(0),
        totals: [const { AtomicU64::new(0) }; CATEGORY_SLOTS],
    }
}; THREAD_SLOTS];

fn now_ns() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// 스레드가 쥔 자리 — 스레드가 끝나면 내놓는다(인코더를 열 때마다 돕는 스레드가 새로 선다). 내놓은 자리의 합은 그대로 남아, 앞뒤로 떠 빼는
/// 읽기에는 영향이 없다(자리가 장 안에서 주인을 바꾸지는 않는다 — 스레드는 인코더를 닫을 때만 끝난다).
struct HeldSlot(Option<usize>);

impl Drop for HeldSlot {
    fn drop(&mut self) {
        if let Some(index) = self.0 {
            THREADS[index].taken.store(false, Ordering::Release);
        }
    }
}

thread_local! {
    static HELD: HeldSlot = HeldSlot(take_slot());
}

fn take_slot() -> Option<usize> {
    let index = THREADS.iter().position(|slot| slot.taken.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
    let slot = &THREADS[index];
    let sequence = slot.sequence.load(Ordering::Relaxed);
    slot.sequence.store(sequence + 1, Ordering::Relaxed);
    fence(Ordering::Release);
    slot.category.store(0, Ordering::Relaxed);
    slot.since.store(now_ns(), Ordering::Relaxed);
    slot.sequence.store(sequence + 2, Ordering::Release);
    Some(index)
}

/// 이 스레드를 `to` 갈래로 옮기고 있던 갈래를 돌려준다(세지 않는 스레드면 Outside).
fn switch(to: Category) -> Category {
    let Some(index) = HELD.try_with(|held| held.0).ok().flatten() else { return Category::Outside };
    let slot = &THREADS[index];
    let now = now_ns();
    let sequence = slot.sequence.load(Ordering::Relaxed);
    slot.sequence.store(sequence + 1, Ordering::Relaxed);
    fence(Ordering::Release);
    let from = slot.category.load(Ordering::Relaxed) as usize;
    let since = slot.since.load(Ordering::Relaxed);
    slot.totals[from].fetch_add(now.saturating_sub(since), Ordering::Relaxed);
    slot.category.store(to.slot() as u64, Ordering::Relaxed);
    slot.since.store(now, Ordering::Relaxed);
    slot.sequence.store(sequence + 2, Ordering::Release);
    category_of_slot(from)
}

fn category_of_slot(slot: usize) -> Category {
    match slot {
        0 => Category::Outside,
        1 => Category::Work,
        2 => Category::Wavefront,
        3 => Category::RoundEnd,
        4 => Category::OuterIdle,
        5 => Category::HelperIdle,
        6 => Category::Sleep,
        column => Category::Serial(column - 7),
    }
}

/// 떨어질 때 들어오기 전 갈래로 되돌린다 — 일이 패닉해도 되돌아간다.
pub(crate) struct Entered(Category);

impl Drop for Entered {
    fn drop(&mut self) {
        switch(self.0);
    }
}

pub(crate) fn enter(category: Category) -> Entered {
    Entered(switch(category))
}

/// 모든 스레드의 갈래별 합(ns) — 지금 머무는 갈래는 지금까지의 시간을 더해 읽는다. 장 앞뒤로 떠 뺀다.
pub(crate) fn snapshot() -> [u64; CATEGORY_SLOTS] {
    let mut sums = [0u64; CATEGORY_SLOTS];
    for slot in &THREADS {
        loop {
            let before = slot.sequence.load(Ordering::Acquire);
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let mut read = [0u64; CATEGORY_SLOTS];
            read.iter_mut().zip(&slot.totals).for_each(|(value, total)| *value = total.load(Ordering::Relaxed));
            let (category, since) = (slot.category.load(Ordering::Relaxed) as usize, slot.since.load(Ordering::Relaxed));
            let now = now_ns();
            fence(Ordering::Acquire);
            if slot.sequence.load(Ordering::Relaxed) != before {
                continue;
            }
            read[category] += now.saturating_sub(since);
            sums.iter_mut().zip(read).for_each(|(sum, value)| *sum += value);
            break;
        }
    }
    sums
}

/// 갈래 이름과 `snapshot` 칸 — 측정 도구가 JSON 으로 찍는다(Outside 는 빼고, Serial 은 기둥마다).
pub(crate) const NAMES: [&str; 6] = ["work", "w1_wavefront", "w2_round_end", "w3_outer_idle", "w4_helper_idle", "sleep"];

pub(crate) fn named(sums: &[u64; CATEGORY_SLOTS]) -> ([u64; 6], [u64; SERIAL_SLOTS]) {
    let mut named = [0; 6];
    named.copy_from_slice(&sums[1..7]);
    let mut serial = [0; SERIAL_SLOTS];
    serial.copy_from_slice(&sums[7..]);
    (named, serial)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encoder_threads::EncoderThreads;
    use std::time::Duration;

    fn difference(after: [u64; CATEGORY_SLOTS], before: [u64; CATEGORY_SLOTS]) -> ([u64; 6], [u64; SERIAL_SLOTS]) {
        let mut spent = [0; CATEGORY_SLOTS];
        spent.iter_mut().zip(after.iter().zip(before)).for_each(|(out, (a, b))| *out = a.saturating_sub(b));
        named(&spent)
    }

    /// 몰이 스레드의 직렬 잠 · 일 안의 잠이 제 갈래로 가고, 모든 갈래의 합이 스레드 수 × 벽시계를 넘지 않는다(겹쳐 세지 않는다).
    /// 다른 시험이 같은 프로세스에서 인코더를 돌리면 그 스레드도 세므로(위쪽 한계가 깨진다) 따로 돌린다:
    /// `cargo test -p gpv-screen-codec --lib --features thread-accounting accounting_splits -- --ignored`
    #[test]
    #[ignore = "counts every encoder thread in the process — run alone with --ignored"]
    fn accounting_splits_serial_work_and_waits_without_double_counting() {
        let threads = 4;
        let outer = EncoderThreads::new(threads);
        let inner: Vec<EncoderThreads> = (0..2).map(|_| outer.lane()).collect();
        // 돕는 스레드가 자리를 잡고 잠들게 한 번 돌려 둔다. 그 뒤 쉬는 것은 `before` 가 잠든 스레드의 지금 갈래 시간까지 읽는지 보려고다 —
        // 안 읽으면 그 30ms 잠이 장 안 몫으로 넘어와 아래 위쪽 한계가 깨진다
        outer.run(2, &|lane| inner[lane].run(4, &|_| {}));
        std::thread::sleep(Duration::from_millis(30));
        let before = snapshot();
        let wall = Instant::now();
        outer.run(2, &|lane| {
            let _serial = enter(Category::Serial(lane));
            std::thread::sleep(Duration::from_millis(20));
            inner[lane].run(4, &|_| std::thread::sleep(Duration::from_millis(10)));
            // 안쪽 회차에서 나오면 직렬 갈래로 되돌아와야 한다
            std::thread::sleep(Duration::from_millis(20));
        });
        let wall = wall.elapsed().as_nanos() as u64;
        let (named, serial) = difference(snapshot(), before);
        let ms = |ns: u64| ns as f64 / 1e6;
        assert!(serial[0] >= 39_000_000 && serial[1] >= 39_000_000, "serial {:?}", serial.map(ms));
        // 레인마다 10ms 일 넷 = 40ms, 두 레인 80ms
        assert!(named[0] >= 75_000_000, "work {}", ms(named[0]));
        let total: u64 = named.iter().chain(&serial).sum();
        assert!(total <= threads as u64 * wall + 2_000_000, "accounted {} ms > {threads} x {} ms", ms(total), ms(wall));

        // 실제 인코더에서는 기둥을 모는 자리(`encode_columns`)가 기둥마다 직렬 갈래를 연다
        let (width, height) = (520, 150);
        let mut encoder = crate::ScreenEncoder::new_with_columns(width, height, 2, 2).unwrap();
        let before = snapshot();
        encoder.encode_bgra(&crate::tests::text_like_bgra(width, height, 0), &mut Vec::new()).unwrap();
        let (_, serial) = difference(snapshot(), before);
        assert!(serial[0] > 0 && serial[1] > 0, "encoder serial {:?}", serial.map(ms));
    }
}
