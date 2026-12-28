//! CARAVAN_TRACE=1: print elapsed milliseconds at interesting points (startup, perl detection,
//! index loads, ...) to stderr. CARAVAN_STATS=1: print counters at exit. Cheap when off.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

fn enabled(var: &str) -> bool {
    std::env::var_os(var).is_some_and(|v| !v.is_empty() && v != "0")
}

pub fn start() {
    START.get_or_init(Instant::now);
}

/// Milliseconds since caravan started
pub fn elapsed_ms() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

/// Print a trace line when CARAVAN_TRACE is set.
pub fn mark(what: impl FnOnce() -> String) {
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| enabled("CARAVAN_TRACE")) {
        let ms = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
        // a URL's password or token never reaches the terminal (index URLs can carry them)
        eprintln!("[trace {ms:8.1}ms] {}", crate::log::redact_uri(&what()));
    }
}

pub struct Counter(pub &'static str, AtomicU64);

impl Counter {
    pub const fn new(name: &'static str) -> Counter {
        Counter(name, AtomicU64::new(0))
    }
    pub fn add(&self, n: u64) {
        self.1.fetch_add(n, Ordering::Relaxed);
    }
    pub fn get(&self) -> u64 {
        self.1.load(Ordering::Relaxed)
    }
}

pub static PERL_SPAWNS: Counter = Counter::new("perl probes (detection, module helper)");
pub static HELPER_QUERIES: Counter = Counter::new("installed-module checks");
pub static INDEX_LOADS: Counter = Counter::new("02packages loads");
pub static HTTP_REQUESTS: Counter = Counter::new("HTTP requests");
pub static CONFIGURES: Counter = Counter::new("configure runs");
pub static BUILDS: Counter = Counter::new("make/Build runs");
pub static INSTALLS: Counter = Counter::new("make/Build install runs");

/// Print counters when CARAVAN_STATS is set.
pub fn report() {
    if !enabled("CARAVAN_STATS") {
        return;
    }
    let ms = START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    eprintln!("--- caravan stats ({ms:.0}ms)");
    for c in [&PERL_SPAWNS, &HELPER_QUERIES, &INDEX_LOADS, &HTTP_REQUESTS, &CONFIGURES, &BUILDS, &INSTALLS] {
        eprintln!("{:>8}  {}", c.get(), c.0);
    }
}
