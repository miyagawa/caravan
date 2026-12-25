//! Small concurrency helpers.

use std::sync::{Condvar, Mutex};

/// A counting semaphore whose waiters have a priority level (0 the lowest, up to
/// `LEVELS - 1`) and, within a level, a rank: a free permit goes to the waiter at the
/// highest level waiting, never to a lower one (PER-84, PER-36), and among those to the
/// highest rank, then to the one that came first (PER-130).
pub struct Semaphore {
    st: Mutex<SemState>,
    cv: Condvar,
}

pub const LEVELS: usize = 4;

struct SemState {
    free: usize,
    /// (level, rank, arrival) per waiter
    waiting: Vec<(usize, u64, u64)>,
    arrivals: u64,
}

impl SemState {
    fn waiting_above(&self, level: usize) -> bool {
        self.waiting.iter().any(|w| w.0 > level)
    }

    /// The arrival number of the waiter a free permit goes to
    fn next(&self) -> Option<u64> {
        self.waiting.iter().max_by_key(|w| (w.0, w.1, std::cmp::Reverse(w.2))).map(|w| w.2)
    }
}

impl Semaphore {
    pub fn new(n: usize) -> Semaphore {
        Semaphore { st: Mutex::new(SemState { free: n.max(1), waiting: vec![], arrivals: 0 }), cv: Condvar::new() }
    }

    pub fn acquire(&self) -> SemGuard<'_> {
        self.acquire_at(0)
    }

    /// Two classes: urgent (the top level) or ordinary (level 0)
    pub fn acquire_prio(&self, urgent: bool) -> SemGuard<'_> {
        self.acquire_at(if urgent { LEVELS - 1 } else { 0 })
    }

    pub fn acquire_at(&self, level: usize) -> SemGuard<'_> {
        self.acquire_ranked(level, 0)
    }

    pub fn acquire_ranked(&self, level: usize, rank: u64) -> SemGuard<'_> {
        let level = level.min(LEVELS - 1);
        let mut st = self.st.lock().unwrap();
        st.arrivals += 1;
        let me = st.arrivals;
        st.waiting.push((level, rank, me));
        while st.free == 0 || st.next() != Some(me) {
            st = self.cv.wait(st).unwrap();
        }
        st.waiting.retain(|w| w.2 != me);
        st.free -= 1;
        // the next in line may take another free permit
        if st.free > 0 && !st.waiting.is_empty() {
            self.cv.notify_all();
        }
        SemGuard { sem: self }
    }

    /// Take up to `max` permits that are free right now, without waiting (none while
    /// anyone waits above the lowest level: a waiting step goes before extra -j for one
    /// that runs).
    pub fn try_acquire_up_to(&self, max: usize) -> Vec<SemGuard<'_>> {
        let mut st = self.st.lock().unwrap();
        let n = if st.waiting_above(0) { 0 } else { st.free.min(max) };
        st.free -= n;
        (0..n).map(|_| SemGuard { sem: self }).collect()
    }
}

pub struct SemGuard<'a> {
    sem: &'a Semaphore,
}

impl Drop for SemGuard<'_> {
    fn drop(&mut self) {
        self.sem.st.lock().unwrap().free += 1;
        // every waiter: the one woken by notify_one could be an ordinary one that may not take it
        self.sem.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Queue waiters at `levels` in that order behind a held permit; the order they get it in
    fn order_of(levels: &[(&'static str, usize)]) -> Vec<&'static str> {
        order_of_ranked(&levels.iter().map(|&(n, l)| (n, l, 0)).collect::<Vec<_>>())
    }

    /// Queue waiters at (level, rank) in that order behind a held permit
    fn order_of_ranked(levels: &[(&'static str, usize, u64)]) -> Vec<&'static str> {
        let sem = Arc::new(Semaphore::new(1));
        let order = Arc::new(Mutex::new(vec![]));
        let held = sem.acquire();
        let started = Arc::new(AtomicUsize::new(0));
        let mut hs = vec![];
        for &(name, level, rank) in levels {
            let (sem, order, st) = (sem.clone(), order.clone(), started.clone());
            hs.push(std::thread::spawn(move || {
                st.fetch_add(1, Ordering::SeqCst);
                let _g = sem.acquire_ranked(level, rank);
                order.lock().unwrap().push(name);
                // hold it a moment, so the next is chosen among all the rest
                std::thread::sleep(std::time::Duration::from_millis(20));
            }));
            while started.load(Ordering::SeqCst) < hs.len() {
                std::thread::yield_now();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(sem.try_acquire_up_to(1).is_empty());
        drop(held);
        for h in hs {
            h.join().unwrap();
        }
        Arc::try_unwrap(order).unwrap().into_inner().unwrap()
    }

    #[test]
    fn urgent_waiter_goes_first() {
        assert_eq!(order_of(&[("plain", 0), ("urgent", LEVELS - 1)]), vec!["urgent", "plain"]);
    }

    #[test]
    fn higher_level_goes_first() {
        assert_eq!(order_of(&[("build", 0), ("xs", 1), ("configure", 2), ("urgent", 3)]), vec!["urgent", "configure", "xs", "build"]);
    }

    #[test]
    fn higher_rank_goes_first_within_a_level() {
        assert_eq!(
            order_of_ranked(&[("first", 0, 5), ("short", 0, 1), ("long", 0, 9), ("tie", 0, 5), ("configure", 2, 0)]),
            vec!["configure", "long", "first", "tie", "short"]
        );
    }

    #[test]
    fn same_rank_goes_in_arrival_order() {
        assert_eq!(order_of(&[("a", 0), ("b", 0), ("c", 0)]), vec!["a", "b", "c"]);
    }
}
