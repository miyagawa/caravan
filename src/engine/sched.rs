//! The engine's scheduler: a dist's install is a task, a chain of steps that each
//! run to the next point where the task has to wait, and a fixed pool of worker threads
//! runs the steps that are ready. A task that waits (for the dists it depends on, for a
//! build slot, for another process's build lock) holds no thread: it's parked here with the
//! step to go on with, so the thread count doesn't grow with the tree.
//!
//! Three kinds of step:
//!   - a configure or build step runs its commands holding one of the `-j` build slots.
//!     The slots go by level, then by rank (the estimated chain of work waiting on the
//!     step), then to the step that asked first (`Engine::cpu_priority`);
//!   - a task's first step looks the module up, downloads and unpacks it: at most
//!     `IO_STEPS` of those run at once;
//!   - anything else (what follows a wait, or a build slot's step) is bookkeeping that runs
//!     at once on any free worker.

use super::*;
use std::collections::VecDeque;

/// A task's next step
pub(super) type Cont = fn(&Engine, Box<Work>) -> Next;

/// What a step ends with: how its task goes on
pub(super) enum Next {
    /// the task is done
    Done(Box<Work>, DepOutcome),
    /// go on once these tasks are done
    Wait(Box<Work>, Vec<TaskId>, Cont),
    /// go on holding a build slot
    Cpu(Box<Work>, StepKind, Cont),
    /// go on at once (after a step that held a build slot, without it)
    Go(Box<Work>, Cont),
    /// go on after a while (polling another process's build lock)
    Later(Box<Work>, Duration, Cont),
}

/// First steps (lookup, download, unpack) running at once
const IO_STEPS: usize = 16;

/// How often a task waiting for another process's build lock looks again
pub(super) const LOCK_POLL: Duration = Duration::from_millis(20);

struct CpuItem {
    level: usize,
    rank: u64,
    arrival: u64,
    kind: StepKind,
    work: Box<Work>,
    cont: Cont,
}

#[derive(Default)]
struct Queues {
    /// steps to run at once
    now: VecDeque<(Box<Work>, Cont)>,
    /// tasks' first steps
    io: VecDeque<(Box<Work>, Cont)>,
    /// steps waiting for a build slot
    cpu: Vec<CpuItem>,
    later: Vec<(Instant, Box<Work>, Cont)>,
    cpu_free: usize,
    io_running: usize,
    arrivals: u64,
    /// tasks started and not done
    live: usize,
    stop: bool,
    /// a worker panicked between steps, and its task couldn't be failed for it (it was done
    /// already, or failing it panicked): what it said. The count of live tasks may never
    /// reach zero, so `drain` ends here
    broken: Option<String>,
    /// waiting task -> how many of the tasks it waits for are left, and its next step
    parked: HashMap<TaskId, (usize, Box<Work>, Cont)>,
    /// task -> the tasks waiting for it
    wakers: HashMap<TaskId, Vec<TaskId>>,
    /// worker threads busy, and the most at once (BEAD_TRACE)
    busy: usize,
    peak: usize,
}

impl Queues {
    /// The step a free build slot goes to
    fn next_cpu(&self) -> Option<usize> {
        (0..self.cpu.len()).max_by_key(|&i| (self.cpu[i].level, self.cpu[i].rank, std::cmp::Reverse(self.cpu[i].arrival)))
    }
}

#[derive(Default)]
pub(super) struct Sched {
    q: Mutex<Queues>,
    cv: Condvar,
}

enum Run {
    Plain(Box<Work>, Cont),
    Io(Box<Work>, Cont),
    Cpu(CpuItem),
}

/// Build slots `make -jN` holds on top of its step's own; given back when dropped
pub(super) struct Extra<'a>(&'a Sched, pub usize);

impl Drop for Extra<'_> {
    fn drop(&mut self) {
        if self.1 > 0 {
            self.0.lock().cpu_free += self.1;
            self.0.cv.notify_all();
        }
    }
}

