//! Which build runs next: how long each is expected to take, and what waits on it.

use super::*;

/// ms, before this run has timed one: Makefile.PL, a pure-Perl make, an XS one
const STEP_MS_PRIOR: [u64; 3] = [250, 300, 1000];

/// Measured on an Apple M4 building one at a time: DBD-SQLite's 10 MB of sqlite3.c takes 10 s
const C_MS_PER_KB: u64 = 1;

/// At C_MS_PER_KB that is 3 MB of sources, the figure reference::DISABLE and DESIGN.md give
const LONG_BUILD_MS: u64 = 3000;

#[derive(Clone, Copy, Default)]
pub(super) struct BuildNode {
    pub(super) xs: bool,
    /// 0 with long-first off, so no build is long then and efficiency-cores does nothing either
    pub(super) c_kb: u64,
    pub(super) configured: bool,
    pub(super) built: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum StepKind {
    Configure,
    Build,
}

pub(super) struct LongBuild<'a>(&'a AtomicUsize);

impl<'a> LongBuild<'a> {
    pub(super) fn start(n: &'a AtomicUsize) -> Self {
        n.fetch_add(1, Ordering::SeqCst);
        IN_LONG_BUILD.set(true);
        LongBuild(n)
    }
}

impl Drop for LongBuild<'_> {
    fn drop(&mut self) {
        IN_LONG_BUILD.set(false);
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(super) fn c_source_kb(dir: &Path) -> u64 {
    pub(super) fn walk(d: &Path, depth: usize) -> u64 {
        let Ok(rd) = std::fs::read_dir(d) else { return 0 };
        rd.flatten()
            .map(|e| match e.file_type() {
                Ok(t) if t.is_dir() && depth > 0 && !matches!(e.file_name().to_str(), Some("blib" | "t" | ".git")) => walk(&e.path(), depth - 1),
                Ok(t) if t.is_file() && e.path().extension().is_some_and(|x| ["c", "xs", "cc", "cpp"].iter().any(|c| x == *c)) => e.metadata().map_or(0, |m| m.len()),
                _ => 0,
            })
            .sum()
    }
    walk(dir, 6) / 1024
}

/// An .xs or .c file at its top or in xs/ or src/, where Moose, Net-SSLeay and the ::XS dists keep
/// theirs
pub(super) fn compiles_c(dir: &Path) -> bool {
    ["", "xs", "src"].iter().any(|sub| {
        std::fs::read_dir(dir.join(sub)).is_ok_and(|rd| rd.flatten().any(|e| e.path().extension().is_some_and(|x| x == "xs" || x == "c")))
    })
}

/// `compiles_c`, or its Makefile lists object files or subdirectories (which may build XS of their
/// own), or it has a .xs under lib/ (Module::Build's place for them)
pub(super) fn build_may_compile(dir: &Path) -> bool {
    fn xs_under(dir: &Path, depth: usize) -> bool {
        std::fs::read_dir(dir).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                let p = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    depth > 0 && xs_under(&p, depth - 1)
                } else {
                    p.extension().is_some_and(|x| x == "xs")
                }
            })
        })
    }
    let makefile_lists = || {
        std::fs::read_to_string(dir.join("Makefile")).is_ok_and(|m| {
            m.lines().any(|l| ["O_FILES", "XS_FILES", "C_FILES", "DIR"].iter().any(|k| l.strip_prefix(k).and_then(|r| r.trim_start().strip_prefix('=')).is_some_and(|v| !v.trim().is_empty())))
        })
    };
    compiles_c(dir) || makefile_lists() || xs_under(&dir.join("lib"), 6)
}

impl State {
    /// This run's mean for its kind, the prior counted as one sample
    pub(super) fn step_ms(&self, kind: usize) -> u64 {
        let (sum, n) = self.step_ms[kind];
        (STEP_MS_PRIOR[kind] + sum) / (1 + n)
    }

    /// By its C sources' size alone, not the run's mean, which one slow build would raise for all
    pub(super) fn long_build(&self, task: TaskId) -> bool {
        self.builds.get(&task).is_some_and(|b| b.xs && b.c_kb * C_MS_PER_KB >= LONG_BUILD_MS)
    }

