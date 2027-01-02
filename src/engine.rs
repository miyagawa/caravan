//! The builder: what cpanm's (Menlo::CLI::Compat) install logic does for one distribution
//! (resolve -> fetch -> configure deps -> configure -> deps -> build -> test), with the
//! dependencies of a distribution built in parallel.
//!
//! Each distribution is a task on the scheduler's worker pool (`sched`). Dependencies of
//! one distribution are started at the same time; a request for a module or distribution
//! already in progress waits for it, unless that would wait on itself (a dependency
//! cycle), in which case it is skipped as cpanm does ("Already tried"). CPU-heavy steps
//! (configure, build, test) take build slots (`--jobs`).
//!
//! Nothing is installed here. A build sees its dependencies' blib directories, and is
//! published to the artifact repository (`save_meta`). The caller installs from there: a
//! project by its resolver's graph, `caravan lib install` by the run's (`Engine::graph`).

use crate::cpanfile::CpanFile;
use crate::dist::{Dist, Source};
use crate::http::Http;
use crate::index::PackagesIndex;
use crate::event::{Done, Event, Step};
use crate::log::{mask_uri_passwords, Job, Logger};
use crate::meta::{Meta, Prereqs};
use crate::options::{Cmd, Options};
use crate::perl::{CoreCount, ModuleChecker, Perl};
use crate::requirements::{Requirement, Requirements};
use crate::runner::{self, Argv, Outcome, Spec};
use crate::sync::Semaphore;
use crate::version::Version;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod fetch;
mod git;
mod lookahead;
mod makemaker;
mod named;
mod plan;
mod sched;
mod steps;
mod workdir;
use fetch::*;
use named::*;
use steps::*;
use workdir::*;
pub(crate) use fetch::{mirror_archive, set_vendor_archives, url_archive_is};
pub(crate) use git::git_ls_remote;
pub(crate) use workdir::new_run_dir;
use sched::{Build, Cont, DepReq, DepWait, Next, ReqState, Work};

#[derive(Clone, Debug)]
pub struct Dep {
    pub module: String,
    pub version: String,
    pub original_version: Option<String>,
    pub typ: String, // requires / recommends / suggests
    /// cpanfile options: where to get it from
    pub dist: Option<String>,
    pub mirror: Option<String>,
    pub url: Option<String>,
    /// cpanfile `git => URL, ref => REF`
    pub git: Option<String>,
    pub git_ref: Option<String>,
    /// the phases that ask for it (`store::phase` bits)
    pub phases: u8,
}

impl Dep {
    fn new(module: &str, version: &str, typ: &str) -> Dep {
        Dep { module: module.into(), version: version.into(), original_version: None, typ: typ.into(), dist: None, mirror: None, url: None, git: None, git_ref: None, phases: 0 }
    }
    fn on(mut self, phase: u8) -> Dep {
        self.phases = phase;
        self
    }
    fn is_requirement(&self) -> bool {
        self.typ == "requires"
    }
    fn requires_version(&self) -> &str {
        self.original_version.as_deref().unwrap_or(&self.version)
    }
    /// Where it says the module comes from
    fn origin(&self) -> Origin<'_> {
        Origin { dist: self.dist.as_deref(), mirror: self.mirror.as_deref(), url: self.url.as_deref(), git: self.git.as_deref(), git_ref: self.git_ref.as_deref() }
    }
    fn merge_with(&mut self, reqs: &mut Requirements) {
        self.original_version = Some(self.version.clone());
        if reqs.try_add(&self.module, &self.version).is_err() {
            // a warning; CPAN::Meta::Check reports the real error later
            crate::event::warn(&format!("Can't merge requirements for {}: '{}' and '{}'", self.module, self.version, reqs.get(&self.module).unwrap_or("0")));
        }
        self.version = reqs.map.get(&self.module).cloned().unwrap_or_else(|| self.version.clone());
    }
}

/// The dependencies of these phases, of each relationship caravan installs (`types`: requires,
/// and recommends or suggests when asked; never conflicts), merged as cpanm's
/// merged_requirements: Err on a requirement two phases can't share, or one that doesn't
/// parse, for the caller to fail the dist with (cpanm croaks).
fn deps_from_prereqs(prereqs: &Prereqs, phases: &[&str], types: &[String]) -> Result<Vec<Dep>, String> {
    let mut deps = vec![];
    for typ in types {
        for (module, ver) in prereqs.merged_requirements(phases, typ, None)?.map {
            let on = phases.iter().filter(|p| prereqs.get(p, typ).is_some_and(|m| m.contains_key(&module))).fold(0, |b, p| b | crate::store::phase::bit(p));
            deps.push(Dep::new(&module, &ver, typ).on(on));
        }
    }
    Ok(deps)
}

type TaskId = usize;