impl Sched {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queues> {
        self.q.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A new task, starting with `cont`
    pub(super) fn spawn(&self, work: Box<Work>, cont: Cont) {
        let mut q = self.lock();
        q.live += 1;
        q.io.push_back((work, cont));
        drop(q);
        self.cv.notify_all();
    }

    /// Park `work` until the `pending` tasks are done. Called with the engine's state
    /// locked, as `wake` is, so a task that finishes meanwhile isn't missed.
    fn park(&self, work: Box<Work>, pending: &[TaskId], cont: Cont) {
        let mut q = self.lock();
        for p in pending {
            q.wakers.entry(*p).or_default().push(work.id);
        }
        q.parked.insert(work.id, (pending.len(), work, cont));
    }

    /// Task `id` is done: the tasks that waited only for it go on
    pub(super) fn wake(&self, id: TaskId) {
        let mut q = self.lock();
        for waiter in q.wakers.remove(&id).unwrap_or_default() {
            let Some(p) = q.parked.get_mut(&waiter) else { continue };
            p.0 -= 1;
            if p.0 == 0
                && let Some((_, work, cont)) = q.parked.remove(&waiter)
            {
                q.now.push_back((work, cont));
            }
        }
        drop(q);
        self.cv.notify_all();
    }

    /// Up to `max` build slots that are free right now, for a running step's `make -jN`
    /// (none while a step waits above the lowest level: a waiting step goes before extra
    /// -j for one that runs)
    pub(super) fn try_extra(&self, max: usize) -> Extra<'_> {
        let mut q = self.lock();
        let n = if q.cpu.iter().any(|c| c.level > 0) { 0 } else { q.cpu_free.min(max) };
        q.cpu_free -= n;
        Extra(self, n)
    }

    /// Wait until every task is done, or a worker panicked between steps: then what it said
    fn drain(&self) -> Option<String> {
        let mut q = self.lock();
        while q.live > 0 && q.broken.is_none() {
            q = self.cv.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        q.broken.take()
    }
}

/// Tells the workers to stop once they have nothing to run, when dropped
struct StopWorkers<'a>(&'a Sched);

impl Drop for StopWorkers<'_> {
    fn drop(&mut self) {
        self.0.lock().stop = true;
        self.0.cv.notify_all();
    }
}