    pub(super) fn build_ms(&self, b: &BuildNode) -> u64 {
        let mean = self.step_ms(if b.xs { 2 } else { 1 });
        if b.xs { mean.max(b.c_kb * C_MS_PER_KB) } else { mean }
    }

    /// 0 for a task that only waits for another (a second module of a dist, a pinned source)
    pub(super) fn remaining_ms(&self, task: TaskId) -> u64 {
        let Some(b) = self.builds.get(&task) else { return 0 };
        let configure = if b.configured { 0 } else { self.step_ms(0) };
        let build = if b.built { 0 } else { self.build_ms(b) };
        configure + build
    }

    /// The estimated time from the step's start to the end of the longest chain of unfinished tasks
    /// waiting on it, so a step deep under a long chain goes first
    pub(super) fn chain_ms(&self, task: TaskId, own_ms: u64) -> u64 {
        let mut waiters: HashMap<TaskId, Vec<TaskId>> = HashMap::new();
        for (&w, on) in &self.waits {
            if !self.done.contains_key(&w) {
                for &t in on {
                    waiters.entry(t).or_default().push(w);
                }
            }
        }
        fn up(st: &State, waiters: &HashMap<TaskId, Vec<TaskId>>, t: TaskId, memo: &mut HashMap<TaskId, u64>) -> u64 {
            if let Some(&m) = memo.get(&t) {
                return m;
            }
            // 0 while it's being visited: the waits graph has no cycles, but a cycle costs nothing
            memo.insert(t, 0);
            let above = waiters.get(&t).map_or(0, |ws| ws.iter().map(|&w| up(st, waiters, w, memo)).max().unwrap_or(0));
            let m = st.remaining_ms(t) + above;
            memo.insert(t, m);
            m
        }
        let mut memo = HashMap::new();
        memo.insert(task, 0);
        own_ms + waiters.get(&task).map_or(0, |ws| ws.iter().map(|&w| up(self, &waiters, w, &mut memo)).max().unwrap_or(0))
    }
}

impl Engine {
    pub(super) fn is_urgent(&self) -> bool {
        !self.opts.settings.disabled("config-first") && (URGENT.get() || CUR_TASK.get().is_some_and(|t| self.urgent.lock().unwrap().contains(&t)))
    }

    pub(super) fn cpu_priority(&self, id: TaskId, urgent: bool, dir: &Path, step: StepKind) -> (usize, u64) {
        let (rank, long) = {
            let st = crate::sync::lock(&self.state);
            let rank = if self.opts.settings.disabled("chain-first") {
                0
            } else {
                let own = match (step, st.builds.get(&id)) {
                    (_, None) => 0,
                    (StepKind::Configure, _) => st.remaining_ms(id),
                    (StepKind::Build, Some(b)) => st.build_ms(b),
                };
                st.chain_ms(id, own)
            };
            (rank, step == StepKind::Build && st.long_build(id))
        };
        let urgent = !self.opts.settings.disabled("config-first") && (urgent || crate::sync::lock(&self.urgent).contains(&id));
        (self.slot_level(urgent, long, dir, step), rank)
    }

    /// First what some dist needs before it can configure; then configure steps, which find the rest of
    /// the tree, and long C builds; then builds that compile C, the longest steps; then the rest
    fn slot_level(&self, urgent: bool, long: bool, dir: &Path, step: StepKind) -> usize {
        if urgent {
            return crate::sync::LEVELS - 1;
        }
        match step {
            StepKind::Configure if !self.opts.settings.disabled("discover-first") => 2,
            // level 2 whether or not discover-first is on
            StepKind::Build if long => 2,
            StepKind::Build if !self.opts.settings.disabled("xs-first") && compiles_c(dir) => 1,
            _ => 0,
        }
    }

