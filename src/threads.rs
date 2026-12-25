//! A global budget for the engine's threads. The engine gives each install target and each
//! dependency its own thread, and most of them only wait (on a dist another thread is
//! building, or on the job semaphore), so a big install had thousands: 1,970 targets made
//! about 7,800 threads and wedged macOS's pthread code into a kernel panic. Past the budget,
//! work runs on the thread that asked for it, as `-j1` runs everything, so the count stays
//! bounded whatever the tree's size. BEAD_MAX_THREADS sets the budget (default 256).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread::{Scope, ScopedJoinHandle};

static LIVE: AtomicUsize = AtomicUsize::new(0);
/// the most at once, for the regression check (BEAD_STATS)
pub static PEAK: AtomicUsize = AtomicUsize::new(0);
/// how many times a thread was asked for past the budget (and the work ran inline or not at all)
pub static REFUSED: AtomicUsize = AtomicUsize::new(0);

/// An inline dependency recurses on its caller's stack: give spawned threads the main
/// thread's 8MB rather than Rust's 2MB
const STACK: usize = 8 << 20;

pub fn budget() -> usize {
    static B: OnceLock<usize> = OnceLock::new();
    *B.get_or_init(|| std::env::var("BEAD_MAX_THREADS").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(256))
}

/// A held place in the budget; dropping it gives it back
pub struct Slot(());

impl Drop for Slot {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A place for one more thread, if the budget has one; `what` names the asker in the
/// BEAD_TRACE line a refusal prints
pub fn slot(what: &str) -> Option<Slot> {
    let n = LIVE.fetch_add(1, Ordering::SeqCst) + 1;
    if n > budget() {
        LIVE.fetch_sub(1, Ordering::SeqCst);
        REFUSED.fetch_add(1, Ordering::Relaxed);
        crate::trace::mark(|| format!("thread budget full ({}): {what} runs without a thread", budget()));
        return None;
    }
    PEAK.fetch_max(n, Ordering::Relaxed);
    Some(Slot(()))
}

/// Spawn `f` in the scope when the budget allows; None when it doesn't (run it yourself)
pub fn spawn<'scope, 'env, T: Send + 'scope>(s: &'scope Scope<'scope, 'env>, what: &str, f: impl FnOnce() -> T + Send + 'scope) -> Option<ScopedJoinHandle<'scope, T>> {
    let slot = slot(what)?;
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn_scoped(s, move || {
            let _slot = slot;
            f()
        })
        .ok()
}

/// `f` over `items` in parallel, as far as the budget allows, the rest on this thread; the
/// results in `items`' order. A panicked thread's result is `failed`. An item `waits` says
/// only waits (on work another thread is already doing) gets no thread: this thread waits for
/// it, after the items it had to run itself, as joining a thread for it would.
pub fn par_map<T: Sync, R: Send>(items: &[T], what: &str, waits: impl Fn(&T) -> bool, failed: impl Fn() -> R, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let f = &f;
    std::thread::scope(|s| {
        // asked as each item comes, so it sees what the threads started before it have taken
        let (waiting, handles): (Vec<bool>, Vec<Option<ScopedJoinHandle<R>>>) = items.iter().map(|it| if waits(it) { (true, None) } else { (false, spawn(s, what, move || f(it))) }).unzip();
        // the ones without a thread run here while the others run there; the waits last
        let mut inline: Vec<Option<R>> = items.iter().zip(&handles).zip(&waiting).map(|((it, h), w)| (h.is_none() && !w).then(|| f(it))).collect();
        for ((it, w), r) in items.iter().zip(&waiting).zip(inline.iter_mut()) {
            if *w {
                *r = Some(f(it));
            }
        }
        handles
            .into_iter()
            .zip(inline.iter_mut())
            .map(|(h, r)| match h {
                Some(h) => h.join().unwrap_or_else(|_| failed()),
                None => r.take().unwrap_or_else(&failed),
            })
            .collect()
    })
}

/// The BEAD_TRACE line at the end of a run: the most threads held at once, and the refusals
pub fn trace_summary() {
    crate::trace::mark(|| format!("threads: peak {} of {}, {} refused", PEAK.load(Ordering::Relaxed), budget(), REFUSED.load(Ordering::Relaxed)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded() {
        // 2,000 items that each fan out 4 more: never more threads than the budget
        let items: Vec<usize> = (0..2000).collect();
        let out = par_map(&items, "outer", |_| false, || 0, |i| {
            let inner: Vec<usize> = (0..4).collect();
            par_map(&inner, "inner", |i| i % 2 == 1, || 0, |j| {
                std::thread::sleep(std::time::Duration::from_micros(200));
                i * 4 + j
            })
            .iter()
            .sum::<usize>()
        });
        assert_eq!(out.len(), 2000);
        assert_eq!(out[1], 4 + 5 + 6 + 7);
        assert!(PEAK.load(Ordering::Relaxed) <= budget(), "peak {} > {}", PEAK.load(Ordering::Relaxed), budget());
        assert_eq!(LIVE.load(Ordering::SeqCst), 0);
    }
}