impl Engine {
    /// Run `run` with the worker pool up: `jobs` build slots, and threads enough for them,
    /// the first steps and the bookkeeping between. Returns when `run` has, and every task
    /// it started (and theirs) is done.
    pub(super) fn with_workers<'s, 'e, T>(&'s self, s: &'s std::thread::Scope<'s, 'e>, run: impl FnOnce() -> T) -> T {
        {
            let mut q = self.sched.lock();
            q.cpu_free = self.opts.jobs.max(1);
            q.stop = false;
        }
        let workers = self.opts.jobs.max(1) * 2 + IO_STEPS;
        for i in 0..workers {
            // a step's frames are large (a dist's whole configure or build): the main thread's 8MB
            let spawned = std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, move || self.worker());
            // fewer workers still finish the run; none can't
            if i == 0 {
                spawned.expect("can't start a worker thread");
            }
        }
        // the workers stop when this returns, and when `run` panics: the scope waits for
        // them either way
        let _stop = StopWorkers(&self.sched);
        let out = run();
        if let Some(said) = self.sched.drain() {
            panic!("bead panicked between a task's steps ({said}). This is a bug in bead.");
        }
        crate::trace::mark(|| format!("workers: peak {} of {workers} busy", self.sched.lock().peak));
        out
    }

    fn worker(&self) {
        loop {
            let run = {
                let mut q = self.sched.lock();
                loop {
                    if let Some((w, c)) = q.now.pop_front() {
                        break Run::Plain(w, c);
                    }
                    let now = Instant::now();
                    if let Some(i) = q.later.iter().position(|l| l.0 <= now) {
                        let (_, w, c) = q.later.swap_remove(i);
                        break Run::Plain(w, c);
                    }
                    if q.cpu_free > 0
                        && let Some(i) = q.next_cpu()
                    {
                        q.cpu_free -= 1;
                        break Run::Cpu(q.cpu.swap_remove(i));
                    }
                    if q.io_running < IO_STEPS
                        && let Some((w, c)) = q.io.pop_front()
                    {
                        q.io_running += 1;
                        break Run::Io(w, c);
                    }
                    if q.stop {
                        return;
                    }
                    q = match q.later.iter().map(|l| l.0).min() {
                        Some(t) => self.sched.cv.wait_timeout(q, t.saturating_duration_since(now)).unwrap_or_else(std::sync::PoisonError::into_inner).0,
                        None => self.sched.cv.wait(q).unwrap_or_else(std::sync::PoisonError::into_inner),
                    };
                }
            };
            {
                let mut q = self.sched.lock();
                q.busy += 1;
                q.peak = q.peak.max(q.busy);
            }
            // a step's own panic fails its task (run_step_of). One in the bookkeeping around
            // it would lose the task, and the run would wait for it for good: the task is
            // failed here, as for a step's
            let (id, module) = match &run {
                Run::Plain(w, _) | Run::Io(w, _) => (w.id, w.module.clone()),
                Run::Cpu(item) => (item.work.id, item.work.module.clone()),
            };
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match run {
                Run::Plain(w, c) => self.run_chain(w, c),
                Run::Io(w, c) => {
                    self.run_chain(w, c);
                    self.sched.lock().io_running -= 1;
                }
                Run::Cpu(item) => {
                    let (id, kind) = (item.work.id, item.kind);
                    let started = Instant::now();
                    let next = self.run_step_of(item.work, item.cont);
                    self.step_done(Some(id), kind, started.elapsed().as_millis() as u64);
                    self.sched.lock().cpu_free += 1;
                    self.sched.cv.notify_all();
                    if let Some(next) = next {
                        self.dispatch(next);
                    }
                }
            }));
            if let Err(p) = ran {
                let said = panic_message(&*p).to_string();
                let lost = !self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).done.contains_key(&id);
                let failed = lost
                    && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        Job::new(&self.log).fail(&format!("Installing {module} failed: bead panicked between its steps ({said}). This is a bug in bead."), true);
                        self.task_done(id, DepOutcome::Failed);
                    }))
                    .is_ok();
                // its outcome was recorded, or can't be: the count of tasks may be off
                if !failed {
                    self.sched.lock().broken.get_or_insert(said);
                }
            }
            let mut q = self.sched.lock();
            q.busy -= 1;
            drop(q);
            self.sched.cv.notify_all();
        }
    }

    /// Run a task's step and the ones that follow at once
    fn run_chain(&self, work: Box<Work>, cont: Cont) {
        if let Some(next) = self.run_step_of(work, cont) {
            self.dispatch(next);
        }
    }

    /// One step, as its task: None when it panicked (the task then failed: a bug that
    /// panics fails its module, not the run, and the tasks waiting for it go on)
    fn run_step_of(&self, mut work: Box<Work>, cont: Cont) -> Option<Next> {
        let (id, module) = (work.id, work.module.clone());
        let _scope = TaskScope::enter(Some(id), work.urgent);
        // its output and events go into its dist's own log, once it has one
        let _log = crate::log::DistScope::enter(work.job.dist_log.as_ref());
        // the failed step's output a later step reports was kept on the thread that ran it
        let _ = runner::take_last_failure();
        if let Some(f) = work.last_failure.take() {
            runner::set_last_failure(f);
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cont(self, work))) {
            Ok(mut next) => {
                next.work_mut().last_failure = runner::take_last_failure();
                Some(next)
            }
            Err(p) => {
                Job::new(&self.log).fail(&format!("Installing {module} failed: bead panicked ({}). This is a bug in bead.", panic_message(&*p)), true);
                self.task_done(id, DepOutcome::Failed);
                None
            }
        }
    }

    fn task_done(&self, id: TaskId, outcome: DepOutcome) {
        self.finish(id, outcome);
        self.sched.lock().live -= 1;
        self.sched.cv.notify_all();
    }

    /// Act on what a step ended with, running what can go on at once on this thread
    fn dispatch(&self, mut next: Next) {
        loop {
            next = match next {
                Next::Done(work, outcome) => {
                    // a test hook: a bug between a task's steps (tests/bead/t/task_panic.t)
                    if std::env::var_os("BEAD_TEST_PANIC_DONE").is_some_and(|m| m.to_str() == Some(work.module.as_str())) {
                        panic!("BEAD_TEST_PANIC_DONE {}", work.module);
                    }
                    let id = work.id;
                    // a source checked after its build that didn't get one
                    self.named_unbuilt(&work);
                    // its build lock goes before its waiters do
                    drop(work);
                    self.task_done(id, outcome);
                    return;
                }
                Next::Wait(work, mut ids, cont) => {
                    ids.sort_unstable();
                    ids.dedup();
                    let st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    ids.retain(|i| !st.done.contains_key(i));
                    if !ids.is_empty() {
                        self.sched.park(work, &ids, cont);
                        return;
                    }
                    drop(st);
                    match self.run_step_of(work, cont) {
                        Some(n) => n,
                        None => return,
                    }
                }
                Next::Go(work, cont) => match self.run_step_of(work, cont) {
                    Some(n) => n,
                    None => return,
                },
                Next::Cpu(work, kind, cont) => {
                    let dir = work.dir.clone().unwrap_or_default();
                    let (level, rank) = self.cpu_priority(work.id, work.urgent, &dir, kind);
                    crate::trace::mark(|| format!("wait {} chain={rank}ms", trace_name(&dir)));
                    let mut q = self.sched.lock();
                    q.arrivals += 1;
                    let arrival = q.arrivals;
                    q.cpu.push(CpuItem { level, rank, arrival, kind, work, cont });
                    drop(q);
                    self.sched.cv.notify_all();
                    return;
                }
                Next::Later(work, after, cont) => {
                    self.sched.lock().later.push((Instant::now() + after, work, cont));
                    self.sched.cv.notify_all();
                    return;
                }
            };
        }
    }
}