    pub(super) fn step_done(&self, task: Option<TaskId>, step: StepKind, ms: u64) {
        let Some(task) = task else { return };
        let mut st = crate::sync::lock(&self.state);
        let Some(b) = st.builds.get_mut(&task) else { return };
        let kind = match step {
            StepKind::Configure => {
                b.configured = true;
                0
            }
            StepKind::Build => {
                b.built = true;
                if b.xs { 2 } else { 1 }
            }
        };
        let t = &mut st.step_ms[kind];
        t.0 += ms;
        t.1 += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_estimate_from_c_sources() {
        let st = State::default();
        let xs_mean = st.step_ms(2);
        assert_eq!(st.build_ms(&BuildNode { xs: true, c_kb: 10, ..Default::default() }), xs_mean);
        assert_eq!(st.build_ms(&BuildNode { xs: true, c_kb: 10_000, ..Default::default() }), 10_000 * C_MS_PER_KB);
        assert_eq!(st.build_ms(&BuildNode { xs: false, c_kb: 10_000, ..Default::default() }), st.step_ms(1));
        let mut st = State::default();
        st.builds.insert(1, BuildNode { xs: true, c_kb: 10_000, ..Default::default() });
        assert_eq!(st.remaining_ms(1), st.step_ms(0) + 10_000 * C_MS_PER_KB, "an unconfigured dist: configure, then its long build");
    }

    #[test]
    fn long_build_by_size() {
        let mut st = State::default();
        let kb = LONG_BUILD_MS / C_MS_PER_KB;
        st.builds.insert(1, BuildNode { xs: true, c_kb: kb, ..Default::default() });
        st.builds.insert(2, BuildNode { xs: true, c_kb: kb - 1, ..Default::default() });
        st.builds.insert(3, BuildNode { xs: false, c_kb: kb * 10, ..Default::default() });
        st.step_ms[2] = (20_000, 1);
        assert!(st.long_build(1));
        assert!(!st.long_build(2), "just under the threshold, though the mean is above it");
        assert!(!st.long_build(3), "not a C build");
        assert!(!st.long_build(4), "no such task");
    }

    #[test]
    fn long_build_guard() {
        let n = AtomicUsize::new(0);
        let g = LongBuild::start(&n);
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(IN_LONG_BUILD.get());
        drop(g);
        assert_eq!(n.load(Ordering::SeqCst), 0);
        assert!(!IN_LONG_BUILD.get());
    }

    #[test]
    fn c_source_kb_counts_sources() {
        let dir = crate::testutil::TempDir::new("c-kb");
        let d = &*dir;
        for (path, kb) in [("Foo.xs", 2), ("sqlite3.c", 40), ("src/lib/a.cpp", 3), ("src/b.cc", 1), ("sqlite3.h", 50), ("blib/arch/x.c", 50), ("t/fixture.c", 50), (".git/x.c", 50), ("lib/Foo.pm", 50)] {
            let f = d.join(path);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, vec![b'x'; kb * 1024]).unwrap();
        }
        assert_eq!(c_source_kb(d), 46);
        assert_eq!(c_source_kb(&d.join("missing")), 0);
    }

    #[test]
    fn which_builds_may_compile() {
        let d = crate::testutil::TempDir::new("may-compile");
        std::fs::create_dir_all(d.join("lib/Foo")).unwrap();
        std::fs::write(d.join("lib/Foo/Bar.pm"), "").unwrap();
        std::fs::write(d.join("Makefile"), "DIRFILESEP = /\nC_FILES = \nO_FILES = \nXS_FILES = \nDIR = \n").unwrap();
        assert!(!build_may_compile(&d));
        std::fs::write(d.join("Makefile"), "C_FILES = \nDIR = Sub\n").unwrap();
        assert!(build_may_compile(&d));
        std::fs::write(d.join("Makefile"), "O_FILES  = Foo.o\n").unwrap();
        assert!(build_may_compile(&d));
        std::fs::remove_file(d.join("Makefile")).unwrap();
        assert!(!build_may_compile(&d));
        std::fs::write(d.join("lib/Foo/Bar.xs"), "").unwrap();
        assert!(build_may_compile(&d));
    }
}