thread_local! {
    /// The task this thread is installing, and whether it was asked for as a configure
    /// dependency (or by one): its steps then take build slots before others.
    static CUR_TASK: std::cell::Cell<Option<TaskId>> = const { std::cell::Cell::new(None) };
    static URGENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// why this thread's last download or clone failed (fetch_module, git_clone)
    static FETCH_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// why this thread's last fetched archive was refused (`refused`)
    static FETCH_REFUSED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Leads a fetch error that is a refusal, not a failed download: the archive arrived but
/// doesn't pass cpanfile.snapshot.sha256
pub const REFUSED: &str = "refused: ";

fn fetch_failed(e: String) {
    FETCH_ERROR.with(|f| *f.borrow_mut() = Some(crate::log::redact_uri(&e)));
}

/// The archive arrived, but the lock turned it down: why (already said to the job), in
/// place of a fetch error
fn refused(why: &str) {
    FETCH_REFUSED.with(|f| *f.borrow_mut() = Some(crate::log::redact_uri(why)));
}

fn take_refusal() -> Option<String> {
    FETCH_REFUSED.with(|f| f.borrow_mut().take())
}

fn take_fetch_error() -> Option<String> {
    FETCH_ERROR.with(|f| f.borrow_mut().take())
}

/// Sets this thread's task and urgency, and puts the old ones back when dropped (a dependency
/// installed inline runs on its parent's thread).
struct TaskScope(Option<TaskId>, bool);

impl TaskScope {
    fn enter(task: Option<TaskId>, urgent: bool) -> TaskScope {
        TaskScope(CUR_TASK.replace(task), URGENT.replace(urgent))
    }
}

impl Drop for TaskScope {
    fn drop(&mut self) {
        CUR_TASK.set(self.0);
        URGENT.set(self.1);
    }
}

use crate::resolve::picker::{Ask, Origin, Pick, Picker};

/// One thing to install: a module (or a path, URL, git repository or PAUSE path, as on
/// cpanm's command line), and what's known about it beforehand
#[derive(Clone, Debug, Default)]
pub struct Target {
    /// the module, or the source as the command line spelled it (what the run's messages
    /// name it by)
    pub spec: String,
    /// the requirement on it, as CPAN::Meta::Requirements reads one
    pub version: Option<String>,
    /// where it comes from, when it isn't a module: the resolver takes it as it is
    pub source: Option<crate::target::Source>,
}

impl Target {
    /// `arg`, read as it was typed (`crate::target`): `spelled` names it in messages
    pub fn typed(spelled: &str, t: crate::target::Target) -> Target {
        match t {
            crate::target::Target::Module { name, version } => Target { spec: name, version, source: None },
            crate::target::Target::Source(s) => Target { spec: spelled.to_string(), version: None, source: Some(s) },
            crate::target::Target::Named { name, source } => Target { spec: name, version: None, source: Some(source) },
        }
    }
}

/// What resolving one requirement came to.
#[derive(Clone, Debug, PartialEq)]
pub enum DepOutcome {
    /// already there (core, installed, up to date), or nothing to build (a dry run's plan)
    Satisfied,
    /// built (or reused) and published to the artifact repository
    Artifact(PathBuf),
    Failed,
}

impl DepOutcome {
    pub fn ok(&self) -> bool {
        !matches!(self, DepOutcome::Failed)
    }
}

/// The result of a run: one outcome per requested target, in order.
pub struct BuildReport {
    pub roots: Vec<(String, DepOutcome)>,
}

impl BuildReport {
    pub fn ok(&self) -> bool {
        self.roots.iter().all(|(_, o)| o.ok())
    }
}

#[derive(Default)]
struct State {
    next_id: TaskId,
    /// module name -> task
    modules: HashMap<String, TaskId>,
    /// distvname -> task
    dists: HashMap<String, TaskId>,
    done: HashMap<TaskId, DepOutcome>,
    /// task -> tasks it is waiting for
    waits: HashMap<TaskId, HashSet<TaskId>>,
    /// global merge (installs into the artifact repository): what's wanted of each module
    /// across the tree, and what each resolved to
    work: crate::resolve::Worklist,
    /// the task building each dist (unpacked so far), and how far it got: what a build
    /// slot's rank adds up
    builds: HashMap<TaskId, BuildNode>,
    /// this run's step times so far, ms: (sum, count) for configure, pure-Perl build, C build
    step_ms: [(u64, u64); 3],
}

/// A dist's build as the slot ranking sees it: whether it compiles C (and how much), and
/// which steps it has left
#[derive(Clone, Copy, Default)]
struct BuildNode {
    xs: bool,
    /// KB of C sources (`c_source_kb`), for a C build's estimate and for `long_build`; 0 with
    /// long-first off, so no build is long then and efficiency-cores does nothing either
    c_kb: u64,
    configured: bool,
    built: bool,
}

/// What a step costs before this run has timed one of its kind, ms (a loaded 18-CPU M5:
/// Makefile.PL ~0.25s, a pure-Perl make ~0.3s, an XS one ~1s and more)
const STEP_MS_PRIOR: [u64; 3] = [250, 300, 1000];

/// A C build's time grows with its C sources: about 1 ms per KB on an Apple M4 building one
/// at a time (the 1,000 dists at the top of the CPAN river), so DBD-SQLite's 10 MB of
/// sqlite3.c takes 10 s where most C builds take a fraction of one
const C_MS_PER_KB: u64 = 1;

/// A build estimated to take this long goes with the configure steps for a slot (long-first).
/// At C_MS_PER_KB that is 3 MB of sources, the figure reference::DISABLE and DESIGN.md give
const LONG_BUILD_MS: u64 = 3000;

impl State {
    /// A step's estimated time, ms: this run's mean for its kind, the prior counted as one sample
    fn step_ms(&self, kind: usize) -> u64 {
        let (sum, n) = self.step_ms[kind];
        (STEP_MS_PRIOR[kind] + sum) / (1 + n)
    }

    /// Whether `task`'s build is a long one (long-first): C sources whose size alone says
    /// LONG_BUILD_MS or more. Not the run's mean, which one slow build would raise for all
    fn long_build(&self, task: TaskId) -> bool {
        self.builds.get(&task).is_some_and(|b| b.xs && b.c_kb * C_MS_PER_KB >= LONG_BUILD_MS)
    }

    /// A build step's estimated time, ms: the mean for its kind, or for a C build with more
    /// sources than usual, what their size says
    fn build_ms(&self, b: &BuildNode) -> u64 {
        let mean = self.step_ms(if b.xs { 2 } else { 1 });
        if b.xs { mean.max(b.c_kb * C_MS_PER_KB) } else { mean }
    }

    /// The estimated time `task` still needs for its own steps; 0 for a task that only waits
    /// for another (a second module of a dist, a pinned source)
    fn remaining_ms(&self, task: TaskId) -> u64 {
        let Some(b) = self.builds.get(&task) else { return 0 };
        let configure = if b.configured { 0 } else { self.step_ms(0) };
        let build = if b.built { 0 } else { self.build_ms(b) };
        configure + build
    }

    /// The rank of a build slot for `task`'s next step: the estimated time from
    /// that step's start to the end of the longest chain of unfinished tasks waiting on it,
    /// each adding the steps it has left. A step deep under a long chain (a dist under
    /// several that still configure and build, or under an XS build) goes first.
    fn chain_ms(&self, task: TaskId, own_ms: u64) -> u64 {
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

    fn new_task(&mut self) -> TaskId {
        self.next_id += 1;
        self.next_id
    }

    /// Whether `target` is reached from `from` along the waits: waiting the other way
    /// would close a cycle
    fn reaches(&self, from: TaskId, target: TaskId) -> bool {
        let mut stack = vec![from];
        let mut seen = HashSet::new();
        while let Some(t) = stack.pop() {
            if t == target {
                return true;
            }
            if !seen.insert(t) {
                continue;
            }
            if let Some(ws) = self.waits.get(&t) {
                stack.extend(ws.iter().copied());
            }
        }
        false
    }
}

/// A git checkout's key: its repository URL, ref and commit
type GitKey = (String, Option<String>, Option<String>);

/// A git checkout's clone, made once a run, or why it failed
type GitClone = Arc<OnceLock<Result<Dist, String>>>;

pub struct Engine {
    /// a project's: module -> this perl's core version, for the snapshot pins core is used in
    /// place of (`App::core_substitutes`). A dependency on one that core's version satisfies
    /// is met, though the core list the engine counts by (the floor's) has it older.
    core_substitutes: HashMap<String, String>,
    /// can this perl build XS? (probed once per perl, in the background)
    cc_ok: std::sync::Arc<OnceLock<Option<PathBuf>>>,
    /// whether build steps mute clang's -Wcompound-token-split-by-macro
    cc_quiet: OnceLock<bool>,
    pub opts: Options,
    pub perl: Perl,
    checker: ModuleChecker,
    /// which release each requirement is served by: the sources, in order, the cooldown
    /// and the perl ceiling; and the list core is counted by (docs/RESOLVER.md). Asked from
    /// the tasks' threads.
    picker: Arc<Picker>,
    http: Http,
    pub log: Arc<Logger>,
    pub base: PathBuf,
    /// where the run's logs go: `base`, or a directory of its own in CARAVAN_LOG_DIR
    log_dir: PathBuf,
    /// the dists' own logs so far, by source (`dist_log_key`), and the file names taken, in
    /// lower case (a case-insensitive file system has one file for `Foo.log` and `foo.log`)
    dist_logs: Mutex<(HashMap<String, crate::log::DistLogFile>, HashSet<String>)>,
    cache_dir: PathBuf,
    /// where a module that's installed counts as there already (`have`): the lib the
    /// caller installs into (`Options::final_lib`), then perl's own lib, or with a lib that
    /// isn't self-contained, perl's whole @INC
    search_inc: Vec<String>,
    perl_lib_dirs: Vec<String>,
    /// env for all build subprocesses (the staging lib's, as local::lib sets it)
    env: Vec<(String, String)>,
    /// the staging lib's arch directory, which a build's own paths may name
    staging_arch: PathBuf,
    /// the artifact repository builds go into and are reused from
    repo: PathBuf,
    make: String,
    /// another name for `make` that tells MakeMaker it's GNU make, by where the makes are
    gnu_makes: Mutex<HashMap<[Option<PathBuf>; 3], Option<&'static str>>>,
    /// the target perl's `%Config`, shared with the makes run in this process
    make_perl_config: OnceLock<std::sync::Arc<HashMap<String, String>>>,
    state: Mutex<State>,
    /// the run's main thread waits here for its targets
    cv: Condvar,
    sched: sched::Sched,
    /// tasks some dist needs before it can configure, and so everything they need: their
    /// steps take build slots first
    urgent: Mutex<HashSet<TaskId>>,
    /// --scandeps: (task, parent task, distvname, pathname) per dist, in the order reached
    scan_nodes: Mutex<Vec<ScanNode>>,
    /// `caravan lib install --dry-run` (`--format plan`): each scanned dist's requirements (with
    /// `Options::scan_requirements`), and the dists whose configure failed
    scan_reqs: Mutex<HashMap<TaskId, Vec<Dep>>>,
    scan_unconfigured: Mutex<HashSet<TaskId>>,
    /// `caravan lib installdeps`: what the target directories' requirements resolved to,
    /// the roots of the graph whose runtime closure the lib gets
    installdeps_roots: Mutex<Vec<crate::resolve::Resolved>>,
    checks: ArchiveChecks,
    /// the builds `passes_lock` turned down, by directory, with their stamp then
    rejected: Mutex<HashMap<PathBuf, String>>,
    task_parents: Mutex<HashMap<TaskId, TaskId>>,
    /// checkout directory -> its clone (`git_clone`), or why it failed
    git_clones: Mutex<HashMap<GitKey, GitClone>>,
    fetch_sem: Arc<Semaphore>,
    /// unpacks at once: ~130 cached tarballs unpacking together contend for the file
    /// system, and the one a build is waiting on comes out last
    unpack_sem: Semaphore,
    /// lookahead: modules to fetch ahead, while execute() runs
    ahead: lookahead::AheadQueue,
    ahead_seen: Mutex<HashSet<String>>,
    /// work_name (AUTHOR/Foo-1.0.tar.gz) -> its lookahead fetch
    ahead_cells: Mutex<HashMap<String, lookahead::AheadCell>>,
    built_dists: AtomicUsize,
    /// long builds running now (`long_build`), which the other steps make way for
    /// (`efficiency-cores`)
    long_builds: AtomicUsize,
    /// what this run couldn't get or build, but for the picker's `perl_too_new`
    failures: Mutex<Failures>,
    /// what the sources named for modules have, by build key, and the names waiting on one
    named: Mutex<NamedSources>,
    artifacts: Mutex<Vec<PathBuf>>,
    /// artifact -> the artifacts it needs at build/run time, itself first
    closures: Mutex<HashMap<PathBuf, Vec<PathBuf>>>,
    /// artifact -> whether its blib/arch has files (an artifact doesn't change), for PERL5LIB
    arch_files: Mutex<HashMap<PathBuf, bool>>,
    /// artifact -> what each of its dependencies resolved to
    edges: Mutex<HashMap<PathBuf, Vec<crate::resolve::Resolved>>>,
    cpanfile_requirements: Mutex<Option<Requirements>>,
}

/// What a run couldn't get or build, and why
#[derive(Clone, Default)]
pub struct Failures {
    /// dists that weren't built because their dependencies failed, not their own build: name =>
    /// what failed
    pub bailed: BTreeMap<String, Vec<String>>,
    /// dists that need a newer perl than the one in use: name => their requirement on perl
    pub perl_needed: BTreeMap<String, String>,
    /// modules no source could be asked about (every one failed with a network error):
    /// module => the errors
    pub unreachable: BTreeMap<String, Vec<String>>,
    /// modules whose archive couldn't be downloaded, or repository cloned: module => why
    pub fetch_failed: BTreeMap<String, String>,
    /// the releases that failed, unbuilt, for needing a newer perl than the cpanfile's
    /// requires 'perl': distvname => (the module, its version there, the perl its META needs)
    pub(crate) perl_too_new: BTreeMap<String, crate::resolve::TooNew>,
}

/// What an archive, or a build made from one, has to pass before it's used
#[derive(Default)]
pub struct ArchiveChecks {
    /// Archive hashes a download must match (cpanfile.snapshot.sha256): pathname => sha256
    pub locked: HashMap<String, String>,
    /// every CPAN archive must have its hash in `locked`: one without is refused before
    /// anything in it runs (`caravan install --frozen` from more than one index)
    pub require_hashes: bool,
    /// check a build in the artifact repository against the lock before using it (`passes_lock`)
    pub cached_builds: bool,
    /// an archive from public CPAN that `locked` has no hash for is checked against its
    /// author's CHECKSUMS before anything in it runs (`pause`): for an install that records
    /// their hashes
    pub sums: bool,
    /// the project's archives come from public CPAN alone (`pause::check_build`)
    pub only_public: bool,
    /// PAUSE's signature must say the CHECKSUMS are right, and the archives of builds in the
    /// artifact repository are checked too, before they're used (`passes_lock`)
    pub signatures: bool,
}

impl ArchiveChecks {
    /// The hash the lock has for the archive at `pathname`
    fn locked_hash(&self, pathname: &str) -> Option<&String> {
        self.locked.get(&crate::dist::expand_pause_path(pathname))
    }

    /// Whether a build in the artifact repository is checked before it's used
    fn vets_builds(&self) -> bool {
        self.cached_builds || self.signatures
    }
}

pub struct Paths {
    pub home: PathBuf,
    pub cache_dir: PathBuf,
    /// the perl the caller detected
    pub perl: Perl,
    /// the run's staging lib: what the builds are configured for (INSTALL_BASE). Nothing
    /// is installed into it; a build's paths that name it are rewritten
    /// (`store::fix_staging_paths`)
    pub staging: PathBuf,
}

#[derive(Clone, Copy, PartialEq)]
enum StepKind {
    Configure,
    Build,
}

thread_local! {
    /// this thread is running a long build's steps, which don't make way for themselves.
    /// `run_build` runs its steps (make, test) on the thread that called it, and one thread
    /// runs one build at a time, so a flag per thread is enough
    static IN_LONG_BUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A long build running on this thread, counted in `Engine::long_builds` until dropped
struct LongBuild<'a>(&'a AtomicUsize);

impl<'a> LongBuild<'a> {
    fn start(n: &'a AtomicUsize) -> Self {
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

/// KB of C and C++ sources (.c, .xs, .cc, .cpp; headers left out) in an unpacked dist,
/// outside blib, t and .git, to 6 directory levels (a bound on the walk; sources aren't
/// deeper than that)
fn c_source_kb(dir: &Path) -> u64 {
    fn walk(d: &Path, depth: usize) -> u64 {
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

/// Whether a dist has C to compile: an .xs or .c file at its top or in xs/ or src/ (where
/// Moose, Net-SSLeay, Cpanel-JSON-XS and the ::XS dists keep theirs). Their builds are the
/// longest steps, so they take free slots before pure-Perl ones.
fn compiles_c(dir: &Path) -> bool {
    ["", "xs", "src"].iter().any(|sub| {
        std::fs::read_dir(dir.join(sub)).is_ok_and(|rd| rd.flatten().any(|e| e.path().extension().is_some_and(|x| x == "xs" || x == "c")))
    })
}

/// Whether a configured dist's build step may run the C compiler: `compiles_c`, or its
/// MakeMaker Makefile lists object files or subdirectories (which may build XS of their
/// own), or it has a .xs under lib/ (Module::Build's place for them). A pure-Perl build
/// then skips the compiler probe of `mute_token_split`.
fn build_may_compile(dir: &Path) -> bool {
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

/// What a caught panic said
pub(crate) fn panic_message(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str())).unwrap_or("no message")
}

/// A dist's name in CARAVAN_TRACE lines: its build directory's, as the runner's `start`/`step` use
fn trace_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn path_sep() -> &'static str {
    crate::platform::PATH_SEP
}

/// The staging lib's base, absolute
fn staging_base(staging: &Path) -> String {
    let base = crate::options::expand_tilde(&staging.to_string_lossy());
    std::path::absolute(&base).map(|p| p.to_string_lossy().into_owned()).unwrap_or(base)
}

/// The libraries a run puts on PERL5LIB, checked before anything is built: perl splits
/// PERL5LIB on ':', so a library whose path has one would be two wrong directories to every
/// build step, and the builds would fail on dependencies that are installed (cpanminus
/// #498). -l / -L, the final lib, and the artifact repository builds read their
/// dependencies from.
fn lib_paths_fit(opts: &Options, paths: &Paths) -> Result<()> {
    let mut libs: Vec<(String, &str)> = vec![(staging_base(&paths.staging), "the library")];
    if let Some(f) = &opts.final_lib {
        libs.push((f.clone(), "the library"));
    }
    libs.push((paths.home.display().to_string(), "caravan's home (CARAVAN_HOME)"));
    match libs.into_iter().find(|(p, _)| p.contains(path_sep())) {
        Some((p, what)) => anyhow::bail!("{p}: {what} can't have a '{sep}' in its path, which PERL5LIB would split it at. Use a directory without one", sep = path_sep()),
        None => Ok(()),
    }
}

impl Engine {
    pub fn new(opts: Options, paths: Paths) -> Result<Engine> {
        Engine::with_picker(opts, paths, None)
    }

    /// An engine that asks `picker` for its releases: the one the project's walk asks for
    /// its builds, made from the same options (`Picker::from_options`). None: its own.
    pub(crate) fn with_picker(mut opts: Options, paths: Paths, picker: Option<Arc<Picker>>) -> Result<Engine> {
        lib_paths_fit(&opts, &paths)?;
        let perl = paths.perl;
        // caravan sets PERL_MM_OPT/PERL_MB_OPT itself, so a pure-Perl request in the user's
        // (PUREPERL_ONLY=1 / --pureperl-only) becomes --pp, which reaches every build. A
        // caller that names the artifact repository (a project's install) has chosen
        // pure-Perl or not with it (`Ctx::pure_perl`): the two go together.
        let repo = match &opts.artifact_repo {
            Some(r) => r.clone(),
            None => {
                if crate::context::shell_pure_perl().is_some() {
                    opts.pure_perl = true;
                }
                // pure-Perl builds of XS dists differ from the default ones: an artifact repository of their own
                let pp = if opts.pure_perl { "-pp" } else { "" };
                let r = paths.home.join("builds").join(format!("{}-{}{pp}", perl.cfg("version"), perl.archname));
                // the Picker reads it from the options
                opts.artifact_repo = Some(r.clone());
                r
            }
        };
        if let Some(set) = &opts.indexes {
            opts.mirrors = set.download_mirrors();
        }
        if opts.mirrors.is_empty() {
            opts.mirrors.push("https://www.cpan.org/".into());
        }
        let mirrors: Vec<String> = opts.mirrors.iter().map(|m| crate::options::mirror_url(m)).collect();
        // what the run may contact: the cooldown's MetaCPAN requests go by the process-wide mode, which this makes at least as strict
        let sources = match &opts.indexes {
            Some(set) => crate::sources::Sources::for_indexes(set),
            None => crate::sources::Sources::for_mirrors(if opts.mirror_only { crate::sources::Mode::MirrorOnly } else { crate::sources::Mode::Normal }, &mirrors.iter().map(String::as_str).collect::<Vec<_>>()),
        };
        crate::sources::restrict(&sources);

        // the run's work directory, laid out like ~/.cpanm's, and its logs: build.log, the
        // run's header and timeline, and a log for each dist it builds. No link to the
        // latest run: runs at once would race for it, and a later run would take it from
        // the failure it pointed at. Each failure names its log instead.
        let home = paths.home.clone();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        prune_work_dirs(&home.join("work"), 7);
        let base = new_work_dir(&home.join("work"), now)?;
        // CARAVAN_LOG_DIR (CI keeping the logs as artifacts): a directory of the run's own
        // there, named as the work directory is; what's kept there is the caller's to clear
        let log_dir = match crate::log_dir() {
            Some(d) => new_work_dir(&d, now).with_context(|| format!("CARAVAN_LOG_DIR: can't make a directory in {}", d.display()))?,
            None => base.clone(),
        };
        let log_path = log_dir.join("build.log");
        let log = Logger::new(&log_path, opts.verbose)?;

        let picker = picker.unwrap_or_else(|| Arc::new(Picker::from_options(&opts, paths.cache_dir.clone())));
        let log = Arc::new(log);
        picker.set_logger(log.clone());
        let checker = ModuleChecker::spawn(&perl)?;
        let make = {
            let m = perl.make();
            if crate::perl::which(&m).is_some() { m } else { "make".into() }
        };

        let http = Http::with_retries(opts.settings.retries());
        let mut e = Engine {
            core_substitutes: HashMap::new(),
            sched: sched::Sched::default(),
            urgent: Mutex::new(HashSet::new()),
            scan_nodes: Mutex::new(vec![]),
            scan_reqs: Mutex::new(HashMap::new()),
            scan_unconfigured: Mutex::new(HashSet::new()),
            installdeps_roots: Mutex::new(vec![]),
            checks: ArchiveChecks::default(),
            rejected: Default::default(),
            task_parents: Mutex::new(HashMap::new()),
            git_clones: Mutex::new(HashMap::new()),
            fetch_sem: picker.gate.clone(),
            picker,
            // 1-3 measured the same; each unpack also writes with 4 threads (unpack::untar)
            unpack_sem: Semaphore::new(2),
            ahead: Mutex::new(None),
            ahead_seen: Mutex::new(HashSet::new()),
            ahead_cells: Mutex::new(HashMap::new()),
            opts,
            perl,
            checker,
            http,
            log,
            base,
            log_dir,
            dist_logs: Mutex::new((HashMap::new(), HashSet::new())),
            cache_dir: paths.cache_dir,
            repo,
            staging_arch: PathBuf::new(),
            search_inc: vec![],
            perl_lib_dirs: vec![],
            env: vec![],
            make,
            gnu_makes: Mutex::new(HashMap::new()),
            make_perl_config: OnceLock::new(),
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            built_dists: AtomicUsize::new(0),
            long_builds: AtomicUsize::new(0),
            failures: Mutex::default(),
            named: Mutex::new(NamedSources::default()),
            artifacts: Mutex::new(vec![]),
            closures: Mutex::new(HashMap::new()),
            arch_files: Mutex::new(HashMap::new()),
            edges: Mutex::new(HashMap::new()),
            cc_ok: std::sync::Arc::new(OnceLock::new()),
            cc_quiet: OnceLock::new(),
            cpanfile_requirements: Mutex::new(None),
        };
        e.log.chat(&format!(
            "{} {} on perl {} built for {}\nWork directory is {}\n{}",
            crate::NAME,
            env!("CARGO_PKG_VERSION"),
            e.perl.version,
            e.perl.archname,
            e.base.display(),
            if e.log_dir != e.base { format!("Logs are in {}\n", e.log_dir.display()) } else { String::new() }
        ));
        e.setup_staging(&staging_base(&paths.staging));
        e.log.log(&e.run_header());
        // CARAVAN_TEST_CC_PROBE_DIR (caravan's own tests): where the probe's answer is kept, so tests
        // with a cache of their own share one answer instead of compiling for it each time
        let cc_cache_dir = std::env::var_os("CARAVAN_TEST_CC_PROBE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| e.cache_dir.clone());
        e.start_cc_probe(&cc_cache_dir);
        Ok(e)
    }

    /// What build.log records of the run after its first lines (cpanminus #495): the command
    /// line, the perl, the mirrors, whether tests run, where modules go, and the environment
    /// variables that change any of it. No credentials: URLs lose their userinfo, and secrets'
    /// values are left out (`log::env_for_log`).
    fn run_header(&self) -> String {
        let o = &self.opts;
        let quote = |a: String| if a.is_empty() || a.contains(|c: char| c.is_whitespace() || "'\"$\\".contains(c)) { format!("'{}'", a.replace('\'', "'\\''")) } else { a };
        let mut argv = std::env::args_os().map(|a| a.to_string_lossy().into_owned());
        let cmd: Vec<String> = argv.next().map(|a| Path::new(&a).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(a)).into_iter().chain(argv).map(|a| quote(crate::log::strip_userinfo(&a))).collect();
        let mut h = format!("Command line: {}\n", cmd.join(" "));
        h.push_str(&format!("Perl: {}\n", self.perl.path.display()));
        let only = if o.mirror_only { " (mirror only)" } else { "" };
        h.push_str(&format!("Mirrors: {}{only}\n", o.mirrors.iter().map(|m| crate::log::strip_userinfo(m)).collect::<Vec<_>>().join(", ")));
        let tests = if o.notest { "skipped (--notest)" } else { "run" };
        h.push_str(&format!("Tests: {tests}\n"));
        let into = match &o.final_lib {
            Some(l) => format!("{l}, from builds in {}", self.repo.display()),
            None => format!("the artifact repository {}", self.repo.display()),
        };
        h.push_str(&format!("Installing into: {into}\n"));
        h.push_str(&format!("Jobs: {}\n", o.jobs));
        let disable = o.settings.disable();
        if !disable.is_empty() {
            h.push_str(&format!("Disabled: {}\n", disable.join(",")));
        }
        let env = crate::log::env_for_log(std::env::vars());
        if !env.is_empty() {
            h.push_str("Environment:\n");
            for v in env {
                h.push_str(&format!("  {v}\n"));
            }
        }
        h
    }

    // ---- the staging lib ---------------------------------------------------------

    /// The staging lib `base`: the builds' environment (INSTALL_BASE, PERL5LIB, PATH), and
    /// where a module that's installed counts as there already (`search_inc`)
    fn setup_staging(&mut self, base: &str) {
        let mut perl_lib = vec![self.perl.cfg("archlibexp").to_string(), self.perl.cfg("privlibexp").to_string()];
        if self.opts.self_contained {
            perl_lib.insert(0, self.perl.cfg("vendorlibexp").to_string());
            perl_lib.insert(0, self.perl.cfg("vendorarch").to_string());
        }
        self.perl_lib_dirs = perl_lib.into_iter().filter(|s| !s.is_empty()).collect();

        let mut lib = format!("{base}/lib/perl5");
        // builds install nothing into the staging lib (a build sees its dependencies'
        // blibs), so there's nothing of theirs to find in it: what the run built is its
        // tasks' to answer, and its graph's (`Engine::graph`)
        let mut inc = vec![];
        // what's already in the final lib satisfies dependencies too: it's where the run
        // installs, and other installs (an earlier run, cpanm, cpm) put modules there that
        // no build in the artifact repository stands for, so it's read from disk
        if let Some(f) = &self.opts.final_lib {
            let flib = format!("{f}/lib/perl5");
            inc.push(format!("{}/{}", flib, self.perl.archname));
            inc.push(flib.clone());
            lib = format!("{}{}{}", lib, path_sep(), flib);
        }
        if self.opts.self_contained {
            inc.extend(self.perl_lib_dirs.iter().cloned());
        } else {
            inc.extend(self.perl.inc.iter().cloned());
        }
        self.search_inc = inc;
        let join = |new: String, var: &str| match std::env::var(var) {
            Ok(old) if !old.is_empty() => format!("{}{}{}", new, path_sep(), old),
            _ => new,
        };
        self.env.push(("PERL_MM_OPT".into(), format!("INSTALL_BASE={}", mm_escape_path(base))));
        self.env.push(("PERL_MB_OPT".into(), format!("--install_base {}", mb_escape_path(base))));
        self.env.push(("PERL5LIB".into(), join(lib, "PERL5LIB")));
        self.env.push(("PATH".into(), join(format!("{base}/bin"), "PATH")));
        self.env.push(("PERL_LOCAL_LIB_ROOT".into(), join(base.to_string(), "PERL_LOCAL_LIB_ROOT")));
        self.staging_arch = Path::new(base).join("lib/perl5").join(&self.perl.archname);
    }

    fn env_get(&self, key: &str) -> Option<String> {
        self.env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).or_else(|| std::env::var(key).ok())
    }

    // ---- top level --------------------------------------------------------------

    /// Build `targets`. An engine can be asked again: what it resolved, built or failed
    /// before stands, and only what's new is worked on.
    pub fn build_targets(&self, targets: Vec<Target>) -> BuildReport {
        crate::trace::mark(|| "engine run".into());
        // the scope ends when every task is done, the ones nothing waits for too
        let report = std::thread::scope(|s| self.with_workers(s, || self.with_lookahead(s, || self.execute_roots(targets))));
        self.log.finish();
        report
    }

    fn execute_roots(&self, targets: Vec<Target>) -> BuildReport {
        // the sources, for the resolver: it takes their kind as it was read
        for t in &targets {
            if let Some(s) = &t.source {
                self.picker.typed.lock().unwrap().insert(t.spec.clone(), s.clone());
            }
        }
        let targets: Vec<(String, Option<String>)> = targets.into_iter().map(|t| (t.spec, t.version)).collect();
        // the targets' trees build in parallel, like dependencies do; results in argument
        // order. Every target's requirement is known before any lookup (Try::Tiny '< 0.30'
        // in the cpanfile bounds Plack's Try::Tiny too)
        {
            let mut st = self.state.lock().unwrap();
            for (m, v) in &targets {
                st.work.want(m, v.as_deref());
            }
        }
        // a look's targets one at a time: one shell on the terminal at once
        let parallel = self.opts.jobs > 1 && self.opts.cmd != Cmd::Look && targets.len() > 1
            // a test hook: makes discovery order deterministic (tests/caravan/t/global_merge.t)
            && std::env::var_os("CARAVAN_SERIAL_ROOTS").is_none();
        let outcomes: Vec<DepOutcome> = self.await_targets(&targets, parallel);
        let roots: Vec<(String, DepOutcome)> = targets.into_iter().map(|(m, _)| m).zip(outcomes).collect();
        if self.opts.scandeps {
            self.dump_scandeps();
        }
        BuildReport { roots }
    }

    // ---- task bookkeeping -------------------------------------------------------

    /// A task ended: record its outcome, and the tasks that waited for it go on
    fn finish(&self, id: TaskId, outcome: DepOutcome) {
        // poisoned by a task that panicked holding it: the others still have to finish
        let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        st.done.insert(id, outcome);
        st.waits.remove(&id);
        // with the state locked: a task about to wait for this one sees it done, or is woken
        self.sched.wake(id);
        drop(st);
        // the run itself, waiting for its targets
        self.cv.notify_all();
    }

    /// Ask for a requirement on behalf of `parent` (cpanm's install_module, to where the
    /// module is known): the task that installs it is started, or found ("Already tried").
    /// Returns the task to wait for, or None when the requirement is ready (`DepReq::outcome`).
    /// Asked again once that task is done.
    fn req_poll(&self, req: &mut DepReq, parent: Option<TaskId>, depth: usize, urgent: bool) -> Option<TaskId> {
        loop {
            let waited = match req.state {
                ReqState::Ready(_) => return None,
                ReqState::Waiting { other, recheck } => {
                    let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let Some(outcome) = st.done.get(&other).cloned() else { return Some(other) };
                    if let Some(me) = parent
                        && let Some(w) = st.waits.get_mut(&me)
                    {
                        w.remove(&other);
                    }
                    if !recheck {
                        req.state = ReqState::Ready(outcome);
                        return None;
                    }
                    // this requirement narrowed what's wanted while `other` was still
                    // resolving, so its pick may not fit: look again
                    true
                }
                ReqState::New { waited } => waited,
            };
            let module = req.module.as_str();
            let mut st = self.state.lock().unwrap();
            let narrowed = !waited && st.work.want(module, req.version.as_deref());
            if let Some(&other) = st.modules.get(module) {
                // a requirement that rules out what the module resolved to: resolve it again
                // (the resolver picks the artifact that satisfies everything)
                let stale = (narrowed || waited) && st.work.stale(module);
                if !stale {
                    if !waited {
                        if urgent {
                            self.urgent.lock().unwrap().insert(other);
                        }
                        Job::new(&self.log).chat(&format!("Already tried {module}. Skipping.\n"));
                    }
                    let recheck = !waited && narrowed;
                    if let Some(outcome) = st.done.get(&other).cloned() {
                        if recheck {
                            req.state = ReqState::New { waited: true };
                            continue;
                        }
                        req.state = ReqState::Ready(outcome);
                        return None;
                    }
                    if let Some(me) = parent {
                        // a cycle: proceed as cpanm does (the dependency check afterwards decides)
                        if me == other || st.reaches(other, me) {
                            req.state = ReqState::Ready(DepOutcome::Satisfied);
                            return None;
                        }
                        st.waits.entry(me).or_default().insert(other);
                    }
                    req.state = ReqState::Waiting { other, recheck };
                    return Some(other);
                }
                st.work.requeue(module);
            }
            let id = st.new_task();
            st.modules.insert(module.to_string(), id);
            if let Some(p) = parent {
                st.waits.entry(p).or_default().insert(id);
            }
            drop(st);
            self.start_task(id, parent, req, depth, urgent);
            req.state = ReqState::Waiting { other: id, recheck: false };
            return Some(id);
        }
    }

    fn start_task(&self, id: TaskId, parent: Option<TaskId>, req: &DepReq, depth: usize, urgent: bool) {
        if urgent {
            self.urgent.lock().unwrap().insert(id);
        }
        self.sched.spawn(Box::new(Work::new(Job::new(&self.log), id, parent, req, depth, urgent)), Engine::task_start);
    }

    /// Start installing `dep` when nothing has yet, with no one waiting for it: a head start
    fn start_ahead(&self, dep: &Dep, depth: usize, parent: Option<TaskId>, urgent: bool) {
        let mut st = self.state.lock().unwrap();
        if st.modules.contains_key(&dep.module) {
            return;
        }
        st.work.want(&dep.module, Some(&dep.version));
        let id = st.new_task();
        st.modules.insert(dep.module.clone(), id);
        if let Some(p) = parent {
            st.waits.entry(p).or_default().insert(id);
        }
        drop(st);
        self.start_task(id, parent, &DepReq::new(&dep.module, Some(&dep.version), Some(dep)), depth, urgent);
    }

    /// Ask for each of `reqs` (one after another when `sequential`); the tasks still to
    /// wait for, none when they're all ready
    fn reqs_poll(&self, reqs: &mut [DepReq], parent: Option<TaskId>, depth: usize, urgent: bool, sequential: bool) -> Vec<TaskId> {
        let mut pending = vec![];
        for r in reqs.iter_mut() {
            if let Some(id) = self.req_poll(r, parent, depth, urgent) {
                pending.push(id);
                if sequential {
                    break;
                }
            }
        }
        pending
    }

    /// Install the run's targets, and wait for them: the one place a thread waits for tasks
    fn await_targets(&self, targets: &[(String, Option<String>)], parallel: bool) -> Vec<DepOutcome> {
        let mut reqs: Vec<DepReq> = targets.iter().map(|(m, v)| DepReq::new(m, v.as_deref(), None)).collect();
        loop {
            let pending = self.reqs_poll(&mut reqs, None, 0, false, !parallel);
            if pending.is_empty() {
                return reqs.iter().map(DepReq::outcome).collect();
            }
            let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            while pending.iter().all(|i| !st.done.contains_key(i)) {
                st = self.cv.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }

    /// Wait for `other` on the task's behalf, and end with its outcome; as satisfied when
    /// waiting would close a cycle
    fn wait_one(&self, mut w: Box<Work>, other: TaskId) -> Next {
        let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(o) = st.done.get(&other).cloned() {
            drop(st);
            return Next::Done(w, o);
        }
        if w.id == other || st.reaches(other, w.id) {
            drop(st);
            return Next::Done(w, DepOutcome::Satisfied);
        }
        st.waits.entry(w.id).or_default().insert(other);
        drop(st);
        w.waiting_on = Some(other);
        Next::Wait(w, vec![other], Engine::waited_one)
    }

    fn waited_one(&self, mut w: Box<Work>) -> Next {
        let outcome = w.waiting_on.take().and_then(|other| self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).done.get(&other).cloned());
        Next::Done(w, outcome.unwrap_or(DepOutcome::Satisfied))
    }

    /// The task ends as the module it's installed as instead does
    fn redirect_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut r) = w.redirect.take() else { return Next::Done(w, DepOutcome::Failed) };
        match self.req_poll(&mut r, Some(w.id), w.depth, self.is_urgent()) {
            None => Next::Done(w, r.outcome()),
            Some(other) => {
                w.redirect = Some(r);
                Next::Wait(w, vec![other], Engine::redirect_poll)
            }
        }
    }

    // ---- install_module ---------------------------------------------------------

    /// A task's first step: the module is looked up, and what it resolves to fetched
    fn task_start(&self, mut w: Box<Work>) -> Next {
        if self.opts.scandeps
            && let Some(p) = w.parent
        {
            self.task_parents.lock().unwrap().insert(w.id, p);
        }
        // look up what every requirement seen so far allows, not just this one's
        if let Some(merged) = self.state.lock().unwrap().work.merged(&w.module) {
            w.version = Some(merged);
        }
        // a test hook: holds a module's lookup open, so another requirement on it arrives
        // while it resolves (tests/caravan/t/global_merge_inflight.t)
        if let Some(hold) = std::env::var_os("CARAVAN_TEST_HOLD_RESOLVE")
            && hold.to_str() == Some(w.module.as_str())
        {
            std::thread::sleep(Duration::from_secs(3));
        }
        // a test hook: a bug in a task (tests/caravan/t/task_panic.t)
        if std::env::var_os("CARAVAN_TEST_PANIC_INSTALL").is_some_and(|m| m.to_str() == Some(w.module.as_str())) {
            panic!("CARAVAN_TEST_PANIC_INSTALL {}", w.module);
        }
        self.module_start(w)
    }

    fn module_start(&self, mut w: Box<Work>) -> Next {
        let module = w.module.clone();
        let module = module.as_str();
        let version = w.version.clone();
        let version = version.as_deref();
        let dep = w.dep.clone();
        let dep = dep.as_ref();
        let depth = w.depth;
        let job = &mut w.job;
        // a project's requirement that's satisfied already (by core: its lib is
        // self-contained) is left alone, silently, unless forced. A git checkout's version
        // can't be compared, so it's built again
        let keep = self.opts.project && !self.opts.force && !self.picker.cpanfile.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| o.git.is_some());
        if depth == 0 && keep {
            let (ok, local) = self.check_module(module, version.unwrap_or("0"));
            if ok {
                let installed = local.unwrap_or_default();
                job.emit(&Event::Satisfied { module, version: &installed, latest: false, quiet: true });
                job.chat(&format!("You have {module} ({installed})\n"));
                return Next::Done(w, DepOutcome::Satisfied);
            }
        }

        let _ = take_fetch_error();
        let ask = Ask { module, version, origin: dep.map(Dep::origin) };
        let mut errors = vec![];
        let dist = match self.picker.release(job, &ask) {
            Ok(Pick::Dist(d)) => Some(*d),
            Ok(Pick::Git { url, rev, commit }) => self.git_clone(job, &url, rev.as_deref(), commit.as_deref()),
            Err(miss) => {
                errors = miss.unreachable;
                None
            }
        };
        let Some(dist) = dist else {
            let what = match version {
                Some(v) => format!("{module} ({v})"),
                None => module.to_string(),
            };
            job.emit(&Event::ResolveFailed { module });
            // no source could be asked: the network, not CPAN, is why (the main CLI
            // says it in its error)
            if !errors.is_empty() {
                let list: String = errors.iter().map(|e| format!("\n!   {e}")).collect();
                job.diag(&format!("! Couldn't reach any source to look {module} up:{list}\n"), !self.opts.project);
                self.failures.lock().unwrap().unreachable.insert(module.to_string(), errors);
            }
            // a git target that didn't clone: the clone's failure said why (cpanminus #447)
            if let Some(e) = take_fetch_error() {
                self.failures.lock().unwrap().fetch_failed.insert(module.to_string(), e);
                return Next::Done(w, DepOutcome::Failed);
            }
            // the main CLI explains a missing module itself
            job.fail(&format!("Couldn't find module or a distribution {what}"), !self.opts.project);
            return Next::Done(w, DepOutcome::Failed);
        };
        // a module the cpanfile takes from a url or git has no CPAN name: cpm names it by that
        let is_package = !module.is_empty() && module.split("::").all(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let uri = (dist.distvname.is_empty() && is_package).then(|| dist.git.as_deref().or(dist.uris.first().map(String::as_str))).flatten();
        job.emit(&Event::Resolved { module, dist: &dist.distvname, pathname: dist.pathname.as_deref(), uri });
        // another package of a dist the cpanfile takes from git, a url or a dist path
        // (XML::SAX::DocumentLocator, with XML::SAX pinned to a repo): the pinned build, not
        // CPAN's, which would be built too and shadow it in the snapshot
        if dist.source == crate::dist::Source::Cpan
            && dep.is_none_or(|d| d.git.is_none() && d.url.is_none() && d.dist.is_none())
            && let Some(pinned) = self.picker.cpanfile.get().and_then(|cf| {
                cf.options.iter().find(|(m, o)| m.as_str() != module && (o.git.is_some() || o.url.is_some() || o.dist.is_some()) && m.replace("::", "-") == dist.dist).map(|(m, _)| m.clone())
            })
        {
            job.chat(&format!("{module} is in {}, which the cpanfile takes from elsewhere for {pinned}\n", dist.dist));
            w.redirect = Some(DepReq::new(&pinned, None, None));
            return self.redirect_poll(w);
        }
        // another package of a dist whose main module is asked for at a version this release
        // isn't (Test::Deep::NoTest, with Test::Deep@1.130 asked for): the release that
        // satisfies that, when it has the package at a version that fits, not a second
        // release of the dist whose files would go into the same lib (cpm #228, #265)
        let main = dist.dist.replace('-', "::");
        let wanted = || self.state.lock().unwrap().work.merged(&main);
        if dist.source == crate::dist::Source::Cpan
            && dep.is_none_or(|d| d.git.is_none() && d.url.is_none() && d.dist.is_none())
            && main != module
            && let Some(req) = wanted()
            && !satisfy_version(&dist.version, &req)
        {
            job.chat(&format!("{module} is in {}, and {main} is wanted at {req}: trying that release first\n", dist.dist));
            w.redirect = Some(DepReq::new(&main, Some(&req), None));
            w.dist = Some(dist);
            return self.covered_poll(w);
        }
        w.dist = Some(dist);
        self.release_step(w)
    }

    /// Waits for the release the dist's main module is wanted at (`module_start`); done if
    /// it has the task's module at a version that fits, else the task's own pick is built
    fn covered_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut r) = w.redirect.take() else { return Next::Done(w, DepOutcome::Failed) };
        let outcome = match self.req_poll(&mut r, Some(w.id), w.depth, self.is_urgent()) {
            None => r.outcome(),
            Some(other) => {
                w.redirect = Some(r);
                return Next::Wait(w, vec![other], Engine::covered_poll);
            }
        };
        let want = w.version.clone().unwrap_or_default();
        let covered = match &outcome {
            DepOutcome::Artifact(dir) => crate::store::Artifact::load(dir).is_ok_and(|a| a.provides().get(&w.module).is_some_and(|v| satisfy_version(v.as_deref().unwrap_or("0"), &want))),
            DepOutcome::Satisfied => self.check_module(&w.module, &want).0,
            DepOutcome::Failed => false,
        };
        if covered {
            w.job.chat(&format!("{} is in {}'s release\n", w.module, r.module));
            return Next::Done(w, outcome);
        }
        self.release_step(w)
    }

    /// The release picked for the task's module: its build in the artifact repository is
    /// used, or it's fetched and built. Run again for an older release when this one needs
    /// a newer perl, and after waiting for another process that's building it.
    fn release_step(&self, mut w: Box<Work>) -> Next {
        let module = w.module.clone();
        let module = module.as_str();
        let version = w.version.clone();
        let version = version.as_deref();
        let id = w.id;
        let Some(mut dist) = w.dist.take() else { return Next::Done(w, DepOutcome::Failed) };
        let dir = {
            if let Some(v) = dist.module_version.clone().or_else(|| (!dist.version.is_empty()).then(|| dist.version.clone())) {
                self.state.lock().unwrap().work.choose(module, v);
            }

            // a dist with no CPAN name by what it's built from: two targets naming the same
            // archive (a path and a file: url) build it once
            let key = if dist.distvname.is_empty() { source_key(&dist) } else { Some(dist.distvname.clone()) };
            if let Some(key) = key {
                let mut st = self.state.lock().unwrap();
                match st.dists.get(&key) {
                    Some(&other) if other != id => {
                        drop(st);
                        // a second name for the same source: checked against what it has
                        if self.pinned(module) {
                            self.named_wait(module, &key);
                        }
                        w.job.chat(&format!("Already tried {}. Skipping.\n", if dist.distvname.is_empty() { module } else { &dist.distvname }));
                        return self.wait_one(w, other);
                    }
                    _ => {
                        st.dists.insert(key, id);
                    }
                }
            }

            if let Some(dmod) = dist.module.clone() {
                let mv = dist.module_version.clone().unwrap_or_default();
                if !satisfy_version(&mv, version.unwrap_or("0")) {
                    w.job.diag(&format!("Found {} {} which doesn't satisfy {}.\n", dmod, mv, version.unwrap_or("")), !self.opts.project);
                    return Next::Done(w, DepOutcome::Failed);
                }
                // up to date: the installed version is at least the release found, and (with a
                // version or range) satisfies it too. cpanm wants exactly the release found
                // there, which installs CPAN's Carp 1.50 over a core 1.52 for `Carp>=1.0`; an
                // older release goes in only when the range asks for it (`Foo@1.0`)
                let found = match &dist.module_version {
                    Some(v) if !v.is_empty() => v.as_str(),
                    _ => "0",
                };
                let (ok, local) = match version.filter(|v| !v.is_empty() && *v != "0") {
                    Some(want) => match self.check_module(&dmod, want) {
                        (true, local) => (satisfy_version(local.as_deref().unwrap_or("0"), found), local),
                        no => no,
                    },
                    None => self.check_module(&dmod, found),
                };
                if self.opts.skip_installed && ok {
                    let installed = local.unwrap_or_default();
                    w.job.emit(&Event::Satisfied { module: &dmod, version: &installed, latest: true, quiet: self.opts.project });
                    let msg = format!("{dmod} is up to date. ({installed})\n");
                    if self.opts.project {
                        w.job.chat(&msg);
                    } else {
                        w.job.diag(&msg, true);
                    }
                    return Next::Done(w, DepOutcome::Satisfied);
                }
            }

            if dist.dist == "perl" {
                w.job.diag(&format!("skipping {}\n", dist.pathname.clone().unwrap_or_default()), false);
                return Next::Done(w, DepOutcome::Satisfied);
            }

            // a release that needs a newer perl than the cpanfile's requires 'perl' fails, by
            // its build's MYMETA here, else by the archive's META once it's fetched
            if let Some(p) = self.prebuilt(&dist)
                && !self.picker.check_perl(&mut w.job, module, &dist, crate::store::load_meta(&p).as_ref())
            {
                return Next::Done(w, DepOutcome::Failed);
            }

            let pref = self.pref(&dist);
            if let Some(a) = pref.as_deref().filter(|a| a.disabled) {
                w.job.fail(&format!("{} is disabled by distroprefs {}", dist.distvname, a.label), true);
                return Next::Done(w, DepOutcome::Failed);
            }
            // not built yet: another process sharing the artifact repository may be building
            // it, so wait for that one and look again
            if self.prebuilt(&dist).is_none() {
                match self.lock_build(&dist) {
                    Ok(lock) => w.job.build_lock = lock,
                    Err(name) => {
                        if !std::mem::replace(&mut w.lock_announced, true) {
                            w.job.emit(&Event::WaitingForBuild { dist: &name });
                        }
                        w.dist = Some(dist);
                        return Next::Later(w, sched::LOCK_POLL, Engine::release_step);
                    }
                }
            }
            if let Some(prebuilt) = self.prebuilt(&dist) {
                w.job.build_lock = None;
                if self.any_named() {
                    let provides = crate::store::Artifact::load(&prebuilt).map(|a| a.provides().keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
                    self.named_check(module, &dist, provides, vec![prebuilt.join("blib/lib"), prebuilt.join("blib/arch")]);
                }
                if let Some(a) = &pref {
                    self.announce_pref(&mut w.job, &dist, a);
                }
                w.dist = Some(dist);
                return self.prebuilt_start(w, prebuilt);
            }

            if !std::mem::replace(&mut w.working, true) {
                w.job.emit(&Event::Working { module });
            }
            // its fetch, configure, build and tests go into its own log
            self.open_dist_log(&mut w.job, &dist, &dist.distvname);

            let dir = match dist.dir.clone() {
                // a pure-Perl build of a directory of the user's: in a clean copy of it, as a
                // compiled build there left blib/arch with its extension in it
                Some(d) if self.opts.pure_perl && !d.starts_with(&self.base) && !self.opts.scandeps && !self.installdeps_root(w.depth) => {
                    let copy = self.base.join(format!(".pure-perl-{}", sanitize(&d.to_string_lossy())));
                    match crate::store::clean_source_copy(&d, &copy) {
                        Ok(()) => Some(copy),
                        Err(e) => {
                            w.job.fail(&format!("Copying {} to build it pure-Perl failed: {e:#}", d.display()), true);
                            return Next::Done(w, DepOutcome::Failed);
                        }
                    }
                }
                // a dry run (`caravan lib install -n .`) configures the user's directory to read
                // its requirements: in a clean copy, so the checkout is left as it was
                Some(d) if self.opts.scandeps && !d.starts_with(&self.base) => {
                    let copy = self.base.join(format!(".plan-{}", sanitize(&d.to_string_lossy()))).join(d.file_name().unwrap_or(std::ffi::OsStr::new("dist")));
                    match crate::store::clean_source_copy(&d, &copy) {
                        Ok(()) => Some(copy),
                        Err(e) => {
                            w.job.fail(&format!("Copying {} to read its requirements failed: {e:#}", d.display()), true);
                            return Next::Done(w, DepOutcome::Failed);
                        }
                    }
                }
                Some(d) => Some(d),
                None => self.fetch_module(&mut w.job, &mut dist),
            };
            let Some(dir) = dir else {
                // refused, not failed: the job said why already
                if let Some(why) = take_refusal() {
                    let _ = take_fetch_error();
                    self.failures.lock().unwrap().fetch_failed.insert(module.to_string(), format!("{REFUSED}{why}"));
                    return Next::Done(w, DepOutcome::Failed);
                }
                let why = take_fetch_error().unwrap_or_default();
                let name = if dist.distvname.is_empty() { dist.uris.first().map(|u| crate::log::redact_uri(u)).unwrap_or_default() } else { dist.distvname.clone() };
                // a url target's one cause names the url the message already does
                let why = why.strip_prefix(&format!("{name}: ")).filter(|w| !w.contains("; ")).map(str::to_string).unwrap_or(why);
                // the main CLI: a project command's error says why, once (`App::explain_missing`),
                // and -v and build.log have each url's own "Failed to download" line: this one
                // only marks the step, there
                let explained = self.opts.project;
                let shown = if why.is_empty() || explained { String::new() } else { format!(": {why}") };
                w.job.fail(&format!("Failed to fetch distribution {name}{shown}"), !explained);
                self.failures.lock().unwrap().fetch_failed.insert(module.to_string(), why);
                return Next::Done(w, DepOutcome::Failed);
            };
            if !self.picker.check_perl(&mut w.job, module, &dist, Meta::load_first(&dir, &["META.json", "META.yml"]).map(|(_, m)| m).as_ref()) {
                return Next::Done(w, DepOutcome::Failed);
            }
            dir
        };
        // a source named for the module: what it has (META's provides, else its packages,
        // or the module's file, indexed or not), before it's built or looked at. One that
        // may make the module in its build (a .pm.PL, no lib/) is checked after the build.
        // Each source is recorded, named or not, for the other names it's given
        if self.any_named() {
            let meta = Meta::load_first(&dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
            let provides: Vec<String> = self.provides_for(&dir, &meta).into_keys().collect();
            let has = has_module_file(&dir.join("lib"), module) || has_module_file(&dir, module);
            if self.opts.cmd != Cmd::Look && (!self.pinned(module) || !has && !provides.iter().any(|p| p == module)) && may_generate_modules(&dir) {
                w.provides_after = Some(Box::new((provides, dist.clone())));
            } else {
                self.named_check(module, &dist, provides, vec![dir.join("lib"), dir.clone()]);
            }
        }
        // a git repository or a directory: named once it's there
        let name = if dist.distvname.is_empty() { dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default() } else { dist.distvname.clone() };
        let source = Dist { dir: dist.dir.clone().or_else(|| Some(dir.clone())), ..dist.clone() };
        self.open_dist_log(&mut w.job, if dist.dir.is_some() || dist.git.is_some() || dist.pathname.is_some() || !dist.uris.is_empty() { &dist } else { &source }, &name);
        let job = &mut w.job;
        if let Some(a) = self.pref(&dist) {
            self.announce_pref(job, &dist, &a);
            if !a.patches.is_empty() {
                job.chat(&format!("Applying {} patch(es) from distroprefs {}\n", a.patches.len(), a.label));
                if let Err(e) = crate::distroprefs::apply_patches(&a, &dir, &|s| self.log.log(s)) {
                    job.fail(&format!("{e} to {} (distroprefs {}). See {} for details.", dist.distvname, a.label, self.log.current_path().display()), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
        }
        job.chat(&format!("Entering {}\n", dir.display()));

        // cpanm --look: a shell in the unpacked distribution
        if self.opts.cmd == Cmd::Look {
            let Some(shell) = crate::platform::user_shell() else {
                job.fail("Can't look: SHELL isn't set", true);
                return Next::Done(w, DepOutcome::Failed);
            };
            job.diag(&format!("Entering {} with {shell}\n", dir.display()), true);
            crate::event::stop_live_line();
            let ok = crate::platform::run_interactive(std::process::Command::new(&shell).current_dir(&dir)).is_ok_and(|s| s.success());
            return Next::Done(w, if ok { DepOutcome::Satisfied } else { DepOutcome::Failed });
        }

        w.dist = Some(dist);
        w.dir = Some(dir);
        self.build_start(w)
    }

    // ---- artifact repository -----------------------------------------------------------

    /// The cpanfile's build options (configure_args, env) for this dist, when it has any:
    /// set on the module the dist is resolved for, on its main module (DBD::mysql for
    /// DBD-mysql), wherever it appears in the tree, or on a module pinned to this
    /// release by `dist`
    fn build_options(&self, dist: &Dist) -> Option<&crate::cpanfile::ModuleOptions> {
        let cf = self.picker.cpanfile.get()?;
        let pinned = |o: &crate::cpanfile::ModuleOptions| dist.pathname.is_some() && o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()) == dist.pathname;
        // a `url` or `git` dist: a directory or a checkout has no module or dist name to go by
        // before its META is read, so the source the cpanfile gives it names it
        let from = |o: &crate::cpanfile::ModuleOptions| {
            dist.asked.is_some() && o.url.as_deref().map(local_url) == dist.asked || dist.git.is_some() && o.git.is_some() && o.git == dist.git && o.git_ref == dist.git_ref
        };
        cf.options.iter().find(|(m, o)| o.build_key().is_some() && (dist.module.as_deref() == Some(m.as_str()) || m.replace("::", "-") == dist.dist || pinned(o) || from(o))).map(|(_, o)| o)
    }

    /// The artifact repository's owner directory for a build: the PAUSE id, or for a build
    /// that's no PAUSE release (a URL, a file, a directory, a git repository) `source_owner`'s
    /// name for where it's from; with `@KEY` when it was made with build options, so it
    /// never stands in for a plain one
    /// The owner directory of a PAUSE release's build (`store_owner` without a URL's
    /// variant)
    fn usual_owner(&self, dist: &Dist) -> String {
        match crate::distroprefs::build_key(self.build_options(dist), self.pref(dist).as_deref()) {
            Some(k) => format!("{}@{k}", dist.cpanid),
            None => dist.cpanid.clone(),
        }
    }

    fn store_owner(&self, dist: &Dist, cpanid: &str) -> String {
        let owner = if cpanid.is_empty() { source_owner(dist) } else { cpanid.to_string() };
        let keyed = |owner: &str| match crate::distroprefs::build_key(self.build_options(dist), self.pref(dist).as_deref()) {
            Some(k) => format!("{owner}@{k}"),
            None => owner.to_string(),
        };
        let usual = keyed(&owner);
        match self.url_variant(dist, &usual).filter(|_| !cpanid.is_empty()) {
            Some(got) => keyed(&format!("{owner}@url-{}", &got[..got.len().min(12)])),
            None => usual,
        }
    }

    /// A URL's archive that isn't the one the release's build (in `usual`) was made from:
    /// its sha256. It gets its own build, beside the release's, which says so in its
    /// install.json (`url_archive`): only that URL's archive is answered by it.
    fn url_variant(&self, dist: &Dist, usual: &str) -> Option<String> {
        let dir = crate::store::artifact_dir(&self.repo, usual, &dist.distvname).ok()?;
        if !dir.join("blib/meta/install.json").is_file() {
            return None;
        }
        let got = self.url_sha256(dist)??;
        crate::store::Artifact::load(&dir).is_ok_and(|a| a.sha256() != Some(got.as_str())).then_some(got)
    }

    /// The dist's URL, when it's named by one with a PAUSE path on a host that isn't
    /// public CPAN (`Dist::from_url`)
    fn named_url<'d>(&self, dist: &'d Dist) -> Option<&'d String> {
        dist.uris.first().filter(|u| dist.from_url && dist.pathname.is_some() && cache_namespace(u) != "cpan")
    }

    /// For a dist named by a URL with a PAUSE path on a host that isn't public CPAN
    /// (`Dist::from_url`): the sha256 of the archive there, fetched into the download cache
    /// when it isn't in it yet, so it's downloaded once. Another host may serve another
    /// archive under a release's name, so a build of that release is used only when it was
    /// made from these bytes. None: not such a dist. Some(None): the archive can't be had
    /// (the fetch step says why; a URL that failed isn't asked again here). Asked only
    /// where there's a build to compare with, so a dist that's built anyway is fetched by
    /// its fetch step alone. Once the dist is fetched, the hash is that archive's
    /// (`Dist::sha256`). Offline (`--cached`) nothing is downloaded: the archive in
    /// vendor/cache or the download cache is the one.
    fn url_sha256(&self, dist: &Dist) -> Option<Option<String>> {
        let uri = self.named_url(dist)?;
        if let Some(h) = &dist.sha256 {
            return Some(Some(h.clone()));
        }
        if let Some(Ok(file)) = crate::http::file_url_path(uri) {
            return Some(archive_sha256(&file));
        }
        if offline() {
            return Some(offline_archive(uri, dist.pathname.as_deref().unwrap_or_default()).and_then(|f| archive_sha256(&f)));
        }
        let Some(c) = self.cache_entry(dist, uri) else { return Some(None) };
        if !std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
            static FAILED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
            let failed = FAILED.get_or_init(Default::default);
            if failed.lock().unwrap().contains(uri.as_str()) {
                return Some(None);
            }
            if let Some(parent) = c.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = crate::atomic::temp_path(&c);
            let got = {
                let _g = self.fetch_sem.acquire();
                self.http.download(uri, &tmp)
            };
            if matches!(got, Ok(true)) {
                let _ = crate::platform::rename(&tmp, &c);
            } else {
                failed.lock().unwrap().insert(uri.clone());
            }
            let _ = std::fs::remove_file(&tmp);
        }
        Some(archive_sha256(&c))
    }

    /// The distroprefs document for this dist (CPAN.pm's, for a CPAN release): the first
    /// that matches its PAUSE path and main module, on this perl
    fn pref(&self, dist: &Dist) -> Option<std::sync::Arc<crate::distroprefs::Applied>> {
        if dist.dir.is_some() {
            return None;
        }
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref(), self.opts.prefs_dirs.as_deref(), &self.opts.settings);
        for w in prefs.take_load_warnings() {
            self.log.diag(&format!("! {w}\n"), true);
        }
        prefs.for_pathname(dist.pathname.as_deref(), &self.perl)
    }

    /// Say that a build follows a distroprefs document (it depends on the user's own
    /// files), with its notes, and once per document what caravan ignores in it
    fn announce_pref(&self, job: &mut Job, dist: &Dist, a: &crate::distroprefs::Applied) {
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref(), self.opts.prefs_dirs.as_deref(), &self.opts.settings);
        job.diag(&format!("Applying distroprefs {} to {}\n", a.label, dist.distvname), true);
        for n in &a.notes {
            job.diag(&format!("  {}\n", n.trim_end().replace('\n', "\n  ")), true);
        }
        if !a.unsupported.is_empty() && prefs.once(&a.label) {
            job.diag(&format!("! distroprefs {}: caravan ignores {}\n", a.label, a.unsupported.join(", ")), true);
        }
    }

    /// A build of this dist may be an artifact already in the artifact repository: a CPAN
    /// release, not a forced rebuild, nor a look (a fresh unpack)
    fn reuses_artifact(&self, dist: &Dist) -> bool {
        !self.opts.rebuild && self.opts.cmd != Cmd::Look && !dist.distvname.is_empty() && dist.source == Source::Cpan
    }

    /// The dist's build lock, for a CPAN release built into the artifact
    /// repository. Held while this job fetches, configures, builds and imports the dist,
    /// and let go while it waits for anything else (its dependencies), so two processes
    /// never wait on each other. Err with the dist's name when another process holds it:
    /// the task looks again in a while, holding no thread meanwhile.
    fn lock_build(&self, dist: &Dist) -> Result<Option<crate::store::BuildLock>, String> {
        let repo = &self.repo;
        // a look unpacks the release for its shell and never publishes a build: no lock,
        // or a `caravan lib install` of it (from that shell, too) would wait for the shell
        if dist.distvname.is_empty() || dist.source != Source::Cpan || self.opts.cmd == Cmd::Look {
            return Ok(None);
        }
        let Ok(path) = crate::store::BuildLock::path(repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname).map_err(|e| self.log.log(&format!("-> no build lock: {e}\n"))) else {
            return Ok(None);
        };
        self.take_build_lock(&path, &dist.distvname)
    }

    fn take_build_lock(&self, path: &Path, name: &str) -> Result<Option<crate::store::BuildLock>, String> {
        match crate::store::BuildLock::take(path, name, false) {
            Ok(Some(l)) => Ok(Some(l)),
            Ok(None) => Err(name.to_string()),
            Err(e) => {
                // building without the lock is safe: `import` swaps a build in atomically,
                // and the first copy wins unless this one replaces it (a forced rebuild, a
                // changed archive, a build the lock turned down)
                self.log.log(&format!("-> can't lock {}: {e}\n", path.display()));
                Ok(None)
            }
        }
    }

    fn prebuilt(&self, dist: &Dist) -> Option<PathBuf> {
        if let Some(dir) = &dist.prebuilt {
            return Some(dir.clone()).filter(|d| self.passes_lock(d, dist));
        }
        if !self.reuses_artifact(dist) {
            return None;
        }
        let dir = crate::store::artifact_dir(&self.repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname).ok()?;
        dir.join("blib/meta/install.json").is_file().then_some(dir).filter(|d| self.passes_lock(d, dist) && self.built_from_url_archive(d, dist))
    }

    /// A dist named by a URL off public CPAN: whether the build at `dir` was made from the
    /// archive at that URL (`url_sha256`). True for any other dist.
    fn built_from_url_archive(&self, dir: &Path, dist: &Dist) -> bool {
        match self.url_sha256(dist) {
            None => true,
            Some(None) => false,
            Some(Some(got)) => crate::store::Artifact::load(dir).is_ok_and(|a| a.sha256() == Some(got.as_str())),
        }
    }

    /// The main CLI with package indexes: whether a build in the artifact
    /// repository may be used as it is, against cpanfile.snapshot.sha256, before a build that
    /// needs it gets it on PERL5LIB. Built from the archive the lock hashes (one built before
    /// caravan recorded hashes: by the archive in the download cache, as the project's check
    /// after the install has it), or, with the hashes required (--frozen, more than one
    /// index), from one it has a hash for. One that doesn't pass is built again from a
    /// download, which is checked, and that build replaces it (`import`). A build from no
    /// PAUSE release (git, a directory) isn't locked by hash. Without indexes, the lock isn't
    /// looked at here: the project's check after the install does it. With `signatures`,
    /// a build whose archive the lock doesn't have must be of one PAUSE signed.
    fn passes_lock(&self, dir: &Path, dist: &Dist) -> bool {
        if !self.checks.vets_builds() {
            return true;
        }
        // turned down once: still, until another build replaces it (a new stamp). The
        // archive its rebuild downloads says nothing about the bytes it was built from
        let stamp = crate::store::artifact_stamp(dir);
        if self.rejected.lock().unwrap().get(dir).is_some_and(|s| *s == stamp) {
            return false;
        }
        let ok = self.passes_lock_now(dir, dist);
        if !ok {
            self.rejected.lock().unwrap().insert(dir.to_path_buf(), stamp);
        }
        ok
    }

    fn passes_signature(&self, dir: &Path, dist: &Dist) -> bool {
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        // the lock decides, now: the project's check comes after a build may have loaded this one
        if let Some(want) = self.checks.locked_hash(a.pathname()) {
            return a.sha256().is_none_or(|got| got == want);
        }
        let hash = a.sha256().map(String::from).or_else(|| dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()).and_then(|f| archive_sha256(&f)));
        match crate::pause::check_build(&self.http, &self.cache_dir, &a, hash.as_deref(), self.checks.only_public) {
            Err(e) => {
                self.log.log(&format!("-> not using the build of {}: {}\n", a.distname(), e.why));
                false
            }
            Ok(()) => true,
        }
    }

    fn passes_lock_now(&self, dir: &Path, dist: &Dist) -> bool {
        if self.checks.signatures && !self.passes_signature(dir, dist) {
            return false;
        }
        if !self.checks.cached_builds {
            return true;
        }
        let required = self.checks.require_hashes;
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        let Some(want) = self.checks.locked_hash(a.pathname()) else { return !required };
        match a.sha256() {
            Some(got) => got == want,
            // an older build: the archive it was made from, if the download cache has it
            None => match dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()) {
                Some(f) => crate::perls::sha256_file(&f).is_ok_and(|got| &got == want),
                None => !required,
            },
        }
    }

    /// The dist is built already (`dir`, in the artifact repository): install what it needs
    /// at run time, then use it
    fn prebuilt_start(&self, mut w: Box<Work>, dir: PathBuf) -> Next {
        w.job.emit(&Event::UsingArtifact { dir: &dir });
        let meta = crate::store::load_meta(&dir).unwrap_or_default();
        let distvname = w.dist.as_ref().map(|d| d.distvname.clone()).unwrap_or_default();
        // it's built: what its users need is its runtime dependencies, not its build ones
        // (a target's with the features asked for, as when it's built here)
        let deps = match meta.effective_prereqs(&self.features_for(&meta, w.depth)).and_then(|p| deps_from_prereqs(&p, &["runtime"], &self.opts.install_types)) {
            Ok(d) => d,
            Err(e) => {
                w.job.fail(&format!("{distvname}: {e}"), true);
                return Next::Done(w, DepOutcome::Failed);
            }
        };
        w.prebuilt = Some(dir);
        self.deps_await(w, &distvname, deps, false, Engine::prebuilt_done)
    }

    fn prebuilt_done(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(distvname)) = (w.prebuilt.take(), w.dist.as_ref().map(|d| d.distvname.clone())) else { return Next::Done(w, DepOutcome::Failed) };
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let job = &mut w.job;
        job.emit(&Event::Finished { dist: &distvname, how: Done::Prebuilt });
        self.artifacts.lock().unwrap().push(dir.clone());
        self.record_closure(&dir, job);
        Next::Done(w, DepOutcome::Artifact(dir))
    }

    fn record_closure(&self, artifact: &Path, job: &Job) {
        let mut c = vec![artifact.to_path_buf()];
        c.extend(job.closure.iter().filter(|p| p.as_path() != artifact).cloned());
        self.closures.lock().unwrap().insert(artifact.to_path_buf(), c);
        let e = job.providers.iter().filter(|r| r.to.as_deref() != Some(artifact)).cloned().collect();
        self.edges.lock().unwrap().insert(artifact.to_path_buf(), e);
    }

    /// What the run resolved, as the project's resolver records its walk: the builds, what
    /// each of their dependencies resolved to with the phases that ask for it, and the
    /// targets as the roots.
    pub fn graph(&self, report: &BuildReport) -> crate::resolve::GraphRec {
        let roots = report.roots.iter().filter_map(|(m, o)| match o {
            DepOutcome::Artifact(p) => Some(crate::resolve::Resolved { module: m.clone(), req: String::new(), phases: 0, to: Some(p.clone()) }),
            _ => None,
        });
        crate::resolve::GraphRec::from_builds(&self.artifacts(), &self.edges.lock().unwrap(), roots)
    }

    /// Count a module in perl's own lib as core only at `core`'s version: a project's core
    /// floor (`requires 'perl'`), the list its resolver goes by (`App::core`)
    pub fn set_core_floor(&mut self, core: crate::perl::CoreList) {
        self.picker.set_core(core);
    }

    pub fn set_core_substitutes(&mut self, modules: HashMap<String, String>) {
        self.core_substitutes = modules;
    }

    /// What the project's resolver knows before a `build`: every requirement its walk
    /// merged (the cpanfile's, those of the builds it picked, and the constraints that narrow
    /// a module without asking for it), so each lookup sees them from the start; and the
    /// build it picked for each module, which is used as it is while it fits what's wanted
    /// (global merge only)
    pub fn seed(&self, wanted: &Requirements, picks: HashMap<String, (PathBuf, String)>) {
        let mut st = self.state.lock().unwrap();
        for (m, r) in &wanted.map {
            st.work.want(m, Some(r));
        }
        self.picker.seed(picks);
    }

    /// An in-memory index searched first, as `--mirror-index` would be (a snapshot's pins);
    /// `name` is what the log calls it.
    pub fn set_local_index(&mut self, name: &str, index: PackagesIndex) {
        self.opts.mirror_index = Some(name.to_string());
        self.picker.set_local_index(name, index);
    }

    /// Set before the run: nothing is checked without it
    pub fn set_checks(&mut self, checks: ArchiveChecks) {
        self.checks = checks;
    }

    /// What failed so far; `perl_too_new` is the picker's
    pub fn failures(&self) -> Failures {
        Failures { perl_too_new: self.picker.perl_too_new(), ..self.failures.lock().unwrap().clone() }
    }

    /// Distributions built (not reused) in this run
    pub fn built_count(&self) -> usize {
        self.built_dists.load(Ordering::SeqCst)
    }

    /// The project cpanfile's per-module options (dist/url/mirror) for every dependency.
    pub fn set_cpanfile_options(&self, cf: CpanFile) {
        let _ = self.picker.cpanfile.set(cf);
    }

    /// `caravan lib installdeps`: the run's graph with the target directories' requirements
    /// as its roots (their configure, build, test, runtime and, with --with-develop, develop
    /// ones), not the directories
    pub fn installdeps_graph(&self) -> crate::resolve::GraphRec {
        let roots = self.installdeps_roots.lock().unwrap().clone();
        crate::resolve::GraphRec::from_builds(&self.artifacts(), &self.edges.lock().unwrap(), roots.into_iter())
    }

    /// `caravan lib installdeps`, a target (depth 0): its requirements are installed, it isn't
    fn installdeps_root(&self, depth: usize) -> bool {
        self.opts.installdeps && depth == 0
    }

    /// The cpanfile a target directory's requirements come from: with `caravan lib installdeps`,
    /// the one named or the one in it; with `--dry-run`, the one in it
    fn root_cpanfile(&self, dir: &Path, depth: usize) -> Option<PathBuf> {
        let named = self.installdeps_root(depth).then(|| self.opts.installdeps_cpanfile.clone()).flatten();
        let cf = named.unwrap_or_else(|| dir.join("cpanfile"));
        (self.opts.scandeps || self.installdeps_root(depth)).then_some(cf).filter(|cf| cf.exists())
    }

    /// Artifacts built or used in this run.
    pub fn artifacts(&self) -> Vec<PathBuf> {
        self.artifacts.lock().unwrap().clone()
    }

    pub fn perl(&self) -> &Perl {
        &self.perl
    }

    // ---- module checks ----------------------------------------------------------

    /// What the run has of a module without building it, and the version it counts at:
    /// the answer to "is it there already". What the run built isn't asked here: a build
    /// goes to the artifact repository or into the lib, and a module with a task is that
    /// task's to answer (`req_poll`). Two things are read from disk, in @INC's order:
    ///
    /// - the lib the run installs into (cpanm's local::lib or site lib, `-L DIR`'s lib,
    ///   perl's whole @INC for an install that isn't self-contained). Other tools install
    ///   there too, so no record of caravan's stands for it; a module counts at the version
    ///   its file has.
    /// - whether perl's own lib has the module's file. Where a core list decides
    ///   (`Picker::core`), the version is the list's and the file isn't read; but a perl
    ///   can ship without modules its Module::CoreList names (a distribution's minimal
    ///   perl package), and those are installed like any other.
    fn have(&self, module: &str) -> CoreCount {
        let rel = format!("{}.pm", module.replace("::", "/"));
        let hit = self.search_inc.iter().filter(|d| !d.is_empty()).find_map(|d| {
            let file = format!("{}/{rel}", d.trim_end_matches('/'));
            Path::new(&file).is_file().then_some((d, file))
        });
        let Some((dir, file)) = hit else {
            return CoreCount::Absent;
        };
        // a pure-Perl lib install: what's in the lib's arch directory is a compiled build's
        // (ExtUtils::Install puts a dist's modules there when it has anything in blib/arch)
        if self.opts.pure_perl
            && self.opts.replace_compiled
            && let Some(f) = &self.opts.final_lib
            && Path::new(dir) == Path::new(&format!("{f}/lib/perl5/{}", self.perl.archname))
        {
            return CoreCount::Absent;
        }
        if self.perl_lib_dirs.iter().any(|d| !d.is_empty() && file.starts_with(d.as_str()))
            && let Some(list) = self.core_list()
        {
            return crate::perl::core_count(module, list, self.checker.core().deprecated.contains(module));
        }
        match self.checker.find(module, std::slice::from_ref(dir), &self.perl_lib_dirs) {
            Ok(Some(found)) => found.count(),
            _ => CoreCount::Absent,
        }
    }

    /// The list core is counted by (`Picker::core`): the one the run was given, else for a
    /// self-contained lib this perl's own. None: what's installed in perl's lib counts as
    /// it is (cpanm into this perl's @INC).
    fn core_list(&self) -> Option<&crate::perl::CoreList> {
        if self.opts.self_contained { Some(self.picker.core_or(|| self.checker.core().clone())) } else { self.picker.core() }
    }

    /// cpanm's check_module: (satisfied?, installed version)
    fn check_module(&self, module: &str, want: &str) -> (bool, Option<String>) {
        let (version, deprecated) = match self.have(module) {
            CoreCount::Absent => return (false, None),
            CoreCount::Version(v) => (v, false),
            CoreCount::Deprecated(v) => (v, true),
        };
        if deprecated {
            return (false, Some(version.unwrap_or_else(|| "undef".into())));
        }
        let vstr = version.clone().unwrap_or_else(|| "undef".into());
        if satisfy_version(version.as_deref().unwrap_or("0"), want) {
            (true, Some(vstr))
        } else {
            (false, version)
        }
    }

    fn should_install(&self, job: &mut Job, module: &str, ver: &str) -> bool {
        if let Some(v) = self.core_substitutes.get(module).filter(|v| satisfy_version(if v.is_empty() { "0" } else { v }, ver)) {
            job.chat(&format!("Checking if you have {module} {ver} ... Yes (core {v})\n"));
            return false;
        }
        let (ok, local) = self.check_module(module, ver);
        let how = if ok {
            format!("Yes ({})", local.unwrap_or_default())
        } else if let Some(l) = local {
            format!("No ({})", unsatisfy_how(&l, ver))
        } else {
            "No".into()
        };
        job.chat(&format!("Checking if you have {module} {ver} ... {how}\n"));
        !ok
    }

    fn check_perl_version(&self, want: &str) -> bool {
        satisfy_version(&self.perl.version, want)
    }

    // ---- dependencies -----------------------------------------------------------

    /// Install `deps` for the task, then go on with `then`, which finds in `deps_ok`
    /// whether they all installed (when not, the bailout is already said)
    fn deps_await(&self, mut w: Box<Work>, target: &str, deps: Vec<Dep>, urgent: bool, then: Cont) -> Next {
        let dw = self.deps_begin(&mut w.job, w.id, w.depth, target, deps, urgent, then);
        w.wait = Some(dw);
        self.deps_poll(w)
    }

    /// The dependencies among `deps` that need installing (cpanm's install_deps), started:
    /// all at once, or the first of them with `-j1`. `urgent`: the dist can't configure
    /// without them, so they go first.
    #[allow(clippy::too_many_arguments)]
    fn deps_begin(&self, job: &mut Job, id: TaskId, depth: usize, target: &str, deps: Vec<Dep>, urgent: bool, then: Cont) -> DepWait {
        let mut install: Vec<&Dep> = vec![];
        let mut seen = HashSet::new();
        let mut fail = vec![];
        for dep in &deps {
            if seen.contains(&dep.module) {
                continue;
            }
            if dep.module == "perl" {
                if dep.is_requirement() && !self.check_perl_version(&dep.version) {
                    // outside a project, said as the install goes, as cpanm says it: a project
                    // names the perl requirement when the run stops (`explain_perl_too_new_releases`)
                    // once a version: a cpanfile's `requires 'perl'` is merged into every
                    // dependency's, as cpanm merges it
                    let mut failures = self.failures.lock().unwrap();
                    if !failures.perl_needed.values().any(|v| *v == dep.version) {
                        job.diag(&format!("Needs perl {}, you have {}\n", dep.version, self.perl.version), !self.opts.project);
                    }
                    fail.push("perl".to_string());
                    failures.perl_needed.insert(target.to_string(), dep.version.clone());
                }
            } else if self.should_install(job, &dep.module, &dep.version) {
                install.push(dep);
                seen.insert(dep.module.clone());
            }
        }

        if !install.is_empty() {
            // cpanm prints this unless --quiet; caravan shows it with --verbose (the main CLI's -v), since
            // most dependencies come from the artifact repository and the line is mostly noise
            job.detail(&format!("==> Found dependencies: {}\n", install.iter().map(|d| d.module.as_str()).collect::<Vec<_>>().join(", ")));
        }

        // this job's build lock isn't held while it waits for others (one of them may be
        // waiting for it, in another process)
        let held = if install.is_empty() { None } else { job.build_lock.take().map(|l| l.release()) };
        let mut reqs: Vec<DepReq> = install.iter().map(|d| DepReq::new(&d.module, Some(&d.version), Some(d))).collect();
        let sequential = reqs.len() == 1 || self.opts.jobs == 1;
        let urgent = !self.opts.settings.disabled("config-first") && (urgent || self.is_urgent());
        self.reqs_poll(&mut reqs, Some(id), depth + 1, urgent, sequential);
        DepWait { reqs, fail, sequential, urgent, held, announced: false, unlock: false, job: None, target: target.to_string(), then }
    }

    /// The task's dependencies are done, or some are: wait for the rest, then take the
    /// build lock again and go on
    fn deps_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut dw) = w.wait.take() else { return Next::Done(w, DepOutcome::Failed) };
        let pending = self.reqs_poll(&mut dw.reqs, Some(w.id), w.depth + 1, dw.urgent, dw.sequential);
        if !pending.is_empty() {
            if dw.unlock {
                w.job.build_lock = None;
            }
            w.wait = Some(dw);
            return Next::Wait(w, pending, Engine::deps_poll);
        }
        if let Some((path, name)) = dw.held.take() {
            match self.take_build_lock(&path, &name) {
                Ok(lock) => w.job.build_lock = lock,
                // another process took it meanwhile: it's building the dist
                Err(_) => {
                    if !std::mem::replace(&mut dw.announced, true) {
                        w.job.emit(&Event::WaitingForBuild { dist: &name });
                    }
                    dw.held = Some((path, name));
                    w.wait = Some(dw);
                    return Next::Later(w, sched::LOCK_POLL, Engine::deps_poll);
                }
            }
        }
        let mut own = dw.job.take();
        let job = own.as_mut().unwrap_or(&mut w.job);
        let (ok, fail) = self.deps_finish(job, &dw);
        if !ok {
            job.fail(&format!("Installing the dependencies failed: {}", fail.join(", ")), true);
            job.fail(&format!("Bailing out the installation for {}.", dw.target), true);
            self.failures.lock().unwrap().bailed.insert(dw.target.clone(), fail);
        }
        // what was installed for another job of the task (the requirements that install
        // alongside its build) is the task's
        if let Some(own) = own {
            for p in own.closure {
                if !w.job.closure.contains(&p) {
                    w.job.closure.push(p);
                }
            }
            w.job.providers.extend(own.providers);
        }
        w.deps_ok = ok;
        (dw.then)(self, w)
    }

    /// Whether the dependencies installed, and what didn't
    fn deps_finish(&self, job: &mut Job, dw: &DepWait) -> (bool, Vec<String>) {
        let mut fail = dw.fail.clone();
        if self.opts.scandeps {
            // `caravan lib install --dry-run` fails as the install would: a required module that
            // can't be found, or the perl a dist needs (nothing installed, so the outcomes decide)
            for r in &dw.reqs {
                if let Some(dep) = &r.dep
                    && dep.is_requirement()
                    && !r.outcome().ok()
                {
                    fail.push(format!("{} failed", dep.module));
                }
            }
            return (fail.is_empty(), fail);
        }
        // nothing was installed anywhere: the outcomes are the answer
        let closures = self.closures.lock().unwrap();
        for r in &dw.reqs {
            if let DepOutcome::Artifact(p) = r.outcome() {
                for a in closures.get(&p).map(|c| c.as_slice()).unwrap_or(std::slice::from_ref(&p)) {
                    if !job.closure.contains(a) {
                        job.closure.push(a.clone());
                    }
                }
            }
        }
        drop(closures);
        for r in &dw.reqs {
            let Some(dep) = &r.dep else { continue };
            let o = r.outcome();
            let to = match &o {
                DepOutcome::Artifact(p) => Some(Some(p.clone())),
                DepOutcome::Satisfied => Some(None),
                DepOutcome::Failed => None,
            };
            if let Some(to) = to {
                job.providers.push(crate::resolve::Resolved { module: dep.module.clone(), req: dep.requires_version().to_string(), phases: dep.phases, to });
            }
            if dep.is_requirement() && !o.ok() {
                fail.push(format!("{} failed", dep.module));
            }
        }
        (fail.is_empty(), fail)
    }

    fn features_for(&self, meta: &Meta, depth: usize) -> Vec<String> {
        self.features_from(&meta.features, depth)
    }

    fn features_from(&self, features: &[crate::meta::Feature], depth: usize) -> Vec<String> {
        features
            .iter()
            .filter(|f| {
                if depth == 0 {
                    if let Some(v) = self.opts.features.get(&f.name) {
                        return *v;
                    }
                    if self.opts.features.get("__all").copied().unwrap_or(false) {
                        return true;
                    }
                }
                false
            })
            .map(|f| f.name.clone())
            .collect()
    }

    /// Menlo's merge_with_cpanfile: the root cpanfile's requirements and options apply to
    /// every dependency found later.
    fn merge_with_cpanfile(&self, deps: &mut [Dep], is_cpanfile: bool) {
        if !is_cpanfile
            && let Some(reqs) = self.cpanfile_requirements.lock().unwrap().as_mut() {
                for d in deps.iter_mut() {
                    d.merge_with(reqs);
                }
            }
        if let Some(cf) = self.picker.cpanfile.get() {
            for d in deps.iter_mut() {
                if let Some(o) = cf.options_for(&d.module) {
                    if o.dist.is_some() {
                        d.dist = o.dist.clone();
                    }
                    if o.mirror.is_some() {
                        d.mirror = o.mirror.clone();
                    }
                    if o.url.is_some() {
                        d.url = o.url.clone();
                    }
                    if o.git.is_some() {
                        d.git = o.git.clone();
                        d.git_ref = o.git_ref.clone();
                    }
                }
            }
        }
    }

    /// The dist is unpacked (cpanm's build_stuff). The requirements a static META declares
    /// (`dynamic_config: 0`, so they're exactly what MYMETA will say) start at once: they
    /// configure and build while this dist does, and a long build deep in the tree
    /// (Net-SSLeay under LWP-Protocol-https) starts before the dists above it have
    /// configured. The dependency step then finds them done or in progress
    /// ("Already tried").
    fn build_start(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), id, depth) = (w.dir.clone(), w.id, w.depth) else { return Next::Done(w, DepOutcome::Failed) };
        let xs = compiles_c(&dir);
        // with long-first off, nothing is measured: C builds are estimated by the mean alone,
        // and none is long
        let c_kb = if xs && !self.opts.settings.disabled("long-first") { c_source_kb(&dir) } else { 0 };
        self.state.lock().unwrap().builds.insert(id, BuildNode { xs, c_kb, ..Default::default() });
        self.queue_requirements(&dir);
        let early = self.opts.notest
            && self.opts.jobs > 1
            && self.opts.cmd == Cmd::Install
            && !self.opts.scandeps
            && !self.opts.settings.disabled("static-early");
        let meta = if early { Meta::load_first(&dir, &["META.json", "META.yml"]).map(|(_, m)| m).filter(|m| m.dynamic_config == Some(false)) } else { None };
        // one its requirements can't be merged for goes the usual way, which fails it once
        if let Some(meta) = meta
            && let Ok(mut deps) = meta.effective_prereqs(&self.features_for(&meta, depth)).and_then(|p| deps_from_prereqs(&p, &["build", "runtime"], &self.opts.install_types))
        {
            self.merge_with_cpanfile(&mut deps, false);
            let urgent = self.is_urgent();
            for dep in deps.iter().filter(|d| d.is_requirement() && d.module != "perl") {
                if self.should_install(&mut w.job, &dep.module, &dep.version) {
                    self.start_ahead(dep, depth + 1, Some(id), urgent);
                }
            }
        }
        self.build_prepare(w)
    }

    /// What the dist needs before it can configure
    fn build_prepare(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist)) = (w.dir.clone(), w.dist.clone()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let depth = w.depth;
        let job = &mut w.job;
        let build_opts = self.build_options(dist);
        if let Some(o) = build_opts {
            job.configure_args = o.configure_args.clone();
            job.build_env = o.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            job.chat(&format!("Building with the cpanfile's options: {}\n", o.build_options_json()));
        }
        job.pref = self.pref(dist);
        let (meta, has_meta) = match Meta::load_first(dir, &["META.json", "META.yml"]) {
            Some((file, m)) => {
                job.chat(&format!("Checking configure dependencies from {file}\n"));
                (m, true)
            }
            None => {
                let mut m = Meta::default();
                if !dist.dist.is_empty() && !dist.version.is_empty() {
                    job.chat("META.yml/json not found. Creating skeleton for it.\n");
                    m.name = dist.dist.clone();
                    m.version = dist.version.clone();
                }
                (m, false)
            }
        };

        let features = self.features_for(&meta, depth);

        let cpanfile_root = self.root_cpanfile(dir, depth).is_some();
        // configure_args go to a Makefile.PL, which a static install doesn't run
        let static_install = build_opts.is_none() && !job.pref.as_ref().is_some_and(|a| a.changes_build()) && !self.opts.settings.disabled("static") && has_meta && !cpanfile_root && !self.installdeps_root(depth) && !self.opts.scandeps && crate::platform::unsupported("static install").is_none() && crate::static_install::opts_in(dir, &meta);
        let mut config_deps = if has_meta {
            match meta.effective_prereqs(&features).and_then(|p| deps_from_prereqs(&p, &["configure"], &self.opts.install_types)) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
        } else {
            vec![]
        };
        if dir.join("Build.PL").exists() && config_deps.is_empty() {
            config_deps.push(Dep::new("Module::Build", "0.38", "requires").on(crate::store::phase::CONFIGURE));
        }
        if let Some(a) = &job.pref {
            for (_, m, v) in a.depends.iter().filter(|(p, _, _)| *p == "configure") {
                config_deps.retain(|d| &d.module != m);
                config_deps.push(Dep::new(m, v, "requires").on(crate::store::phase::CONFIGURE));
            }
        }
        self.merge_with_cpanfile(&mut config_deps, false);
        upgrade_toolchain(&mut config_deps);

        let target = if !meta.name.is_empty() { format!("{}-{}", meta.name, meta.version) } else { dir.display().to_string() };

        let no_dynamic = meta.dynamic_config == Some(false);
        let skip_configure = static_install || (no_dynamic && self.opts.scandeps);
        // a static install needs no configure deps, but a project's snapshot pins them (as
        // Carmel's does): build them into the artifact repository anyway, so the snapshot is the same
        // whether or not this dist happened to install statically. Nothing here needs
        // them: no one waits for them, and the run ends when they're done
        if static_install && self.opts.project {
            for d in config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl") {
                if self.should_install(job, &d.module, &d.version) {
                    self.start_ahead(d, 1, None, false);
                }
            }
        }
        w.build = Some(Box::new(Build {
            meta,
            static_install,
            skip_configure,
            config_deps: config_deps.clone(),
            target: target.clone(),
            state: ConfigureState::default(),
            provides: None,
            meta_name: String::new(),
            meta_version: String::new(),
            distname: String::new(),
            later_deps: vec![],
            later: None,
            built: None,
        }));
        if skip_configure {
            w.deps_ok = true;
            return self.build_configure(w);
        }
        // a dist waits on these before it can configure: they go first
        self.deps_await(w, &target, config_deps, true, Engine::build_configure)
    }

    /// The configure requirements are there: configure
    fn build_configure(&self, mut w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let (Some(dir), Some(b)) = (w.dir.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        crate::trace::mark(|| format!("configurable {}", trace_name(&dir)));
        if !b.static_install {
            return Next::Cpu(w, StepKind::Configure, Engine::build_configure_run);
        }
        w.job.chat("Distribution opts in x_static_install: 1\n");
        w.job.start(Step::Configure(b.target.clone()));
        let ok = crate::static_install::write_mymeta(&dir);
        w.job.ok(if ok { "OK" } else { "N/A" });
        b.state = ConfigureState { configured: true, configured_ok: ok, use_module_build: false, cpanfile: None, na: None };
        self.build_deps(w)
    }

    /// Makefile.PL or Build.PL, holding a build slot
    fn build_configure_run(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        let job = &mut w.job;
        job.start(Step::Configure(b.target.clone()));
        // `caravan lib installdeps`: where its requirements come from, and a script of the
        // user's that runs in their checkout, said before it runs
        if self.installdeps_root(w.depth) {
            job.diag(&installdeps_source(&dir, &w.module, self.root_cpanfile(&dir, w.depth).as_deref()), true);
        }
        let st = self.configure_this(job, &dist, &dir, &b.meta, w.depth);
        if !st.configured_ok {
            job.record_failure(&format!("Configuring {}", b.target));
            // `caravan lib installdeps`: its requirements aren't known (a MYMETA left by an
            // earlier run isn't them)
            if self.installdeps_root(w.depth) {
                if st.cpanfile.is_none() {
                    let log = self.log.current_path();
                    let msg = match &st.na {
                        Some(d) => d.message(&b.target, " Its requirements aren't known.", &log),
                        None => format!("Configuring {} failed, so its requirements aren't known. See {} for details.", b.target, log.display()),
                    };
                    job.fail(&msg, true);
                }
                return Next::Done(w, DepOutcome::Failed);
            }
        }
        if st.configured_ok
            && let Some(a) = &job.pref
            && let Err(e) = crate::distroprefs::add_depends(a, &dir)
        {
            job.fail(&format!("Adding the depends of distroprefs {} to MYMETA.json failed: {e}", a.label), false);
        }
        job.ok(if st.configured_ok { "OK" } else { "N/A" });
        b.state = st;
        Next::Go(w, Engine::build_deps)
    }

    /// Configured: what MYMETA says the dist needs to build, test and run
    fn build_deps(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(mut b)) = (w.dir.clone(), w.dist.clone(), w.build.take()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let (id, depth) = (w.id, w.depth);
        let stuff = w.module.clone();
        let stuff = stuff.as_str();
        let job = &mut w.job;
        // provides, as cpanm does it: after configure, before the build generates files
        // (an artifact needs them whatever its source: they're how it's found again)
        b.provides = Some(self.provides_for(dir, &b.meta));

        // a dry run's plan (`--format plan`) has the test requirements only with tests on, as
        // the install would
        // `caravan lib installdeps`: the target's test requirements even without tests, as cpanm
        // --installdeps has them, and its develop ones with --with-develop
        let want_phases: Vec<&str> = if self.installdeps_root(depth) {
            let mut p = vec!["build", "test", "runtime"];
            if self.opts.with_develop {
                p.push("develop");
            }
            p
        } else if self.opts.notest {
            vec!["build", "runtime"]
        } else {
            vec!["build", "test", "runtime"]
        };

        // `caravan lib installdeps`: a script that ran but wrote no MYMETA left its
        // requirements unknown, not empty
        if self.installdeps_root(depth) && b.state.cpanfile.is_none() && !["MYMETA.json", "MYMETA.yml"].iter().any(|f| dir.join(f).is_file()) {
            job.fail(&format!("Configuring {} wrote no MYMETA.json, so its requirements aren't known. Its toolchain is too old?", b.target), true);
            w.build = Some(b);
            return Next::Done(w, DepOutcome::Failed);
        }
        let mut deps = match &b.state.cpanfile {
            Some(cf) => {
                let feats = self.features_from(&cf.features, depth);
                // a conflict in the cpanfile, between a feature and the rest or between
                // phases, fails as CPAN::Meta::Requirements croaks in cpanm
                let prereqs = match cf.prereqs_with(&feats) {
                    Ok(p) => p,
                    Err(e) => {
                        job.fail(&format!("{e:#}"), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                };
                let reqs = match prereqs.merged_requirements(&want_phases, "requires", Some("the cpanfile")) {
                    Ok(r) => r,
                    Err(e) => {
                        job.fail(&e, true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                };
                *self.cpanfile_requirements.lock().unwrap() = Some(reqs);
                // the cpanfile's requires merged above; its recommends and suggests here
                match deps_from_prereqs(&prereqs, &want_phases, &self.opts.install_types) {
                    Ok(d) => d,
                    Err(e) => {
                        job.fail(&format!("the cpanfile: {e}"), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                }
            }
            // a dry run's dist whose configure failed: the plan is its META's requirements,
            // not a MYMETA the failed Makefile.PL may have left half written
            None if self.opts.scandeps && !b.state.configured_ok && !b.skip_configure => {
                let feats = self.features_for(&b.meta, depth);
                match b.meta.effective_prereqs(&feats).and_then(|p| deps_from_prereqs(&p, &want_phases, &self.opts.install_types)) {
                    Ok(d) => d,
                    Err(e) => {
                        job.fail(&format!("{}: {e}", dist.distvname), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                }
            }
            // a configure script that failed or said N/A is reported as such when the build
            // doesn't start
            None => match self.find_prereqs(job, dir, &b.meta, depth, &want_phases, b.skip_configure || !(b.state.configured && !b.state.configured_ok)) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            },
        };
        if stuff.len() > 8 && stuff.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("Bundle::")) {
            deps.extend(bundle_deps(dir, stuff));
        }
        self.merge_with_cpanfile(&mut deps, b.state.cpanfile.is_some());
        if b.static_install && !self.opts.notest {
            // the static test runner uses TAP::Harness (cpanm adds this dependency too)
            deps.push(Dep::new("TAP::Harness::Env", "0", "requires").on(crate::store::phase::TEST));
        }
        b.meta_name = b.meta.name.clone();
        b.meta_version = b.meta.version.clone();
        if let Some((_, m)) = Meta::load_first(dir, &["MYMETA.json", "MYMETA.yml"])
            && !m.name.is_empty()
        {
            b.meta_name = m.name;
            b.meta_version = m.version;
        }
        if b.state.cpanfile.is_none() {
            self.drop_own_packages(job, dir, &b, &mut deps);
        }

        b.distname = if !b.meta_name.is_empty() { format!("{}-{}", b.meta_name, b.meta_version) } else { stuff.to_string() };

        if self.opts.scandeps {
            let name = if dist.distvname.is_empty() { b.distname.clone() } else { dist.distvname.clone() };
            let parent = self.task_parents.lock().unwrap().get(&id).copied();
            self.scan_nodes.lock().unwrap().push((id, parent, name, dist.pathname.clone()));
            if self.opts.scan_requirements {
                let reqs = b.config_deps.iter().chain(deps.iter()).filter(|d| d.module != "perl").cloned().collect();
                self.scan_reqs.lock().unwrap().insert(id, reqs);
            }
            if !b.state.configured_ok && !b.skip_configure {
                self.scan_unconfigured.lock().unwrap().insert(id);
            }
        }

        // an artifact without tests needs only its build requires to run make; the runtime
        // ones install alongside the build and must be done before the artifact is saved
        // (Moose's make would otherwise wait on Class::Load::XS's chain, which it doesn't use)
        let split = self.opts.notest
            && !self.installdeps_root(depth)
            && self.opts.jobs > 1
            && b.state.cpanfile.is_none()
            && !self.opts.scandeps
            && std::env::var_os("CARAVAN_NO_SPLIT_DEPS").is_none()
            && !self.opts.settings.disabled("split-deps");
        let deps = if split {
            // its phases merged above; the build phase's alone can't fail (nor warn again)
            let mut build = self.find_prereqs(job, dir, &b.meta, depth, &["build"], false).unwrap_or_default();
            self.merge_with_cpanfile(&mut build, false);
            let names: HashSet<String> = build.iter().map(|d| d.module.clone()).collect();
            let (now, later): (Vec<Dep>, Vec<Dep>) = deps.into_iter().partition(|d| names.contains(&d.module) || d.module == "perl");
            b.later_deps = later;
            now
        } else {
            deps
        };
        let distname = b.distname.clone();
        w.build = Some(b);
        self.deps_await(w, &distname, deps, false, Engine::build_ready)
    }

    /// A dist that lists its own packages as prereqs (Bundle::CPAN does) can't have them
    /// installed first: they're dropped, as cpanminus PR #503 does, when the dist has the
    /// package's own .pm file
    fn drop_own_packages(&self, job: &mut Job, dir: &Path, b: &Build, deps: &mut Vec<Dep>) {
        // a .pm file that could hold the package, before reading packages (a perl run)
        let files = || crate::pmfile::list_files(dir);
        let own = match &b.provides {
            Some(p) => p.clone(),
            None => {
                let files = files();
                let maybe = deps.iter().any(|d| {
                    let path = format!("{}.pm", d.module.replace("::", "/"));
                    let leaf = d.module.rsplit("::").next().map(|l| format!("{l}.pm")).unwrap_or_default();
                    files.iter().any(|f| *f == path || f.ends_with(&format!("/{path}")) || *f == leaf)
                });
                if !maybe {
                    return;
                }
                self.provides_for(dir, &b.meta)
            }
        };
        // its own: the package's .pm is in the dist (Foo/Bar.pm, or Bar.pm at the top). A
        // package the dist declares in some other file (AppConfig-MyFile's MyFile.pm adds a
        // method to `package AppConfig`) belongs to another dist, which is still needed
        let is_own = |d: &Dep| {
            own.get(&d.module).is_some_and(|p| {
                let path = format!("{}.pm", d.module.replace("::", "/"));
                let leaf = path.rsplit('/').next().unwrap_or(&path);
                p.file == path || p.file.ends_with(&format!("/{path}")) || p.file == leaf
            })
        };
        let mut mine: Vec<String> = deps.iter().filter(|d| d.module != "perl" && is_own(d)).map(|d| d.module.clone()).collect();
        if mine.is_empty() {
            return;
        }
        mine.sort();
        mine.dedup();
        deps.retain(|d| !mine.contains(&d.module));
        let name = if b.meta_name.is_empty() { b.target.clone() } else { b.meta_name.replace('-', "::") };
        job.chat(&format!("! {name} specifies its own modules as dependencies.\n! Omitting the following module(s) from the list of dependencies to be installed: {}.\n", mine.join(", ")));
    }

    /// What the build needs is there: build, with the requirements it only needs at run
    /// time installing alongside
    fn build_ready(&self, mut w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        let (id, depth) = (w.id, w.depth);
        let job = &mut w.job;
        crate::trace::mark(|| format!("buildable {}", trace_name(&dir)));

        if self.installdeps_root(depth) {
            // its requirements are built: what they need at run time goes into the lib, and the
            // target isn't built
            self.installdeps_roots.lock().unwrap().extend(job.providers.iter().cloned());
            return Next::Done(w, DepOutcome::Satisfied);
        }

        if self.opts.scandeps {
            if !b.state.configured_ok && !b.skip_configure {
                // a target's plan is only what its META says, and the run fails; a
                // dependency's is marked in the plan
                if depth == 0 {
                    let log = self.log.current_path();
                    let msg = match &b.state.na {
                        Some(d) => d.message(&b.distname, " Its plan is only what its META says.", &log),
                        None => format!("Configuring {} failed, so its plan is only what its META says. See {} for details.", b.distname, log.display()),
                    };
                    job.fail(&msg, true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
            return Next::Done(w, DepOutcome::Satisfied);
        }

        // another process built it while this one let go of the lock for the dependencies
        if job.build_lock.is_some()
            && let Some(prebuilt) = self.prebuilt(&dist)
        {
            job.build_lock = None;
            return self.prebuilt_start(w, prebuilt);
        }

        let later = std::mem::take(&mut b.later_deps);
        if !later.is_empty() {
            let mut rj = Job::new(&self.log);
            let mut dw = self.deps_begin(&mut rj, id, depth, &b.distname, later, false, Engine::build_later_done);
            dw.job = Some(rj);
            dw.unlock = true;
            b.later = Some(dw);
        }
        self.build_queue(w)
    }

    /// The build step: on a build slot, unless it runs no command (a static install
    /// without tests copies files)
    fn build_queue(&self, w: Box<Work>) -> Next {
        if w.build.as_ref().is_some_and(|b| b.static_install) && self.opts.notest {
            return self.build_run(w);
        }
        // the compiler probe, before the step waits for its slot
        if let Some(dir) = &w.dir {
            self.quiet_cc_for(dir);
        }
        Next::Cpu(w, StepKind::Build, Engine::build_run)
    }

    fn build_run(&self, mut w: Box<Work>) -> Next {
        let built = self.run_build(&mut w);
        match w.build.as_mut() {
            Some(b) => b.built = built,
            None => return Next::Done(w, DepOutcome::Failed),
        }
        Next::Go(w, Engine::build_after)
    }

    /// Built: wait for the requirements that were installing alongside
    fn build_after(&self, mut w: Box<Work>) -> Next {
        match w.build.as_mut().and_then(|b| b.later.take()) {
            Some(dw) => {
                w.wait = Some(dw);
                self.deps_poll(w)
            }
            None => self.build_done(w),
        }
    }

    fn build_later_done(&self, w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        // it may have needed a runtime requirement it didn't declare for the build: once
        // more, with all of them there. Only once: `build_after` took `later`, so the second
        // build, failed or not, goes on to `build_done`
        if w.build.as_ref().is_some_and(|b| b.built == Some(false)) {
            self.log.log("-> building again with the runtime requirements on @INC\n");
            return self.build_queue(w);
        }
        self.build_done(w)
    }

    /// make (or ./Build, or the static build) and test; None when the dist has nothing to
    /// build it with
    fn run_build(&self, w: &mut Work) -> Option<bool> {
        let (Some(dir), Some(b)) = (w.dir.clone(), w.build.as_ref()) else { return None };
        // counted while this build runs, so that other steps make way for it (efficiency-cores)
        let _running = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).long_build(w.id).then(|| LongBuild::start(&self.long_builds));
        let dir = dir.as_path();
        let (job, meta, distname) = (&mut w.job, &b.meta, b.distname.as_str());
        let perl = self.perl.path.to_string_lossy().into_owned();
        let building = Step::Build { dist: distname.to_string(), test: !self.opts.notest };
        Some(if b.static_install {
            job.start(building);
            self.static_build(job, dir, meta, distname)
        } else if b.state.use_module_build && dir.join("Build").is_file() {
            job.start(building);
            self.build(job, dir, meta, vec![perl.clone(), "./Build".into()])
                && self.test(job, dir, meta, vec![perl.clone(), "./Build".into(), "test".into()], distname)
        } else if dir.join("Makefile").exists() {
            job.start(building);
            self.make_build(job, dir, meta)
                && self.test(job, dir, meta, vec![self.make.clone(), "test".into()], distname)
        } else {
            if let Some(d) = b.state.na.as_ref().filter(|_| !b.state.configured_ok) {
                job.fail(&d.message(distname, "", &self.log.current_path()), true);
                return None;
            }
            let why = if b.state.configured && !b.state.configured_ok {
                format!("Configure failed for {distname}.")
            } else {
                if dir.join(".git").exists() {
                    // caravan builds a git checkout as it would a release tarball; it doesn't run
                    // the author's release tool
                    let tool = if dir.join("dist.ini").exists() { " (it looks like a Dist::Zilla repository)" } else if dir.join("minil.toml").exists() { " (it looks like a Minilla repository)" } else { "" };
                    format!("This git checkout has no Makefile.PL or Build.PL{tool}. caravan builds git sources as released dists: point `ref` at a branch or tag with the built dist.")
                } else {
                    "The distribution doesn't have a proper Makefile.PL/Build.PL".to_string()
                }
            };
            job.fail(&format!("{} See {} for details.", why, self.log.current_path().display()), true);
            return None;
        })
    }

    /// The build is over: save its artifact
    fn build_done(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.take()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let stuff = w.module.clone();
        let stuff = stuff.as_str();
        let job = &mut w.job;
        let Build { config_deps, provides, meta_name, meta_version, distname, built, .. } = *b;
        let Some(installed) = built else {
            crate::trace::mark(|| format!("done {}", trace_name(dir)));
            return Next::Done(w, DepOutcome::Failed);
        };
        // a named source that may have made the module in its build: did it?
        if installed && let Some(after) = w.provides_after.take() {
            let found: Vec<String> = provides.as_ref().map(|p| p.keys().cloned().collect()).unwrap_or_default();
            self.named_check(stuff, &after.1, found, vec![dir.join("blib/lib"), dir.join("blib/arch")]);
        }
        let outcome = if installed {
            let module_name = crate::pmfile::find_module_name(dir).unwrap_or_else(|| meta_name.replace('-', "::"));
            let configure: serde_json::Map<String, serde_json::Value> = config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl").map(|d| (d.module.clone(), serde_json::Value::from(if d.version.is_empty() { "0" } else { d.version.as_str() }))).collect();
            // said once it's stored (the artifact moved into the repository, its meta
            // written), so an interrupt can't lose a dist reported installed (Carmel #6)
            let saved = self.save_meta(stuff, dist, dir, provides.unwrap_or_default(), &module_name, &meta_name, &meta_version, configure);
            if saved.is_ok() {
                job.ok("");
                job.emit(&Event::Finished { dist: &distname, how: Done::Built });
                self.built_dists.fetch_add(1, Ordering::SeqCst);
            }
            match saved {
                Ok(Some((artifact, ours))) => {
                    if ours {
                        crate::store::fix_staging_paths(&artifact, &self.staging_arch, &job.closure);
                    }
                    self.record_closure(&artifact, job);
                    DepOutcome::Artifact(artifact)
                }
                Ok(None) => DepOutcome::Satisfied,
                Err(e) => {
                    job.fail(&format!("Saving the artifact for {distname} failed: {e}"), true);
                    DepOutcome::Failed
                }
            }
        } else {
            let msg = failure_message(stuff, &self.log.current_path().display().to_string(), job.tests_failed, self.opts.force_flag);
            job.fail(&msg, true);
            DepOutcome::Failed
        };
        job.build_lock = None;
        crate::trace::mark(|| format!("done {}", trace_name(dir)));
        Next::Done(w, outcome)
    }

    fn provides_for(&self, dir: &Path, meta: &Meta) -> std::collections::BTreeMap<String, crate::pmfile::Provided> {
        if !meta.provides.is_empty() {
            meta.provides
                .iter()
                .map(|(k, (f, v))| (k.clone(), crate::pmfile::Provided { file: f.clone(), version: v.clone() }))
                .collect()
        } else {
            crate::pmfile::extract_packages(dir, meta, &self.perl.path)
        }
    }

    /// Record the build (blib/meta/install.json and its MYMETA) and publish it as an
    /// artifact. Returns the artifact, and whether it's this run's (not another process's,
    /// imported first); None for a dist with no name to store it under.
    #[allow(clippy::too_many_arguments)]
    fn save_meta(
        &self,
        target: &str,
        dist: &Dist,
        dir: &Path,
        provides: std::collections::BTreeMap<String, crate::pmfile::Provided>,
        module_name: &str,
        meta_name: &str,
        meta_version: &str,
        configure: serde_json::Map<String, serde_json::Value>,
    ) -> Result<Option<(PathBuf, bool)>> {
        let from_cpan = !dist.distvname.is_empty() && dist.source == Source::Cpan;
        // a dist that's no PAUSE path (a URL, a file, a directory) and has no META is named
        // by its configure's MYMETA, as its build's lines are, not by a guess from its
        // archive's name (a VERSION_FROM that EUMM can't read is version 0). With
        // a META the archive's name stays (a patched Foo-1.0-patched.tar.gz) when it's the
        // dist's: a tag's archive (GitHub's v1.0.tar.gz) says nothing of what's in it
        let by_meta = dist.pathname.is_none() && !meta_name.is_empty() && (!dist.distvname.starts_with(meta_name) || !["META.json", "META.yml"].iter().any(|f| dir.join(f).is_file()));
        let distvname = if !by_meta && !dist.distvname.is_empty() {
            dist.distvname.clone()
        } else if !meta_name.is_empty() {
            format!("{meta_name}-{meta_version}")
        } else {
            return Ok(None);
        };
        let mut prov = serde_json::Map::new();
        for (pkg, p) in &provides {
            let mut o = serde_json::Map::new();
            o.insert("file".into(), p.file.clone().into());
            if let Some(v) = &p.version {
                o.insert("version".into(), v.clone().into());
            }
            prov.insert(pkg.clone(), serde_json::Value::Object(o));
        }
        let version = provides.get(module_name).and_then(|p| p.version.clone()).unwrap_or_else(|| if by_meta || dist.version.is_empty() { meta_version.to_string() } else { dist.version.clone() });
        let json = serde_json::json!({
            "name": module_name,
            // what was asked to be built: a cpanfile `url`'s dist by the url, which the
            // resolver's pin looks for
            "target": dist.asked.as_deref().unwrap_or(target),
            "version": version,
            "dist": distvname,
            "pathname": dist.pathname,
            "sha256": dist.sha256,
            // the configure deps this build used, implicit ones too (Module::Build for a
            // Build.PL that declares none): the snapshot pins them for offline installs
            "configure_requires": configure,
            "provides": prov,
        });
        let mut json = json;
        // from public CPAN: its CHECKSUMS has the archive's hash (`pause`)
        if dist.cpan_archive {
            json["cpan_archive"] = true.into();
        }
        // what a build that's no PAUSE release was made from (its owner directory is named
        // by it), and for a directory what was in it (`dir_fingerprint`): the build is
        // made again once that changes
        if dist.pathname.is_none() {
            json["source"] = source_key(dist).into();
            if let Some(d) = dist.dir.as_ref().filter(|_| dist.git.is_none()) {
                json["source_fingerprint"] = crate::store::dir_fingerprint(d).into();
            }
        }
        // where a git build came from: a cpanfile's git/ref picks builds by it
        if let Some(g) = &dist.git {
            json["git"] = g.clone().into();
            json["git_ref"] = dist.git_ref.clone().into();
            if let Some(c) = &dist.git_rev {
                json["git_rev"] = c.clone().into();
            }
        }
        // another host's archive under a PAUSE release's name: only for that archive's url
        if from_cpan && let Some(h) = self.url_variant(dist, &self.usual_owner(dist)) {
            json["url_archive"] = h.into();
        }
        // made with the cpanfile's build options: only a project asking for them uses it
        if let Some(o) = self.build_options(dist) {
            json["build_key"] = o.build_key().into();
            json["build_options"] = o.build_options_json();
        }
        // made with a distroprefs document: only where it applies (as the artifact repository's key says)
        if let Some(a) = self.pref(dist).filter(|a| a.changes_build()) {
            json["build_key"] = crate::distroprefs::build_key(self.build_options(dist), Some(&a)).into();
            json["distroprefs"] = a.info_json();
        }
        // blib/meta: what makes the build dir an artifact, and what cpanm installs as .meta
        let blib_meta = dir.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).with_context(|| format!("creating {}", blib_meta.display()))?;
        std::fs::write(blib_meta.join("install.json"), json.to_string())?;
        save_mymeta(dir, &blib_meta)?;
        let repo = &self.repo;
        // a build in our work dir can be moved into the artifact repository; the user's own directory is copied
        let copy = !dir.starts_with(&self.base);
        let owner = self.store_owner(dist, if from_cpan { &dist.cpanid } else { "" });
        // a forced rebuild replaces what's there; else the first copy wins (another process's,
        // built at the same moment, which it may be installing from)
        // and so does a build from an archive at a URL or a path whose bytes have changed
        let changed = dist.pathname.is_none() && crate::store::artifact_dir(repo, &owner, &distvname).is_ok_and(|d| crate::store::import_replaces(&d, dist.sha256.as_deref()));
        // a build there that the lock turned down (`passes_lock`): this one, from a checked
        // download, takes its place
        let rejected = dist.pathname.is_some() && self.checks.vets_builds() && crate::store::artifact_dir(repo, &owner, &distvname).is_ok_and(|d| d.join("blib/meta/install.json").is_file() && !self.passes_lock(&d, dist));
        let (artifact, ours) = crate::store::import(dir, repo, &owner, &distvname, copy, changed || rejected || !self.reuses_artifact(dist))?;
        if !ours {
            self.log.log(&format!("-> using the artifact {} another process imported first\n", artifact.display()));
        }
        self.artifacts.lock().unwrap().push(artifact.clone());
        Ok(Some((artifact, ours)))
    }

    /// cpanm's extract_meta_prereqs: the first of MYMETA.json, MYMETA.yml (then META.json,
    /// META.yml for a static META) that exists; if that one doesn't load, no deps. Features
    /// are chosen from that file's own (a Makefile.PL may add some to MYMETA).
    /// The dist's requirements in `phases`; `warn`: say so when configure wrote no MYMETA
    fn find_prereqs(&self, job: &mut Job, dir: &Path, meta: &Meta, depth: usize, phases: &[&str], warn: bool) -> Result<Vec<Dep>, String> {
        let mut names = vec!["MYMETA.json", "MYMETA.yml"];
        if meta.dynamic_config == Some(false) {
            names.extend(["META.json", "META.yml"]);
        }
        if let Some(n) = names.into_iter().find(|n| dir.join(n).is_file()) {
            let p = dir.join(n);
            {
                job.chat(&format!("Checking dependencies from {n} ...\n"));
                if let Ok(mymeta) = Meta::load(&p) {
                    let feats = self.features_for(&mymeta, depth);
                    let mut prereqs = mymeta.effective_prereqs(&feats)?;
                    // Module::Install 1.04 bogus EUMM build requirement (cpanm #463)
                    if dir.join("inc/Module/Install.pm").exists() {
                        for phase in ["build", "test", "runtime"] {
                            if let Some(m) = prereqs.map.get_mut(&(phase.to_string(), "requires".to_string()))
                                && m.contains_key("ExtUtils::MakeMaker") {
                                    m.insert("ExtUtils::MakeMaker".into(), "0".into());
                                }
                        }
                    }
                    return deps_from_prereqs(&prereqs, phases, &self.opts.install_types);
                }
            }
        }
        // (with no build script at all, the caller says that instead)
        // always, naming the dist, as its dependencies are then left out
        if warn && (dir.join("Makefile.PL").exists() || dir.join("Build.PL").exists()) {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            job.fail(&format!("{name}: No MYMETA file is found after configure, so its dependencies aren't installed. Its toolchain is too old?"), true);
        }
        Ok(vec![])
    }

    /// Whether the current thread's work is on a configure dependency's path.
    fn is_urgent(&self) -> bool {
        !self.opts.settings.disabled("config-first") && (URGENT.get() || CUR_TASK.get().is_some_and(|t| self.urgent.lock().unwrap().contains(&t)))
    }

    /// A build slot's priority for the next `step` of task `id` in `dir`: its level, and
    /// its rank within the level (the estimated chain of work waiting on the step)
    fn cpu_priority(&self, id: TaskId, urgent: bool, dir: &Path, step: StepKind) -> (usize, u64) {
        let (rank, long) = {
            let st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let urgent = !self.opts.settings.disabled("config-first") && (urgent || self.urgent.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&id));
        (self.slot_level(urgent, long, dir, step), rank)
    }

    /// Who gets a free build slot first: what some dist needs before it can
    /// configure; then configure steps, which find the rest of the tree, so a long
    /// build deep in it starts sooner, and with them a long C build (long-first), which is
    /// a chain of its own; then builds that compile C, the longest steps; then the rest.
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

    /// A step that held a build slot finished: record how far its dist got and how long it took
    fn step_done(&self, task: Option<TaskId>, step: StepKind, ms: u64) {
        let Some(task) = task else { return };
        let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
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

/// What a dist without a CPAN name is built from, the same for a path and a `file:` url
/// naming one archive: its git repository and ref, its directory or file (real path), else
/// its url
fn source_key(dist: &Dist) -> Option<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
    // by the commit checked out: a branch's new commits are a new build, and two
    // refs naming one commit one build
    if let Some(g) = &dist.git {
        return Some(match &dist.git_rev {
            Some(c) => format!("git:{g}@{c}"),
            None => format!("git:{g}#{}", dist.git_ref.as_deref().unwrap_or("")),
        });
    }
    if let Some(d) = &dist.dir {
        return Some(format!("dir:{}", real(d)));
    }
    let uri = dist.uris.first()?;
    match crate::http::file_url_path(uri) {
        Some(Ok(p)) => Some(format!("file:{}", real(&p))),
        Some(Err(_)) => None,
        None => Some(format!("url:{uri}")),
    }
}

/// A local cpanfile url as a path (CpanFile::load made it absolute): its real path, so two
/// urls naming one file (through a symlinked directory) are one source, and pin the same
/// artifact. Another url as it is.
pub(crate) fn local_url(url: &str) -> String {
    match crate::http::file_url_path(url).and_then(Result::ok) {
        Some(p) => std::fs::canonicalize(&p).unwrap_or(p).display().to_string(),
        None => url.to_string(),
    }
}

/// The artifact repository's owner directory for a build that's no PAUSE release, and its
/// archive's directory in the work directory: `_` and a hash of what it's built from
/// (`source_key`), so two sources whose archives or dists have the same name (GitHub's
/// One/archive/v1.0.tar.gz and Two/archive/v1.0.tar.gz, two checkouts of a Foo-0.01) are two
/// builds. A release with a PAUSE path and no author (a flat DarkPAN) stays in
/// `_`, where an older caravan put all of these: what's there is still read.
fn source_owner(dist: &Dist) -> String {
    match source_key(dist).filter(|_| dist.pathname.is_none()) {
        Some(k) => format!("_{}", crate::index::short_hash(&k)),
        None => "_".to_string(),
    }
}

#[derive(Default)]
pub(super) struct ConfigureState {
    configured: bool,
    configured_ok: bool,
    use_module_build: bool,
    cpanfile: Option<CpanFile>,
    /// the configure script exited 0 without writing a build script (N/A)
    na: Option<NotApplicable>,
}

/// A configure script that said the dist doesn't support this system (the CPAN Testers N/A)
pub(super) struct NotApplicable {
    /// Makefile.PL or Build.PL
    script: &'static str,
    /// the last non-empty lines of its output, which say why
    said: Vec<String>,
    /// the command and its output's tail, for the failed step
    tail: String,
}

impl NotApplicable {
    /// "Foo-1.0 doesn't support this system (N/A): its Makefile.PL exited without writing a
    /// Makefile.", `then`, the script's last lines (which say why) and the log
    fn message(&self, distname: &str, then: &str, log: &Path) -> String {
        let wrote = if self.script == "Build.PL" { "Build script" } else { "Makefile" };
        let said: String = self.said.iter().map(|l| format!("\n  | {l}")).collect();
        format!("{distname} doesn't support this system (N/A): its {} exited without writing a {wrote}.{then}{said}\n  See {} for details.", self.script, log.display())
    }
}

/// Where a dist's archive goes in the work directory, and what keys its lookahead fetch:
/// the author's directory and the file name, so two authors' Foo-1.0.tar.gz don't meet:
/// AUTHOR/Foo-1.0.tar.gz, a directory a file name without an author can't be.
/// An archive that's no PAUSE release goes by where it's from (`source_owner`), so two
/// URLs' v1.0.tar.gz don't meet either.
pub(super) fn work_name(dist: &Dist, name: &str) -> String {
    if !dist.cpanid.is_empty() {
        return format!("{}/{name}", dist.cpanid);
    }
    match source_owner(dist).as_str() {
        "_" => name.to_string(),
        o => format!("{o}/{name}"),
    }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// "Plack@1.2" -> ("Plack", "== 1.2"); "DBI~>= 1.0" -> ("DBI", ">= 1.0")
pub fn parse_module_args(arg: &str) -> (String, Option<String>) {
    let mut m = arg.to_string();
    if let Some((name, ver)) = arg.split_once('@')
        && crate::module_name::is_loose(name)
            && !ver.is_empty()
            && ver.chars().all(|c| c.is_ascii_digit() || c == 'v' || c == '.' || c == '_')
        {
            m = format!("{name}~== {ver}");
        }
    if let Some(i) = m.find('~') {
        let ver = &m[i + 1..];
        if !ver.is_empty() && ver.chars().all(|c| c.is_ascii_digit() || "v._,!<>= ".contains(c)) {
            return (m[..i].to_string(), Some(ver.to_string()));
        }
    }
    (m, None)
}

/// --scandeps: (task, parent task, distvname, pathname)
type ScanNode = (TaskId, Option<TaskId>, String, Option<String>);

/// cpanm's bundle_deps: the modules listed in the `=head1 CONTENTS` POD of the bundle's .pm
/// (`Module [version] [- comment]` lines).
fn bundle_deps(dir: &Path, module: &str) -> Vec<Dep> {
    fn pms(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if !p.file_name().is_some_and(|n| n == "blib" || n.to_string_lossy().starts_with('.')) {
                    pms(&p, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pm")) {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    pms(dir, &mut files);
    files.sort();
    let mut deps = vec![];
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        // Module::Metadata's name: the first package statement
        let name = text.lines().find_map(|l| l.trim_start().strip_prefix("package ").map(|r| r.trim().trim_end_matches(';').split_whitespace().next().unwrap_or("").to_string()));
        if name.as_deref() != Some(module) {
            continue;
        }
        let mut in_contents = false;
        for line in text.lines() {
            if line.starts_with("=head") && line[5..].trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().starts_with("CONTENTS") {
                in_contents = true;
            } else if line.starts_with('=') {
                in_contents = false;
            } else if in_contents {
                let mut w = line.split_whitespace();
                if let Some(m) = w.next() {
                    let v = w.next().filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) || (v.starts_with('.') && v[1..].starts_with(|c: char| c.is_ascii_digit())));
                    deps.push(Dep::new(m, v.unwrap_or("0"), "requires").on(crate::store::phase::RUNTIME));
                }
            }
        }
    }
    deps
}

fn save_mymeta(dir: &Path, blib_meta: &Path) -> Result<()> {
    if dir.join("MYMETA.json").exists() {
        std::fs::copy(dir.join("MYMETA.json"), blib_meta.join("MYMETA.json"))?;
    } else if dir.join("MYMETA.yml").is_file() {
        let bytes = std::fs::read(dir.join("MYMETA.yml"))?;
        let value = crate::meta::yaml_to_json(&String::from_utf8_lossy(&bytes)).with_context(|| format!("reading {}", dir.join("MYMETA.yml").display()))?;
        std::fs::write(blib_meta.join("MYMETA.json"), serde_json::to_string_pretty(&value)?)?;
    }
    Ok(())
}

/// The perl `meta` needs to configure, build or run: the highest of them, as written
pub(crate) fn meta_perl(meta: &Meta) -> Option<String> {
    let prereqs = &meta.prereqs;
    ["configure", "build", "runtime"]
        .iter()
        .filter_map(|phase| prereqs.get(phase, "requires")?.get("perl").cloned())
        .filter_map(|want| Some((Requirement::parse(&crate::store::decimal_perl_version(&want)).ok()?.minimum?, want)))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, w)| w)
}

/// A requirement on perl (`5.010001`, `v5.10.1`, `>= 5.010`) that asks for a newer perl than `ceiling`
pub fn perl_too_new(want: &str, ceiling: &Version) -> bool {
    Requirement::parse(&crate::store::decimal_perl_version(want)).ok().and_then(|r| r.minimum).is_some_and(|v| &v > ceiling)
}

/// The line for a dist that didn't build or install. cpanm's wording, always with "Retry
/// with --force"; the main CLI's (`main_cli`) says when the tests failed, naming -f only
/// where the command takes it (`force_flag`), and leaves --force out of a configure or
/// build failure, which it can't help
fn failure_message(what: &str, log: &str, tests_failed: bool, force_flag: bool) -> String {
    if tests_failed {
        let force = if force_flag { " Retry with -f to install it anyway." } else { "" };
        return format!("{what}'s tests failed. See {log} for details.{force}");
    }
    format!("Installing {what} failed. See {log} for details.")
}

pub fn satisfy_version(version: &str, want: &str) -> bool {
    let want = if want.is_empty() { "0" } else { want };
    match Requirement::parse(want) {
        Ok(r) => r.accepts_str(if version.is_empty() { "0" } else { version }),
        Err(_) => false,
    }
}

/// `caravan lib installdeps`: the line that names where a directory's requirements come
/// from: its cpanfile (or the one named), else the Build.PL or Makefile.PL run in it
fn installdeps_source(dir: &Path, shown: &str, cpanfile: Option<&Path>) -> String {
    let scripts: Vec<&str> = ["Build.PL", "Makefile.PL"].into_iter().filter(|f| dir.join(f).is_file()).collect();
    match cpanfile {
        Some(cf) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let cf = cf.strip_prefix(&cwd).map(|p| p.display().to_string()).unwrap_or_else(|_| crate::event::tilde(&cf.display().to_string()));
            let not_run = if scripts.is_empty() { String::new() } else { format!(" ({} isn't run)", scripts.join(" and ")) };
            format!("Reading the requirements from {cf}{not_run}\n")
        }
        None => format!("Running {} in {shown} to read its requirements\n", scripts.first().copied().unwrap_or("Makefile.PL")),
    }
}

fn unsatisfy_how(ver: &str, want: &str) -> String {
    if want.chars().all(|c| c.is_ascii_digit() || c == 'v' || c == '.' || c == '_') {
        format!("{ver} < {want}")
    } else {
        format!("{ver} doesn't satisfy {want}")
    }
}

/// M::B 0.38 and EUMM 6.58 for MYMETA, EU::Install 1.46 for local::lib
fn upgrade_toolchain(deps: &mut Vec<Dep>) {
    let mut reqs = Requirements::default();
    reqs.add("Module::Build", "0.38");
    reqs.add("ExtUtils::MakeMaker", "6.58");
    reqs.add("ExtUtils::Install", "1.46");
    if let Some(d) = deps.iter_mut().find(|d| d.module == "ExtUtils::MakeMaker") {
        d.merge_with(&mut reqs);
    } else if deps.iter().any(|d| d.module == "Module::Build") {
        if let Some(d) = deps.iter_mut().find(|d| d.module == "Module::Build") {
            d.merge_with(&mut reqs);
        }
        if !deps.iter().any(|d| d.module == "ExtUtils::Install") {
            deps.push(Dep::new("ExtUtils::Install", "0", "requires").on(crate::store::phase::CONFIGURE));
        }
        if let Some(d) = deps.iter_mut().find(|d| d.module == "ExtUtils::Install") {
            d.merge_with(&mut reqs);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a C build's estimate: the run's mean, or what its sources' size says when that's more;
    /// a pure-Perl build's is the mean whatever its size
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

    /// a long build is one whose C sources alone say LONG_BUILD_MS: the mean doesn't make one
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

    /// the guard counts a long build and marks its thread until dropped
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

    /// C and C++ sources count, headers and what's under blib, t and .git don't
    #[test]
    fn c_source_kb_counts_sources() {
        let dir = std::env::temp_dir().join(format!("caravan-c-kb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let d = dir.as_path();
        for (path, kb) in [("Foo.xs", 2), ("sqlite3.c", 40), ("src/lib/a.cpp", 3), ("src/b.cc", 1), ("sqlite3.h", 50), ("blib/arch/x.c", 50), ("t/fixture.c", 50), (".git/x.c", 50), ("lib/Foo.pm", 50)] {
            let f = d.join(path);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, vec![b'x'; kb * 1024]).unwrap();
        }
        assert_eq!(c_source_kb(d), 46);
        assert_eq!(c_source_kb(&d.join("missing")), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// two sources with one archive name are two owners; a PAUSE path without an author
    /// stays in `_`
    #[test]
    fn owners_by_source() {
        let url = |u: &str| {
            let mut d = Dist::empty(Source::Cpan);
            d.uris = vec![u.to_string()];
            d
        };
        let (one, two) = (url("https://example.com/One/archive/v1.0.tar.gz"), url("https://example.com/Two/archive/v1.0.tar.gz"));
        assert_ne!(source_owner(&one), source_owner(&two));
        assert_eq!(source_owner(&one), source_owner(&one.clone()));
        assert!(source_owner(&one).starts_with('_') && source_owner(&one).len() == 13);
        assert_ne!(work_name(&one, "v1.0.tar.gz"), work_name(&two, "v1.0.tar.gz"));
        let mut git = Dist::empty(Source::Local);
        git.dir = Some(PathBuf::from("/tmp/work/.git-x"));
        git.git = Some("https://example.com/x.git".into());
        let mut other = git.clone();
        other.dir = Some(PathBuf::from("/tmp/work2/.git-x"));
        assert_eq!(source_owner(&git), source_owner(&other), "a git build by its repository, not its clone");
        other.git_ref = Some("v2".into());
        assert_ne!(source_owner(&git), source_owner(&other));
        // by the commit checked out, whichever ref named it
        let c = "3f2a9c1e0b5d4a6f7e8c9d0a1b2c3d4e5f6a7b8c";
        git.git_rev = Some(c.into());
        other.git_rev = Some(c.into());
        assert_eq!(source_owner(&git), source_owner(&other), "one commit, one build");
        other.git_rev = Some(c.replace('3', "4"));
        assert_ne!(source_owner(&git), source_owner(&other), "a branch's new commit is a new build");
        let mut flat = url("https://darkpan.example/authors/id/Foo-1.0.tar.gz");
        flat.pathname = Some("Foo-1.0.tar.gz".into());
        assert_eq!(source_owner(&flat), "_");
        assert_eq!(work_name(&flat, "Foo-1.0.tar.gz"), "Foo-1.0.tar.gz");
    }

    /// the compiler probe is skipped only for a build that can't compile C
    #[test]
    fn which_builds_may_compile() {
        let d = std::env::temp_dir().join(format!("caravan-may-compile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib/Foo")).unwrap();
        std::fs::write(d.join("lib/Foo/Bar.pm"), "").unwrap();
        std::fs::write(d.join("Makefile"), "DIRFILESEP = /\nC_FILES = \nO_FILES = \nXS_FILES = \nDIR = \n").unwrap();
        assert!(!build_may_compile(&d));
        // a subdirectory with a Makefile.PL of its own
        std::fs::write(d.join("Makefile"), "C_FILES = \nDIR = Sub\n").unwrap();
        assert!(build_may_compile(&d));
        std::fs::write(d.join("Makefile"), "O_FILES  = Foo.o\n").unwrap();
        assert!(build_may_compile(&d));
        // Module::Build's place for XS
        std::fs::remove_file(d.join("Makefile")).unwrap();
        assert!(!build_may_compile(&d));
        std::fs::write(d.join("lib/Foo/Bar.xs"), "").unwrap();
        assert!(build_may_compile(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn deps_from_prereqs_merges_what_it_installs() {
        let mut p = Prereqs::default();
        p.add("runtime", "requires", "Bar", "== 1.0");
        p.add("test", "requires", "Bar", "2");
        p.add("runtime", "conflicts", "Gone", "== 1.0");
        p.add("build", "conflicts", "Gone", "< 0.5");
        p.add("runtime", "requires", "Net::HTTP", ">= 0, != 6.04");
        p.add("build", "requires", "Net::HTTP", "6");
        let all = ["requires".to_string(), "recommends".to_string(), "suggests".to_string()];
        // a dist's `conflicts` that can't merge fail nothing: they aren't merged
        let deps = deps_from_prereqs(&p, &["build", "runtime"], &all).unwrap();
        assert_eq!(deps.iter().map(|d| (d.module.as_str(), d.version.as_str())).collect::<Vec<_>>(), [("Bar", "== 1.0"), ("Net::HTTP", ">= 6, != 6.04")]);
        assert!(deps.iter().all(|d| d.module != "Gone"));
        assert_eq!(
            deps_from_prereqs(&p, &["build", "test", "runtime"], &all).unwrap_err(),
            "conflicting requirements for Bar: test requires >= 2, and runtime requires == 1.0 (exact specification 1.0 outside of range '2')"
        );
    }

    /// A configure that writes only MYMETA.yml: blib/meta gets it as MYMETA.json, and an
    /// artifact without that copy is read from the YAML.
    #[test]
    fn yaml_only_mymeta_is_saved_as_json() {
        let d = std::env::temp_dir().join(format!("caravan-mymeta-yml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let blib_meta = d.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).unwrap();
        std::fs::write(d.join("MYMETA.yml"), "---\nname: Foo\nversion: '1'\nrequires:\n  Bar: 0\nbuild_requires:\n  Test::More: 0.88\nmeta-spec:\n  version: '1.4'\n").unwrap();
        let runtime = |m: &Meta| m.prereqs.get("runtime", "requires").and_then(|r| r.get("Bar")).cloned();
        // an artifact saved before the conversion: the YAML itself
        assert_eq!(crate::store::load_meta(&d).as_ref().and_then(runtime).as_deref(), Some("0"));
        save_mymeta(&d, &blib_meta).unwrap();
        let saved = Meta::load(&blib_meta.join("MYMETA.json")).unwrap();
        assert_eq!(runtime(&saved).as_deref(), Some("0"));
        assert_eq!(saved.prereqs.get("build", "requires").and_then(|r| r.get("Test::More")).map(String::as_str), Some("0.88"));
        assert_eq!(saved.name, "Foo");
        // MYMETA.json, when the configure wrote one, is copied as it is
        std::fs::write(d.join("MYMETA.json"), r#"{"name":"Foo","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Baz":"2"}}}}"#).unwrap();
        save_mymeta(&d, &blib_meta).unwrap();
        assert_eq!(std::fs::read(blib_meta.join("MYMETA.json")).unwrap(), std::fs::read(d.join("MYMETA.json")).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn failure_message_names_force_only_for_tests() {
        // a build failure has no --force
        assert_eq!(failure_message("Foo", "/l", false, true), "Installing Foo failed. See /l for details.");
        // failed tests, with -f where the command takes it
        assert_eq!(failure_message("Foo", "/l", true, true), "Foo's tests failed. See /l for details. Retry with -f to install it anyway.");
        assert_eq!(failure_message("Foo", "/l", true, false), "Foo's tests failed. See /l for details.");
    }

    #[test]
    fn module_args() {
        assert_eq!(parse_module_args("Plack@1.2"), ("Plack".into(), Some("== 1.2".into())));
        assert_eq!(parse_module_args("DBI~> 1.0, <= 2.0"), ("DBI".into(), Some("> 1.0, <= 2.0".into())));
        assert_eq!(parse_module_args("Foo"), ("Foo".into(), None));
        assert_eq!(parse_module_args("git://x/y.git@abc").1, None);
    }

}