impl Next {
    fn work_mut(&mut self) -> &mut Work {
        match self {
            Next::Done(w, _) | Next::Wait(w, _, _) | Next::Cpu(w, _, _) | Next::Go(w, _) | Next::Later(w, _, _) => w,
        }
    }
}

/// A task: one requirement being installed, with everything its steps carry from one to
/// the next
pub(super) struct Work {
    pub job: Job,
    pub id: TaskId,
    pub parent: Option<TaskId>,
    /// what was asked for: a module, or a path, URL or git repository
    pub module: String,
    pub depth: usize,
    pub version: Option<String>,
    pub dep: Option<Dep>,
    /// some dist needs it before it can configure: its steps take build slots first
    pub urgent: bool,
    /// the output of its last failed command, for the step that reports it
    last_failure: Option<String>,
    /// the dependencies it's waiting for, and whether they all installed
    pub wait: Option<DepWait>,
    pub deps_ok: bool,
    /// the module it's installed as instead (a dist the cpanfile takes from elsewhere)
    pub redirect: Option<DepReq>,
    /// the task that's building its dist
    pub waiting_on: Option<TaskId>,
    /// the release picked for it; a few are tried when one needs a newer perl
    pub dist: Option<Dist>,
    pub use_ceiling: bool,
    pub tries: usize,
    pub working: bool,
    pub lock_announced: bool,
    /// the unpacked dist
    pub dir: Option<PathBuf>,
    /// its build in the artifact repository, when there's one already
    pub prebuilt: Option<PathBuf>,
    /// where this dist's install came in the run's installs (`store::install_seq`), for
    /// `store::note_installed`
    pub install_seq: u64,
    pub build: Option<Box<Build>>,
    /// a source that may make modules in its build (a `.pm.PL`, no lib/), with what it has
    /// before: the build's output is checked for a module named for it (`Engine::named_check`),
    /// else what it had when the task ends without one
    /// (the release as it was then, which names the source to the other names)
    pub provides_after: Option<Box<(Vec<String>, Dist)>>,
}

