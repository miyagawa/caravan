//! Small concurrency helpers.

use std::sync::{Condvar, Mutex};

/// A counting semaphore whose waiters have a priority level (0 the lowest, up to
/// `LEVELS - 1`): a free permit goes to a waiter at the highest level waiting, never to a
/// lower one (PER-84, PER-36).
pub struct Semaphore {
    st: Mutex<SemState>,
    cv: Condvar,
}

pub const LEVELS: usize = 4;

struct SemState {
    free: usize,
    /// waiters per level
    waiting: [usize; LEVELS],
}

impl SemState {
    fn waiting_above(&self, level: usize) -> bool {
        self.waiting[level + 1..].iter().any(|&n| n > 0)
    }
}

impl Semaphore {
    pub fn new(n: usize) -> Semaphore {
        Semaphore { st: Mutex::new(SemState { free: n.max(1), waiting: [0; LEVELS] }), cv: Condvar::new() }
    }

    pub fn acquire(&self) -> SemGuard<'_> {
        self.acquire_at(0)
    }

    /// Two classes: urgent (the top level) or ordinary (level 0)
    pub fn acquire_prio(&self, urgent: bool) -> SemGuard<'_> {
        self.acquire_at(if urgent { LEVELS - 1 } else { 0 })
    }

    pub fn acquire_at(&self, level: usize) -> SemGuard<'_> {
        let level = level.min(LEVELS - 1);
        let mut st = self.st.lock().unwrap();
        st.waiting[level] += 1;
        while st.free == 0 || st.waiting_above(level) {
            st = self.cv.wait(st).unwrap();
        }
        st.waiting[level] -= 1;
        st.free -= 1;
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
        let sem = Arc::new(Semaphore::new(1));
        let order = Arc::new(Mutex::new(vec![]));
        let held = sem.acquire();
        let started = Arc::new(AtomicUsize::new(0));
        let mut hs = vec![];
        for &(name, level) in levels {
            let (sem, order, st) = (sem.clone(), order.clone(), started.clone());
            hs.push(std::thread::spawn(move || {
                st.fetch_add(1, Ordering::SeqCst);
                let _g = sem.acquire_at(level);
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
}
