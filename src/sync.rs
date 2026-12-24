//! Small concurrency helpers.

use std::sync::{Condvar, Mutex};

/// A counting semaphore with two classes of waiter: while an urgent one waits, a free permit
/// goes to it, never to an ordinary waiter (PER-84).
pub struct Semaphore {
    st: Mutex<SemState>,
    cv: Condvar,
}

struct SemState {
    free: usize,
    urgent_waiting: usize,
}

impl Semaphore {
    pub fn new(n: usize) -> Semaphore {
        Semaphore { st: Mutex::new(SemState { free: n.max(1), urgent_waiting: 0 }), cv: Condvar::new() }
    }

    pub fn acquire(&self) -> SemGuard<'_> {
        self.acquire_prio(false)
    }

    pub fn acquire_prio(&self, urgent: bool) -> SemGuard<'_> {
        let mut st = self.st.lock().unwrap();
        if urgent {
            st.urgent_waiting += 1;
            while st.free == 0 {
                st = self.cv.wait(st).unwrap();
            }
            st.urgent_waiting -= 1;
        } else {
            while st.free == 0 || st.urgent_waiting > 0 {
                st = self.cv.wait(st).unwrap();
            }
        }
        st.free -= 1;
        SemGuard { sem: self }
    }

    /// Take up to `max` permits that are free right now, without waiting (none while an
    /// urgent waiter wants one).
    pub fn try_acquire_up_to(&self, max: usize) -> Vec<SemGuard<'_>> {
        let mut st = self.st.lock().unwrap();
        let n = if st.urgent_waiting > 0 { 0 } else { st.free.min(max) };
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

    #[test]
    fn urgent_waiter_goes_first() {
        let sem = Arc::new(Semaphore::new(1));
        let order = Arc::new(Mutex::new(vec![]));
        let held = sem.acquire();
        let started = Arc::new(AtomicUsize::new(0));
        let mut hs = vec![];
        for (name, urgent) in [("plain", false), ("urgent", true)] {
            let (sem, order, st) = (sem.clone(), order.clone(), started.clone());
            hs.push(std::thread::spawn(move || {
                st.fetch_add(1, Ordering::SeqCst);
                let _g = sem.acquire_prio(urgent);
                order.lock().unwrap().push(name);
            }));
            // the plain waiter is queued before the urgent one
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
        assert_eq!(*order.lock().unwrap(), vec!["urgent", "plain"]);
    }
}