impl Work {
    pub(super) fn new(job: Job, id: TaskId, parent: Option<TaskId>, req: &DepReq, depth: usize, urgent: bool) -> Work {
        Work {
            job,
            id,
            parent,
            module: req.module.clone(),
            depth,
            version: req.version.clone(),
            dep: req.dep.clone(),
            urgent,
            last_failure: None,
            wait: None,
            deps_ok: true,
            redirect: None,
            waiting_on: None,
            dist: None,
            use_ceiling: false,
            tries: 0,
            working: false,
            lock_announced: false,
            dir: None,
            prebuilt: None,
            install_seq: 0,
            build: None,
            provides_after: None,
        }
    }
}

/// A dist's build, from its configure requirements to its artifact
pub(super) struct Build {
    pub meta: Meta,
    pub has_meta: bool,
    pub has_skeleton: bool,
    pub static_install: bool,
    pub skip_configure: bool,
    pub config_deps: Vec<Dep>,
    /// the dist's name for the configure step's messages
    pub target: String,
    pub state: ConfigureState,
    pub provides: Option<BTreeMap<String, crate::pmfile::Provided>>,
    pub meta_name: String,
    pub meta_version: String,
    pub distname: String,
    /// the runtime requirements that install alongside the build (split-deps)
    pub later_deps: Vec<Dep>,
    pub later: Option<DepWait>,
    /// how the build went; None when there was nothing to build it with
    pub built: Option<bool>,
}

/// One requirement a task (or the run, for a target) asked for, and how far it got
pub(super) struct DepReq {
    pub module: String,
    pub version: Option<String>,
    pub dep: Option<Dep>,
    pub(super) state: ReqState,
}

pub(super) enum ReqState {
    /// not asked yet. `waited`: it was, and waited for the task that had the module, while
    /// this requirement narrowed what's wanted of it; so it's looked at again
    New { waited: bool },
    /// waiting for the task that installs it; `recheck`: then look again, as above
    Waiting { other: TaskId, recheck: bool },
    Ready(DepOutcome),
}

impl DepReq {
    pub(super) fn new(module: &str, version: Option<&str>, dep: Option<&Dep>) -> DepReq {
        DepReq { module: module.to_string(), version: version.map(String::from), dep: dep.cloned(), state: ReqState::New { waited: false } }
    }

    pub(super) fn outcome(&self) -> DepOutcome {
        match &self.state {
            ReqState::Ready(o) => o.clone(),
            _ => DepOutcome::Failed,
        }
    }
}

/// The dependencies a task is installing before it goes on
pub(super) struct DepWait {
    /// as the dist declares them
    pub deps: Vec<Dep>,
    /// the ones to install
    pub reqs: Vec<DepReq>,
    pub fail: Vec<String>,
    /// one after another (`-j1`, as cpanm installs)
    pub sequential: bool,
    pub urgent: bool,
    /// the task's build lock, let go while it waits and taken again after
    pub held: Option<(PathBuf, String)>,
    pub announced: bool,
    /// let go of the build lock when these aren't done yet (they install alongside the
    /// build: the first import wins)
    pub unlock: bool,
    /// where the messages go and the builds are collected, when not the task's own job
    pub job: Option<Job>,
    /// the dist they're for, as the bailout names it
    pub target: String,
    pub then: Cont,
}
