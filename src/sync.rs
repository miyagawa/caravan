//! Small concurrency helpers.

use std::sync::{Condvar, Mutex};

pub struct Semaphore {
    count: Mutex<usize>,
    cv: Condvar,
}

impl Semaphore {
    pub fn new(n: usize) -> Semaphore {
        Semaphore { count: Mutex::new(n.max(1)), cv: Condvar::new() }
    }

    pub fn acquire(&self) -> SemGuard<'_> {
        let mut c = self.count.lock().unwrap();
        while *c == 0 {
            c = self.cv.wait(c).unwrap();
        }
        *c -= 1;
        SemGuard { sem: self }
    }
}

pub struct SemGuard<'a> {
    sem: &'a Semaphore,
}

impl Drop for SemGuard<'_> {
    fn drop(&mut self) {
        *self.sem.count.lock().unwrap() += 1;
        self.sem.cv.notify_one();
    }
}
