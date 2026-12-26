//! The installer: a port of cpanm's (Menlo::CLI::Compat) install logic, with the
//! dependencies of a distribution installed in parallel.
//!
//! Each distribution is processed by its own thread, following cpanm's flow
//! (resolve -> fetch -> configure deps -> configure -> deps -> build -> test -> install).
//! Dependencies of one distribution are started at the same time; a request for a module
//! or distribution already in progress waits for it, unless that would wait on itself (a
//! dependency cycle), in which case it is skipped as cpanm does ("Already tried").
//! CPU-heavy steps (configure, build, test) are limited by a semaphore (`--jobs`), and
//! installs into the target are serialized.

use crate::cpanfile::CpanFile;
use crate::dist::{Dist, Source};
use crate::http::Http;
use crate::index::{self, Found, PackagesIndex};
use crate::event::{Done, Event, Step, Via};
use crate::log::{mask_uri_passwords, Job, Logger};
use crate::meta::{Meta, Prereqs};
use crate::options::{Cmd, KeepSatisfying, Options};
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

mod lookahead;

const QUIET_CC_FLAG: &str = "-Wno-compound-token-split-by-macro";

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
    fn merge_with(&mut self, reqs: &mut Requirements) {
        self.original_version = Some(self.version.clone());
        if reqs.try_add(&self.module, &self.version).is_err() {
            // a warning; CPAN::Meta::Check reports the real error later
            crate::event::above_line(|| eprintln!("Can't merge requirements for {}: '{}' and '{}'", self.module, self.version, reqs.get(&self.module).unwrap_or("0")));
        }
        self.version = reqs.map.get(&self.module).cloned().unwrap_or_else(|| self.version.clone());
    }
}

/// The dependencies of these phases, of each relationship bead installs (`types`: requires,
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
    /// dependency (or by one): its steps then take build slots before others (PER-84).
    static CUR_TASK: std::cell::Cell<Option<TaskId>> = const { std::cell::Cell::new(None) };
    static URGENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// this thread's module lookup (search_module): whether a source answered (found it or
    /// said it hasn't it), and the network errors of the ones that couldn't (PER-164). A
    /// source the run may not ask (crate::sources) isn't asked, so it's neither.
    static LOOKUP: std::cell::RefCell<(bool, Vec<String>)> = const { std::cell::RefCell::new((false, Vec::new())) };
    /// why this thread's last download or clone failed (fetch_module, git_clone)
    static FETCH_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn fetch_failed(e: String) {
    FETCH_ERROR.with(|f| *f.borrow_mut() = Some(mask_uri_passwords(&e)));
}

fn take_fetch_error() -> Option<String> {
    FETCH_ERROR.with(|f| f.borrow_mut().take())
}

/// A source answered this thread's lookup
fn lookup_answered() {
    LOOKUP.with(|l| l.borrow_mut().0 = true);
}

/// A source couldn't be reached for this thread's lookup
fn lookup_failed(e: &str) {
    LOOKUP.with(|l| l.borrow_mut().1.push(mask_uri_passwords(e.trim())));
}

/// The network errors of this thread's last lookup, when no source answered it: every one
/// it asked failed (an unreachable mirror isn't "not on CPAN"). Cleared.
fn take_lookup_errors() -> Vec<String> {
    let (answered, errors) = LOOKUP.with(|l| std::mem::take(&mut *l.borrow_mut()));
    if answered { vec![] } else { errors }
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

/// One place `search_module` looks a module up (cpm's resolvers).
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    /// an index of pinned versions (a snapshot, `--mirror-index`); strict: stop if it's not there
    Pins { name: String, strict: bool },
    /// a project mirror that wins when it has a satisfying version
    Preferred(String),
    /// CPAN MetaDB (version ranges; a plain lookup is answered from the first mirror's index)
    MetaDB,
    /// MetaCPAN (dev releases, version ranges)
    MetaCPAN,
    /// a mirror's 02packages
    Index(String),
    /// a local 02packages file, and the mirror its paths are fetched from
    IndexFile(PathBuf, String),
    /// cpm's `Fixed,Module@version,...`: these modules at exactly these versions
    Fixed(Vec<(String, String)>),
}

impl Lookup {
    /// cpm's `--resolver` syntax: `02packages[,URL]`, `02packages,FILE[,MIRROR]`, `metadb`,
    /// `metacpan`.
    pub fn parse(spec: &str, default_mirror: &str) -> Result<Lookup, String> {
        let mut parts = spec.splitn(3, ',');
        let kind = parts.next().unwrap_or_default();
        let (arg, mirror) = (parts.next(), parts.next());
        match kind {
            "02packages" | "02package" => {
                let arg = arg.unwrap_or(default_mirror);
                let file = crate::http::file_url_path(arg).and_then(Result::ok).unwrap_or_else(|| PathBuf::from(arg));
                if file.is_file() {
                    return Ok(Lookup::IndexFile(file, mirror.unwrap_or(default_mirror).trim_end_matches('/').to_string()));
                }
                // a mirror directory given as a plain path
                if Path::new(arg).is_dir() {
                    let abs = std::path::absolute(arg).unwrap_or_else(|_| PathBuf::from(arg));
                    return Ok(Lookup::Index(crate::http::file_url(&abs).trim_end_matches('/').to_string()));
                }
                Ok(Lookup::Index(arg.trim_end_matches('/').to_string()))
            }
            "Fixed" | "fixed" => {
                let pins: Option<Vec<(String, String)>> = spec.split(',').skip(1).map(|p| p.split_once('@').map(|(m, v)| (m.to_string(), v.to_string()))).collect();
                match pins {
                    Some(p) if !p.is_empty() => Ok(Lookup::Fixed(p)),
                    _ => Err(format!("{spec}: use Fixed,Module@version[,...]")),
                }
            }
            "metadb" => Ok(Lookup::MetaDB),
            // cpm's snapshot resolver: the index bead cpm hands over (Engine::set_pins_index)
            "snapshot" => Ok(Lookup::Pins { name: "cpanfile.snapshot".into(), strict: false }),
            "metacpan" => Ok(Lookup::MetaCPAN),
            other => Err(format!("unknown resolver '{other}': use 02packages[,URL], metadb or metacpan")),
        }
    }
}

/// One thing to install: a module (or a path, URL, git repository or PAUSE path, as on
/// cpanm's command line), and what's known about it beforehand
#[derive(Clone, Debug, Default)]
pub struct Target {
    pub spec: String,
    /// the requirement on it, as CPAN::Meta::Requirements reads one
    pub version: Option<String>,
    /// the release to build, when the project's resolver found it pinned (the snapshot's
    /// dist for the module): no lookup
    pub pin: Option<Found>,
}

impl Target {
    /// A command-line argument: `Module`, `Module@1.0`, `Module~RANGE`, `lib/Foo/Bar.pm`
    fn parse(arg: &str) -> Target {
        let mut module = arg.to_string();
        if module.to_ascii_lowercase().ends_with(".pm") && !Path::new(&module).exists() {
            module.truncate(module.len() - 3);
            module = module.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("::");
        }
        let (spec, version) = parse_module_args(&module);
        Target { spec, version, pin: None }
    }
}

/// What resolving one requirement came to.
#[derive(Clone, Debug, PartialEq)]
pub enum DepOutcome {
    /// already there (core, installed, up to date), or nothing to build (info, showdeps, ...)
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
    /// slot's rank adds up (PER-130)
    builds: HashMap<TaskId, BuildNode>,
    /// this run's step times so far, ms: (sum, count) for configure, pure-Perl build, C build
    step_ms: [(u64, u64); 3],
}

/// A dist's build as the slot ranking sees it: whether it compiles C, and which steps it
/// has left
#[derive(Clone, Copy, Default)]
struct BuildNode {
    xs: bool,
    configured: bool,
    built: bool,
}

/// What a step costs before this run has timed one of its kind, ms (a loaded 18-CPU M5:
/// Makefile.PL ~0.25s, a pure-Perl make ~0.3s, an XS one ~1s and more)
const STEP_MS_PRIOR: [u64; 3] = [250, 300, 1000];

impl State {
    /// A step's estimated time, ms: this run's mean for its kind, the prior counted as one sample
    fn step_ms(&self, kind: usize) -> u64 {
        let (sum, n) = self.step_ms[kind];
        (STEP_MS_PRIOR[kind] + sum) / (1 + n)
    }

    /// The estimated time `task` still needs for its own steps; 0 for a task that only waits
    /// for another (a second module of a dist, a pinned source)
    fn remaining_ms(&self, task: TaskId) -> u64 {
        let Some(b) = self.builds.get(&task) else { return 0 };
        let configure = if b.configured { 0 } else { self.step_ms(0) };
        let build = if b.built { 0 } else { self.step_ms(if b.xs { 2 } else { 1 }) };
        configure + build
    }

    /// The rank of a build slot for `task`'s next step (PER-130): the estimated time from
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

    /// Would `me` waiting on `other` close a cycle?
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

/// A lookup service's answer: what it found, if anything; a network error is logged and
/// noted for the lookup's error (PER-164), not taken for "not there"
fn asked(log: &Logger, r: Result<Option<Found>>) -> Option<Found> {
    match r {
        Ok(f) => {
            lookup_answered();
            f
        }
        Err(e) => {
            let e = mask_uri_passwords(&e.to_string());
            log.chat(&format!("! {e}\n"));
            lookup_failed(&e);
            None
        }
    }
}

/// A mirror's 02packages, loaded at most once and shared between jobs (or why it couldn't be).
type IndexCell = Arc<OnceLock<Result<Arc<PackagesIndex>, String>>>;

pub struct Engine {
    /// can this perl build XS? (probed once per perl, in the background; PER-54)
    cc_ok: std::sync::Arc<OnceLock<Option<PathBuf>>>,
    /// whether build steps mute clang's -Wcompound-token-split-by-macro (PER-55)
    cc_quiet: OnceLock<bool>,
    pub opts: Options,
    pub perl: Perl,
    checker: ModuleChecker,
    /// --target-perl's core list (PER-41)
    target_core: Option<crate::perl::CoreList>,
    /// a project's core floor (`requires 'perl'`, PER-47): what counts as core when deciding
    /// whether a module from perl's own lib satisfies a requirement, as the project's resolver
    /// decides it
    core_floor: Option<crate::perl::CoreList>,
    /// the cpanfile's `requires 'perl'` (PER-35), or the perl in use (PER-134): a release
    /// from CPAN that needs a newer perl is passed over for the newest older one that fits,
    /// before it's built
    perl_ceiling: Option<Version>,
    /// the ceiling is the perl in use (`bead carmel`, `bead carton`), not `requires 'perl'`
    perl_ceiling_running: bool,
    http: Http,
    pub log: Logger,
    pub base: PathBuf,
    cache_dir: PathBuf,
    mirrors: Vec<String>,
    /// which services lookups may ask (`crate::sources`)
    sources: crate::sources::Sources,
    search_inc: Vec<String>,
    perl_lib_dirs: Vec<String>,
    /// env for all build subprocesses (local::lib etc.)
    env: Vec<(String, String)>,
    local_lib: Option<String>,
    make: String,
    state: Mutex<State>,
    cv: Condvar,
    work_sem: Semaphore,
    /// tasks some dist needs before it can configure, and so everything they need: their
    /// steps take build slots first (PER-84)
    urgent: Mutex<HashSet<TaskId>>,
    /// --scandeps: (task, parent task, distvname, pathname) per dist, in the order reached
    scan_nodes: Mutex<Vec<ScanNode>>,
    integrity: OnceLock<HashMap<String, String>>,
    /// builds nothing waits for (configure deps pinned for the snapshot): run in the
    /// background of execute(), which waits for them before returning
    background: Mutex<Option<std::sync::mpsc::Sender<Dep>>>,
    task_parents: Mutex<HashMap<TaskId, TaskId>>,
    fetch_sem: Semaphore,
    /// unpacks at once: ~130 cached tarballs unpacking together contend for the file
    /// system, and the one a build is waiting on comes out last (PER-58)
    unpack_sem: Semaphore,
    /// lookahead (PER-131): modules to fetch ahead, while execute() runs
    ahead: lookahead::AheadQueue,
    ahead_seen: Mutex<HashSet<String>>,
    /// work_name (AUTHOR/Foo-1.0.tar.gz) -> its lookahead fetch
    ahead_cells: Mutex<HashMap<String, lookahead::AheadCell>>,
    install_lock: Mutex<()>,
    installed_dists: AtomicUsize,
    /// dists that weren't built because their dependencies failed: name => what failed
    bailed: Mutex<BTreeMap<String, Vec<String>>>,
    /// modules no release of which, within what's asked of them, runs on the perl ceiling
    /// (PER-35): module => (the range, the lowest perl a release in it needs)
    perl_refused: Mutex<BTreeMap<String, (String, String)>>,
    /// modules no source could be asked about: every one failed with a network error
    /// (PER-164): module => the errors
    unreachable: Mutex<BTreeMap<String, Vec<String>>>,
    /// modules whose archive couldn't be downloaded, or repository cloned: module => why
    fetch_failed: Mutex<BTreeMap<String, String>>,
    local_versions: Mutex<HashMap<String, Option<String>>>,
    mirror_indexes: Mutex<HashMap<String, IndexCell>>,
    local_index: OnceLock<Option<PackagesIndex>>,
    artifacts: Mutex<Vec<PathBuf>>,
    /// artifact -> the artifacts it needs at build/run time, itself first (no-staging mode)
    closures: Mutex<HashMap<PathBuf, Vec<PathBuf>>>,
    /// artifact -> whether its blib/arch has files (an artifact doesn't change), for PERL5LIB
    arch_files: Mutex<HashMap<PathBuf, bool>>,
    /// artifact -> what each of its dependencies resolved to
    edges: Mutex<HashMap<PathBuf, Vec<crate::resolve::Resolved>>>,
    cpanfile_global: OnceLock<CpanFile>,
    cpanfile_requirements: Mutex<Option<Requirements>>,
    /// target -> the release the project's resolver says to build for it (`Target::pin`)
    target_pins: Mutex<HashMap<String, Found>>,
    /// module -> the build the project's resolver picked for it, and the module's version
    /// there (`seed`)
    picks: Mutex<HashMap<String, (PathBuf, String)>>,
}

pub struct Paths {
    pub home: PathBuf,
    pub cache_dir: PathBuf,
    /// the perl the caller already detected (else `--perl` or the one on PATH)
    pub perl: Option<Perl>,
}

/// A build slot held for a step (`Engine::slot`)
struct Slot<'a> {
    engine: &'a Engine,
    _guard: crate::sync::SemGuard<'a>,
    task: Option<TaskId>,
    step: StepKind,
    started: Instant,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.engine.step_done(self.task, self.step, self.started.elapsed().as_millis() as u64);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum StepKind {
    Configure,
    Build,
    Test,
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
/// then skips the compiler probe of `mute_token_split` (PER-171).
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

/// A dist's name in BEAD_TRACE lines: its build directory's, as the runner's `start`/`step` use
/// What a caught panic said
pub(crate) fn panic_message(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str())).unwrap_or("no message")
}

fn trace_name(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn path_sep() -> &'static str {
    ":"
}

impl Engine {
    pub fn new(mut opts: Options, paths: Paths) -> Result<Engine> {
        let perl = match paths.perl {
            Some(p) if opts.perl.is_none() => p,
            _ => Perl::find(opts.perl.as_deref())?,
        };
        opts.store_install |= opts.final_lib.is_some();
        let target_core = match &opts.target_perl {
            Some(t) => {
                let c = crate::perl::CoreList::load_for(&perl, Some(t));
                if !c.known {
                    anyhow::bail!("Module::CoreList (of {}) does not have target perl {t}", perl.path.display());
                }
                opts.self_contained = true;
                Some(c)
            }
            None => None,
        };
        // cpanm's --verify checked archives against CHECKSUMS from the same mirror, which
        // can't catch a malicious mirror (and its CHECKSUMS signature check was CVE-2020-16154).
        // Accepted for compatibility; it checks nothing.
        if opts.verify {
            eprintln!("! --verify is ignored: CHECKSUMS come from the same mirror as the archives, so they can't detect a tampered mirror.");
            opts.verify = false;
        }
        if opts.artifact_repo.is_some() || opts.store_install {
            // builds see their dependencies' blibs
            opts.no_staging = true;
        }
        // bead sets PERL_MM_OPT/PERL_MB_OPT itself, so a pure-Perl request in the user's
        // (PUREPERL_ONLY=1 / --pureperl-only) becomes --pp, which reaches every build
        if std::env::var("PERL_MM_OPT").is_ok_and(|o| o.split_whitespace().any(|w| w == "PUREPERL_ONLY=1"))
            || std::env::var("PERL_MB_OPT").is_ok_and(|o| o.split_whitespace().any(|w| w == "--pureperl-only"))
        {
            opts.pure_perl = true;
        }
        if opts.store_install && opts.artifact_repo.is_none() {
            // pure-Perl builds of XS dists differ from the default ones: a artifact repository of their own
            let pp = if opts.pure_perl { "-pp" } else { "" };
            opts.artifact_repo = Some(paths.home.join("builds").join(format!("{}-{}{pp}", perl.cfg("version"), perl.archname)));
        }
        if opts.mirrors.is_empty() {
            opts.mirrors.push("https://www.cpan.org/".into());
        }
        let mirrors: Vec<String> = opts.mirrors.iter().map(|m| m.trim_end_matches('/').to_string()).collect();
        // what the run may contact (PER-155): the cooldown's and the perl ceiling's MetaCPAN
        // requests go by the process-wide mode, which this makes at least as strict
        let sources = crate::sources::Sources::for_mirrors(
            if opts.mirror_only { crate::sources::Mode::MirrorOnly } else { crate::sources::Mode::Normal },
            &mirrors.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        crate::sources::restrict(&sources);

        // work directory and build.log, laid out like ~/.cpanm
        let home = paths.home.clone();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        prune_work_dirs(&home.join("work"), opts.auto_cleanup);
        let base = new_work_dir(&home.join("work"), now)?;
        let log_path = base.join("build.log");
        let log = Logger::new(&log_path, opts.quiet, opts.verbose, opts.live)?;
        let latest = home.join("latest-build");
        let _ = std::fs::remove_file(&latest);
        let _ = std::os::unix::fs::symlink(&base, &latest);
        let final_log = home.join("build.log");
        let _ = std::fs::remove_file(&final_log);
        let _ = std::os::unix::fs::symlink(&log_path, &final_log);

        let checker = ModuleChecker::spawn(&perl)?;
        let make = {
            let m = perl.make();
            if crate::perl::which(&m).is_some() { m } else { "make".into() }
        };

        let mut e = Engine {
            work_sem: Semaphore::new(opts.jobs),
            urgent: Mutex::new(HashSet::new()),
            scan_nodes: Mutex::new(vec![]),
            integrity: OnceLock::new(),
            background: Mutex::new(None),
            task_parents: Mutex::new(HashMap::new()),
            fetch_sem: Semaphore::new(16),
            // 1-3 measured the same; each unpack also writes with 4 threads (unpack::untar)
            unpack_sem: Semaphore::new(2),
            ahead: Mutex::new(None),
            ahead_seen: Mutex::new(HashSet::new()),
            ahead_cells: Mutex::new(HashMap::new()),
            opts,
            perl,
            checker,
            target_core,
            core_floor: None,
            perl_ceiling: None,
            perl_ceiling_running: false,
            http: Http::new(),
            log,
            base,
            cache_dir: paths.cache_dir,
            mirrors,
            sources,
            search_inc: vec![],
            perl_lib_dirs: vec![],
            env: vec![],
            local_lib: None,
            make,
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            install_lock: Mutex::new(()),
            installed_dists: AtomicUsize::new(0),
            bailed: Mutex::new(BTreeMap::new()),
            unreachable: Mutex::new(BTreeMap::new()),
            fetch_failed: Mutex::new(BTreeMap::new()),
            perl_refused: Mutex::new(BTreeMap::new()),
            local_versions: Mutex::new(HashMap::new()),
            mirror_indexes: Mutex::new(HashMap::new()),
            local_index: OnceLock::new(),
            artifacts: Mutex::new(vec![]),
            closures: Mutex::new(HashMap::new()),
            arch_files: Mutex::new(HashMap::new()),
            edges: Mutex::new(HashMap::new()),
            cc_ok: std::sync::Arc::new(OnceLock::new()),
            cc_quiet: OnceLock::new(),
            cpanfile_global: OnceLock::new(),
            cpanfile_requirements: Mutex::new(None),
            target_pins: Mutex::new(HashMap::new()),
            picks: Mutex::new(HashMap::new()),
        };
        e.log.chat(&format!(
            "bead ({}) {} on perl {} built for {}\nWork directory is {}\n",
            crate::NAME,
            env!("CARGO_PKG_VERSION"),
            e.perl.version,
            e.perl.archname,
            e.base.display()
        ));
        e.bootstrap_local_lib();
        let cc_cache_dir = e.cache_dir.clone();
        e.start_cc_probe(&cc_cache_dir);
        Ok(e)
    }

    /// Find out in the background whether this perl can build XS, the way ExtUtils::CBuilder
    /// does (compile and link a loadable object), once per perl and compiler; when it can,
    /// configure steps get Bead::HasCompiler, which answers ExtUtils::HasCompiler's plain
    /// question without compiling again (~200ms each for Moose, Package-Stash, ...).
    fn start_cc_probe(&self, cache_dir: &Path) {
        const CC_PROBE: &str = "my $ok = ExtUtils::CBuilder->new(quiet => 1)->have_compiler ? 1 : 0; \
            open my $f, '>', $ARGV[0] or exit 2; print $f $ok; close $f; rename $ARGV[0], $ARGV[1]; exit !$ok";
        if !self.opts.no_staging || self.opts.pure_perl || std::env::var_os("BEAD_NO_CC_CACHE").is_some() || crate::disabled("cc-probe") {
            return;
        }
        let cell = self.cc_ok.clone();
        let perl = self.perl.path.clone();
        let mtime = std::fs::metadata(&perl).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        let key = format!("{}\n{}\n{}\n{}\n{}", perl.display(), mtime, self.perl.cfg("cc"), std::env::var("SDKROOT").unwrap_or_default(), std::env::var("DEVELOPER_DIR").unwrap_or_default());
        let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3));
        let cache = cache_dir.join(format!("cc-probe-{hash:016x}"));
        let runtime = || crate::carmel::runtime_lib("hascompiler", &[("Bead/HasCompiler.pm", include_str!("runtime/Bead/HasCompiler.pm"))]).ok();
        if let Ok(v) = std::fs::read_to_string(&cache) {
            let _ = cell.set(if v.trim() == "1" { runtime() } else { None });
            return;
        }
        if let Some(d) = cache.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // the probe writes the cache itself, so a bead that's done first (one small dist)
        // still leaves the answer for the next run
        let tmp = crate::atomic::temp_path(&cache);
        let child = std::process::Command::new(&perl)
            .args(["-MExtUtils::CBuilder", "-e", CC_PROBE])
            .arg(&tmp)
            .arg(&cache)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        std::thread::spawn(move || {
            let ok = child.and_then(|mut c| c.wait()).is_ok_and(|s| s.success());
            crate::trace::mark(|| format!("compiler probe: {ok}"));
            let _ = cell.set(if ok { runtime() } else { None });
        });
    }

    // ---- local::lib -------------------------------------------------------------

    fn bootstrap_local_lib(&mut self) {
        let mut perl_lib = vec![self.perl.cfg("archlibexp").to_string(), self.perl.cfg("privlibexp").to_string()];
        if self.opts.self_contained && !self.opts.exclude_vendor {
            perl_lib.insert(0, self.perl.cfg("vendorlibexp").to_string());
            perl_lib.insert(0, self.perl.cfg("vendorarch").to_string());
        }
        self.perl_lib_dirs = perl_lib.into_iter().filter(|s| !s.is_empty()).collect();

        if let Some(ll) = self.opts.local_lib.clone() {
            self.setup_local_lib(&ll, false);
            return;
        }
        if let (Ok(root), Ok(_)) = (std::env::var("PERL_LOCAL_LIB_ROOT"), std::env::var("PERL_MM_OPT"))
            && let Some(first) = root.split(path_sep()).find(|s| !s.is_empty()) {
                self.setup_local_lib(first, true);
                return;
            }
        self.search_inc = self.perl.inc.clone();
        let writable = |p: &str| {
            let p = Path::new(p);
            p.is_dir() && std::fs::metadata(p).map(|m| !m.permissions().readonly()).unwrap_or(false) && access_w(p)
        };
        if self.opts.sudo || (writable(self.perl.cfg("installsitelib")) && writable(self.perl.cfg("installsitebin"))) {
            return;
        }
        if std::env::var("PERL_MM_OPT").is_ok() && (std::env::var("MODULEBUILDRC").is_ok() || std::env::var("PERL_MB_OPT").is_ok()) {
            return;
        }
        let home = std::env::var("HOME").unwrap_or_default();
        self.setup_local_lib(&format!("{home}/perl5"), false);
        self.log.diag(
            &format!(
                "!\n! Can't write to {} and {}: Installing modules to {}/perl5\n! To turn off this warning, you have to do one of the following:\n!   - run me as a root or with --sudo option (to install to {} and {})\n!   - Configure local::lib in your existing shell to set PERL_MM_OPT etc.\n!   - Install local::lib by running the following commands\n!\n!         cpanm --local-lib=~/perl5 local::lib && eval $(perl -I ~/perl5/lib/perl5/ -Mlocal::lib)\n!\n",
                self.perl.cfg("installsitelib"),
                self.perl.cfg("installsitebin"),
                home,
                self.perl.cfg("installsitelib"),
                self.perl.cfg("installsitebin")
            ),
            true,
        );
    }

    fn setup_local_lib(&mut self, base: &str, no_env: bool) {
        let base = crate::options::expand_tilde(if base == "_" { "~/perl5" } else { base });
        let base = std::path::absolute(&base).map(|p| p.to_string_lossy().into_owned()).unwrap_or(base);
        let lib = format!("{base}/lib/perl5");
        let arch = format!("{}/{}", lib, self.perl.archname);
        let mut inc = vec![arch, lib.clone()];
        // what's already in the final lib satisfies dependencies too
        let mut lib = lib;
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
        if !no_env {
            let join = |new: String, var: &str| match std::env::var(var) {
                Ok(old) if !old.is_empty() => format!("{}{}{}", new, path_sep(), old),
                _ => new,
            };
            self.env.push(("PERL_MM_OPT".into(), format!("INSTALL_BASE={base}")));
            self.env.push(("PERL_MB_OPT".into(), format!("--install_base \"{base}\"")));
            self.env.push(("PERL5LIB".into(), join(lib, "PERL5LIB")));
            self.env.push(("PATH".into(), join(format!("{base}/bin"), "PATH")));
            self.env.push(("PERL_LOCAL_LIB_ROOT".into(), join(base.clone(), "PERL_LOCAL_LIB_ROOT")));
        }
        self.local_lib = Some(base);
    }

    fn env_get(&self, key: &str) -> Option<String> {
        self.env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).or_else(|| std::env::var(key).ok())
    }

    // ---- top level --------------------------------------------------------------

    /// Run cpanm's main loop over the targets. Returns true if all succeeded.
    pub fn run(&self) -> bool {
        self.execute().ok()
    }

    /// Install the command line's targets
    pub fn execute(&self) -> BuildReport {
        self.build_targets(self.opts.argv.iter().map(|a| Target::parse(a)).collect())
    }

    /// Install `targets`. An engine can be asked again: what it resolved, built or failed
    /// before stands, and only what's new is worked on.
    pub fn build_targets(&self, targets: Vec<Target>) -> BuildReport {
        crate::trace::mark(|| "engine run".into());
        let report = std::thread::scope(|s| {
            let (tx, rx) = std::sync::mpsc::channel::<Dep>();
            *self.background.lock().unwrap() = Some(tx);
            s.spawn(move || {
                for dep in rx {
                    // past the thread budget, the queue's worker installs it itself
                    let install = move || {
                        self.install_dep(&dep.module, 1, Some(&dep.version), None, Some(&dep));
                    };
                    match crate::threads::slot("queued dependency") {
                        Some(slot) => {
                            s.spawn(move || {
                                let _slot = slot;
                                install()
                            });
                        }
                        None => install(),
                    }
                }
            });
            let report = self.with_lookahead(s, || self.execute_roots(targets));
            // closes the channel: the worker ends once the queue is drained, and the scope
            // waits for the builds still running
            *self.background.lock().unwrap() = None;
            report
        });
        crate::threads::trace_summary();
        self.log.finish();
        report
    }

    fn execute_roots(&self, targets: Vec<Target>) -> BuildReport {
        {
            let mut pins = self.target_pins.lock().unwrap();
            for t in &targets {
                if let Some(p) = &t.pin {
                    pins.insert(t.spec.clone(), p.clone());
                }
            }
        }
        let targets: Vec<(String, Option<String>)> = targets.into_iter().map(|t| (t.spec, t.version)).collect();
        // the targets' trees build in parallel, like dependencies do (they were one after
        // another: a cpanfile's requires waited for each other); results in argument order
        // every target's requirement is known before any lookup (Try::Tiny '< 0.30' in the
        // cpanfile bounds Plack's Try::Tiny too)
        if self.global_merge() {
            let mut st = self.state.lock().unwrap();
            for (m, v) in &targets {
                st.work.want(m, v.as_deref());
            }
        }
        let parallel = self.opts.jobs > 1 && self.opts.cmd != Cmd::Uninstall && targets.len() > 1
            // a test hook: makes discovery order deterministic (tests/bead/t/global_merge.t)
            && std::env::var_os("BEAD_SERIAL_ROOTS").is_none();
        let outcomes: Vec<DepOutcome> = if parallel {
            crate::threads::par_map(&targets, "target", |(m, _)| self.started(m), || DepOutcome::Failed, |(m, v)| self.install_module(m, 0, v.as_deref(), None))
        } else {
            targets
                .iter()
                .map(|(module, version)| {
                    if self.opts.cmd == Cmd::Uninstall {
                        if self.uninstall_module(module) { DepOutcome::Satisfied } else { DepOutcome::Failed }
                    } else {
                        self.install_module(module, 0, version.as_deref(), None)
                    }
                })
                .collect()
        };
        let roots: Vec<(String, DepOutcome)> = targets.into_iter().map(|(m, _)| m).zip(outcomes).collect();
        if self.opts.scandeps {
            self.dump_scandeps();
        }
        let n = self.installed_dists.load(Ordering::SeqCst);
        // with a final lib the caller reports what was installed into it
        if n > 0 && !self.opts.store_install && !self.opts.no_summary {
            self.log.diag(&format!("{} {} installed\n", n, if n > 1 { "distributions" } else { "distribution" }), true);
        }
        BuildReport { roots }
    }

    /// cpanm's dump_scandeps. A dist's parent is the nearest dist that asked for it; siblings
    /// are in name order (they're scanned in parallel, so arrival order isn't stable).
    fn dump_scandeps(&self) {
        let nodes = self.scan_nodes.lock().unwrap().clone();
        let parents = self.task_parents.lock().unwrap().clone();
        let ids: std::collections::HashSet<TaskId> = nodes.iter().map(|n| n.0).collect();
        // a parent task that made no node (it was satisfied) can't be one; walk up past it
        let node_parent = |mut p: Option<TaskId>| {
            while let Some(t) = p {
                if ids.contains(&t) {
                    return Some(t);
                }
                p = parents.get(&t).copied();
            }
            None
        };
        let mut children: HashMap<Option<TaskId>, Vec<usize>> = HashMap::new();
        for (i, n) in nodes.iter().enumerate() {
            children.entry(node_parent(n.1)).or_default().push(i);
        }
        for v in children.values_mut() {
            v.sort_by(|a, b| nodes[*a].2.cmp(&nodes[*b].2));
        }
        // roots stay in command-line order
        if let Some(r) = children.get_mut(&None) {
            r.sort();
        }
        fn walk(i: usize, depth: usize, nodes: &[ScanNode], children: &HashMap<Option<TaskId>, Vec<usize>>, out: &mut dyn FnMut(usize, usize, bool)) {
            out(i, depth, true);
            for &c in children.get(&Some(nodes[i].0)).map(|v| v.as_slice()).unwrap_or(&[]) {
                walk(c, depth + 1, nodes, children, out);
            }
            out(i, depth, false);
        }
        let roots = children.get(&None).cloned().unwrap_or_default();
        match self.opts.format.as_str() {
            "tree" => {
                for &r in &roots {
                    walk(r, 0, &nodes, &children, &mut |i, d, pre| {
                        if pre {
                            if d == 0 { println!("{}", nodes[i].2) } else { println!("{}\\_ {}", " ".repeat(d - 1), nodes[i].2) }
                        }
                    });
                }
            }
            "dist" | "dists" => {
                for &r in &roots {
                    walk(r, 0, &nodes, &children, &mut |i, _, pre| {
                        if !pre {
                            println!("{}", nodes[i].3.as_ref().map(|p| p.trim_start_matches("authors/id/").to_string()).unwrap_or_else(|| nodes[i].2.clone()));
                        }
                    });
                }
            }
            "json" | "yaml" => {
                fn tree(i: usize, nodes: &[ScanNode], children: &HashMap<Option<TaskId>, Vec<usize>>) -> serde_json::Value {
                    let kids: Vec<_> = children.get(&Some(nodes[i].0)).map(|v| v.iter().map(|&c| tree(c, nodes, children)).collect()).unwrap_or_default();
                    serde_json::json!([{ "distvname": nodes[i].2, "pathname": nodes[i].3 }, kids])
                }
                let v: Vec<_> = roots.iter().map(|&r| tree(r, &nodes, &children)).collect();
                if self.opts.format == "yaml" {
                    self.log.diag("--format yaml isn't supported; printing JSON\n", true);
                }
                print!("{}", serde_json::Value::Array(v));
            }
            f => self.log.diag(&format!("Unknown format: {f}\n"), true),
        }
    }

    // ---- task bookkeeping -------------------------------------------------------

    fn finish(&self, id: TaskId, outcome: DepOutcome) {
        // poisoned by a task that panicked holding it: the others still have to finish
        let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        st.done.insert(id, outcome);
        st.waits.remove(&id);
        drop(st);
        self.cv.notify_all();
    }

    /// Wait for `other` on behalf of `me` and return its outcome. None (without waiting)
    /// if that would be a cycle.
    fn wait_for(&self, me: Option<TaskId>, other: TaskId) -> Option<DepOutcome> {
        let mut st = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(o) = st.done.get(&other) {
            return Some(o.clone());
        }
        if let Some(me) = me {
            if me == other || st.reaches(other, me) {
                return None;
            }
            st.waits.entry(me).or_default().insert(other);
        }
        while !st.done.contains_key(&other) {
            st = self.cv.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        if let Some(me) = me
            && let Some(w) = st.waits.get_mut(&me) {
                w.remove(&other);
            }
        st.done.get(&other).cloned()
    }

    // ---- install_module ---------------------------------------------------------

    fn install_module(&self, module: &str, depth: usize, version: Option<&str>, parent: Option<TaskId>) -> DepOutcome {
        self.install_dep(module, depth, version, parent, None)
    }

    fn install_dep(&self, module: &str, depth: usize, version: Option<&str>, parent: Option<TaskId>, dep: Option<&Dep>) -> DepOutcome {
        let mut job = Job::new(&self.log);

        // seen: wait for the job already working on it (cpanm: "Already tried")
        let mut waited = false;
        let id = loop {
            let mut st = self.state.lock().unwrap();
            let narrowed = !waited && self.global_merge() && st.work.want(module, version);
            if let Some(&other) = st.modules.get(module) {
                // a requirement that rules out what the module resolved to: resolve it again
                // (the resolver picks the artifact that satisfies everything)
                let stale = (narrowed || waited) && st.work.stale(module);
                if !stale {
                    drop(st);
                    if waited {
                        return self.wait_for(parent, other).unwrap_or(DepOutcome::Satisfied);
                    }
                    if self.is_urgent() {
                        self.urgent.lock().unwrap().insert(other);
                    }
                    job.chat(&format!("Already tried {module}. Skipping.\n"));
                    // a cycle: proceed as cpanm does (the dependency check afterwards decides)
                    let Some(outcome) = self.wait_for(parent, other) else { return DepOutcome::Satisfied };
                    // this requirement narrowed what's wanted while `other` was still
                    // resolving, so its pick may not fit: look again (PER-117)
                    if self.global_merge() && narrowed {
                        waited = true;
                        continue;
                    }
                    return outcome;
                }
                st.work.requeue(module);
            }
            let id = st.new_task();
            st.modules.insert(module.to_string(), id);
            if let Some(p) = parent {
                st.waits.entry(p).or_default().insert(id);
            }
            break id;
        };
        let urgent = self.is_urgent();
        if urgent {
            self.urgent.lock().unwrap().insert(id);
        }
        let _scope = TaskScope::enter(Some(id), urgent);
        if self.opts.scandeps
            && let Some(p) = parent
        {
            self.task_parents.lock().unwrap().insert(id, p);
        }
        // look up what every requirement seen so far allows, not just this one's
        let merged = self.global_merge().then(|| self.state.lock().unwrap().work.merged(module)).flatten();
        let version = merged.as_deref().or(version);
        // a test hook: holds a module's lookup open, so another requirement on it arrives
        // while it resolves (tests/bead/t/global_merge_inflight.t)
        if let Some(hold) = std::env::var_os("BEAD_TEST_HOLD_RESOLVE")
            && hold.to_str() == Some(module)
        {
            std::thread::sleep(Duration::from_secs(3));
        }
        // a bug that panics fails this module, not the run: its waiters must wake (PER-163)
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // a test hook: a bug in a task (tests/bead/t/task_panic.t)
            if std::env::var_os("BEAD_TEST_PANIC_INSTALL").is_some_and(|m| m.to_str() == Some(module)) {
                panic!("BEAD_TEST_PANIC_INSTALL {module}");
            }
            self.install_module_inner(&mut job, id, module, depth, version, dep)
        }))
        .unwrap_or_else(|p| {
            job.fail(&format!("Installing {module} failed: bead panicked ({}). This is a bug in bead.", panic_message(&*p)), true);
            DepOutcome::Failed
        });
        self.finish(id, outcome.clone());
        outcome
    }

    /// Has a thread started on `module`? Then another asking for it only waits for it
    fn started(&self, module: &str) -> bool {
        self.state.lock().unwrap().modules.contains_key(module)
    }

    /// Installs into the artifact repository merge requirements across the whole tree, as Carmel and cpm do (a
    /// module gets one version); cpanm installs resolve each one where it's met
    fn global_merge(&self) -> bool {
        self.opts.artifact_repo.is_some()
    }

    fn install_module_inner(&self, job: &mut Job, id: TaskId, module: &str, depth: usize, version: Option<&str>, dep: Option<&Dep>) -> DepOutcome {
        let ranged = version.is_some_and(|v| !v.is_empty() && v != "0");
        let keep = match self.opts.keep_satisfying_targets {
            KeepSatisfying::No => false,
            KeepSatisfying::Ranged => ranged,
            // a git checkout's version can't be compared, so it's installed again (as cpm does)
            KeepSatisfying::All => !self.cpanfile_global.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| o.git.is_some()),
        };
        if self.opts.skip_satisfied || (depth == 0 && keep) {
            let (ok, local) = self.check_module(module, version.unwrap_or("0"));
            if ok {
                let installed = local.unwrap_or_default();
                let quiet = self.opts.quiet_satisfied_targets && depth == 0;
                job.emit(&Event::Satisfied { module, version: &installed, latest: false, quiet });
                let msg = format!("You have {module} ({installed})\n");
                if quiet {
                    job.chat(&msg);
                } else {
                    job.diag(&msg, true);
                }
                return DepOutcome::Satisfied;
            }
        }

        let _ = (take_lookup_errors(), take_fetch_error());
        let Some(mut dist) = self.picked(module, version).or_else(|| self.resolve_name(job, module, version, dep)) else {
            let what = match version {
                Some(v) => format!("{module} ({v})"),
                None => module.to_string(),
            };
            job.emit(&Event::ResolveFailed { module });
            // no source could be asked: the network, not CPAN, is why (bead's own commands
            // say it in their error)
            let errors = take_lookup_errors();
            if !errors.is_empty() {
                let list: String = errors.iter().map(|e| format!("\n!   {e}")).collect();
                job.diag(&format!("! Couldn't reach any source to look {module} up:{list}\n"), !self.opts.no_summary);
                self.unreachable.lock().unwrap().insert(module.to_string(), errors);
            }
            // a git target that didn't clone
            if let Some(e) = take_fetch_error() {
                self.fetch_failed.lock().unwrap().insert(module.to_string(), e);
            }
            // bead's own commands explain a missing module themselves
            job.fail(&format!("Couldn't find module or a distribution {what}"), !self.opts.no_summary);
            return DepOutcome::Failed;
        };
        // a module the cpanfile takes from a url or git has no CPAN name: cpm names it by that
        let is_package = !module.is_empty() && module.split("::").all(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let uri = (dist.distvname.is_empty() && is_package).then(|| dist.git.as_deref().or(dist.uris.first().map(String::as_str))).flatten();
        job.emit(&Event::Resolved { module, dist: &dist.distvname, pathname: dist.pathname.as_deref(), uri });
        // another package of a dist the cpanfile takes from git, a url or a dist path
        // (XML::SAX::DocumentLocator, with XML::SAX pinned to a repo): the pinned build, not
        // CPAN's, which would be built too and shadow it in the snapshot (PER-122)
        if dist.source == crate::dist::Source::Cpan
            && dep.is_none_or(|d| d.git.is_none() && d.url.is_none() && d.dist.is_none())
            && let Some(pinned) = self.cpanfile_global.get().and_then(|cf| {
                cf.options.iter().find(|(m, o)| m.as_str() != module && (o.git.is_some() || o.url.is_some() || o.dist.is_some()) && m.replace("::", "-") == dist.dist).map(|(m, _)| m.clone())
            })
        {
            job.chat(&format!("{module} is in {}, which the cpanfile takes from elsewhere for {pinned}\n", dist.dist));
            return self.install_dep(&pinned, depth, None, Some(id), None);
        }
        // a release that needs a newer perl than the cpanfile's requires 'perl' is passed over
        // (PER-35), by what's known before it's fetched (the artifact's META when it's built,
        // else MetaCPAN's answer if it's cached), then by the archive's META. Each pass of
        // the loop is a release; a few, in case META lies
        let ceiling = self.perl_ceiling.as_ref().filter(|_| self.perl_ceiling_applies(module, version, &dist, dep));
        let mut tries = 0;
        let mut working = false;
        let dir = loop {
            // a pass for another release lets go of the last one's lock before it waits on anything
            job.build_lock = None;
            if self.global_merge()
                && let Some(v) = dist.module_version.clone().or_else(|| (!dist.version.is_empty()).then(|| dist.version.clone()))
            {
                self.state.lock().unwrap().work.choose(module, v);
            }

            // a dist with no CPAN name by what it's built from: two targets naming the same
            // archive (a path and a file: url) build it once (PER-192)
            let key = if dist.distvname.is_empty() { source_key(&dist) } else { Some(dist.distvname.clone()) };
            if let Some(key) = key {
                let mut st = self.state.lock().unwrap();
                match st.dists.get(&key) {
                    Some(&other) if other != id => {
                        drop(st);
                        job.chat(&format!("Already tried {}. Skipping.\n", if dist.distvname.is_empty() { module } else { &dist.distvname }));
                        return self.wait_for(Some(id), other).unwrap_or(DepOutcome::Satisfied);
                    }
                    _ => {
                        st.dists.insert(key, id);
                    }
                }
            }

            if self.opts.cmd == Cmd::Info {
                println!("{}/{}", dist.cpanid, dist.filename);
                return DepOutcome::Satisfied;
            }

            if let Some(dmod) = dist.module.clone() {
                let mv = dist.module_version.clone().unwrap_or_default();
                if !satisfy_version(&mv, version.unwrap_or("0")) {
                    job.diag(&format!("Found {} {} which doesn't satisfy {}.\n", dmod, mv, version.unwrap_or("")), !self.opts.no_summary);
                    return DepOutcome::Failed;
                }
                let requirement = match &dist.module_version {
                    Some(v) if !v.is_empty() => format!("{}{}", if version.is_some() { "==" } else { "" }, v),
                    _ => "0".into(),
                };
                let (ok, local) = self.check_module(&dmod, &requirement);
                if self.opts.skip_installed && ok {
                    let installed = local.unwrap_or_default();
                    job.emit(&Event::Satisfied { module: &dmod, version: &installed, latest: true, quiet: self.opts.quiet_satisfied_targets });
                    let msg = format!("{dmod} is up to date. ({installed})\n");
                    if self.opts.quiet_satisfied_targets {
                        job.chat(&msg);
                    } else {
                        job.diag(&msg, true);
                    }
                    return DepOutcome::Satisfied;
                }
            }

            if dist.dist == "perl" {
                job.diag(&format!("skipping {}\n", dist.pathname.clone().unwrap_or_default()), false);
                return DepOutcome::Satisfied;
            }

            if let Some(c) = ceiling.filter(|_| tries < 4) {
                let want = match self.prebuilt(&dist) {
                    Some(p) => crate::store::load_meta(&p).and_then(|m| meta_perl(&m)),
                    None => dist.pathname.as_deref().and_then(|p| crate::cooldown::cached_release_perl(&self.cache_dir, &crate::dist::expand_pause_path(p))),
                };
                match self.older_for_perl(job, module, version, &dist, want, c) {
                    PerlPick::Older(older) => {
                        (dist, tries) = (*older, tries + 1);
                        continue;
                    }
                    PerlPick::Refused => return DepOutcome::Failed,
                    PerlPick::Fits => {}
                }
            }

            let pref = self.pref(&dist);
            if let Some(a) = pref.as_deref().filter(|a| a.disabled) {
                job.fail(&format!("{} is disabled by distroprefs {}", dist.distvname, a.label), true);
                return DepOutcome::Failed;
            }
            // not built yet: another process sharing the artifact repository may be building
            // it, so wait for that one and look again
            if self.prebuilt(&dist).is_none() {
                job.build_lock = self.lock_build(job, &dist);
            }
            if let Some(prebuilt) = self.prebuilt(&dist) {
                job.build_lock = None;
                if let Some(a) = &pref {
                    self.announce_pref(job, &dist, a);
                }
                return self.install_prebuilt(job, id, &dist, &prebuilt, depth);
            }

            if !std::mem::replace(&mut working, true) {
                job.emit(&Event::Working { module });
            }

            let dir = match dist.dir.clone() {
                Some(d) => Some(d),
                None => self.fetch_module(job, &mut dist),
            };
            let Some(dir) = dir else {
                let why = take_fetch_error().unwrap_or_default();
                let name = if dist.distvname.is_empty() { dist.uris.first().map(|u| mask_uri_passwords(u)).unwrap_or_default() } else { dist.distvname.clone() };
                job.fail(&format!("Failed to fetch distribution {name}{}", if why.is_empty() { String::new() } else { format!(": {why}") }), true);
                self.fetch_failed.lock().unwrap().insert(module.to_string(), why);
                return DepOutcome::Failed;
            };
            if let Some(c) = ceiling.filter(|_| tries < 4) {
                match self.older_for_perl(job, module, version, &dist, Meta::load_first(&dir, &["META.json", "META.yml"]).and_then(|(_, m)| meta_perl(&m)), c) {
                    PerlPick::Older(older) => {
                        (dist, tries) = (*older, tries + 1);
                        continue;
                    }
                    PerlPick::Refused => return DepOutcome::Failed,
                    PerlPick::Fits => {}
                }
            }
            break dir;
        };
        if let Some(a) = self.pref(&dist) {
            self.announce_pref(job, &dist, &a);
            if !a.patches.is_empty() {
                job.chat(&format!("Applying {} patch(es) from distroprefs {}\n", a.patches.len(), a.label));
                if let Err(e) = crate::distroprefs::apply_patches(&a, &dir, &|s| self.log.log(s)) {
                    job.fail(&format!("{e} to {} (distroprefs {}). See {} for details.", dist.distvname, a.label, self.log.path.display()), true);
                    return DepOutcome::Failed;
                }
            }
        }
        job.chat(&format!("Entering {}\n", dir.display()));

        // cpanm --look: a shell in the unpacked distribution
        if self.opts.cmd == Cmd::Look {
            let Ok(shell) = std::env::var("SHELL") else {
                job.fail("Can't look: SHELL isn't set", true);
                return DepOutcome::Failed;
            };
            job.diag(&format!("Entering {} with {shell}\n", dir.display()), true);
            let ok = std::process::Command::new(&shell).current_dir(&dir).status().is_ok_and(|s| s.success());
            return if ok { DepOutcome::Satisfied } else { DepOutcome::Failed };
        }

        let outcome = self.build_stuff(job, id, module, &dist, &dir, depth);
        job.build_lock = None;
        crate::trace::mark(|| format!("done {}", trace_name(&dir)));
        outcome
    }

    // ---- artifact repository -----------------------------------------------------------

    /// The cpanfile's build options (configure_args, env) for this dist, when it has any:
    /// set on the module the dist is resolved for, on its main module (DBD::mysql for
    /// DBD-mysql), wherever it appears in the tree (PER-73), or on a module pinned to this
    /// release by `dist` (PER-166)
    fn build_options(&self, dist: &Dist) -> Option<&crate::cpanfile::ModuleOptions> {
        let cf = self.cpanfile_global.get()?;
        let pinned = |o: &crate::cpanfile::ModuleOptions| dist.pathname.is_some() && o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()) == dist.pathname;
        cf.options.iter().find(|(m, o)| o.build_key().is_some() && (dist.module.as_deref() == Some(m.as_str()) || m.replace("::", "-") == dist.dist || pinned(o))).map(|(_, o)| o)
    }

    /// The artifact repository's owner directory for a build: the PAUSE id ("" for a git or local build),
    /// with `@KEY` when it was made with build options, so it never stands in for a plain one
    fn store_owner(&self, dist: &Dist, cpanid: &str) -> String {
        match crate::distroprefs::build_key(self.build_options(dist), self.pref(dist).as_deref()) {
            Some(k) => format!("{}@{k}", if cpanid.is_empty() { "_" } else { cpanid }),
            None => cpanid.to_string(),
        }
    }

    /// The distroprefs document for this dist (CPAN.pm's, for a CPAN release): the first
    /// that matches its PAUSE path and main module, on this perl
    fn pref(&self, dist: &Dist) -> Option<std::sync::Arc<crate::distroprefs::Applied>> {
        if dist.dir.is_some() {
            return None;
        }
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref());
        for w in prefs.take_load_warnings() {
            self.log.diag(&format!("! {w}\n"), true);
        }
        prefs.for_pathname(dist.pathname.as_deref(), &self.perl)
    }

    /// Say that a build follows a distroprefs document (it depends on the user's own
    /// files), with its notes, and once per document what bead ignores in it
    fn announce_pref(&self, job: &mut Job, dist: &Dist, a: &crate::distroprefs::Applied) {
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref());
        job.diag(&format!("Applying distroprefs {} to {}\n", a.label, dist.distvname), true);
        for n in &a.notes {
            job.diag(&format!("  {}\n", n.trim_end().replace('\n', "\n  ")), true);
        }
        if !a.unsupported.is_empty() && prefs.once(&a.label) {
            job.diag(&format!("! distroprefs {}: bead ignores {}\n", a.label, a.unsupported.join(", ")), true);
        }
    }

    /// A build of this dist may be an artifact already in the artifact repository: a CPAN
    /// release, not a forced rebuild
    fn reuses_artifact(&self, dist: &Dist) -> bool {
        !self.opts.rebuild && !dist.distvname.is_empty() && dist.source == Source::Cpan
    }

    /// The dist's build lock (PER-193), for a CPAN release built into the artifact
    /// repository: taken at once, or after waiting for the process that holds it. Held
    /// while this job fetches, configures, builds and imports the dist, and let go while it
    /// waits for anything else (install_deps), so two processes never wait on each other.
    fn lock_build(&self, job: &mut Job, dist: &Dist) -> Option<crate::store::BuildLock> {
        let repo = self.opts.artifact_repo.as_ref()?;
        if dist.distvname.is_empty() || dist.source != Source::Cpan {
            return None;
        }
        let path = crate::store::BuildLock::path(repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname)
            .map_err(|e| self.log.log(&format!("-> no build lock: {e}\n")))
            .ok()?;
        self.take_build_lock(job, &path, &dist.distvname)
    }

    fn take_build_lock(&self, job: &mut Job, path: &Path, name: &str) -> Option<crate::store::BuildLock> {
        let lock = crate::store::BuildLock::take(path, name, false).and_then(|l| match l {
            Some(l) => Ok(Some(l)),
            None => {
                job.emit(&Event::WaitingForBuild { dist: name });
                crate::store::BuildLock::take(path, name, true)
            }
        });
        lock.unwrap_or_else(|e| {
            // building without it is what bead did before: the first import still wins
            self.log.log(&format!("-> can't lock {}: {e}\n", path.display()));
            None
        })
    }

    fn prebuilt(&self, dist: &Dist) -> Option<PathBuf> {
        if let Some(dir) = &dist.prebuilt {
            return Some(dir.clone());
        }
        let repo = self.opts.artifact_repo.as_ref()?;
        if !self.reuses_artifact(dist) {
            return None;
        }
        let dir = crate::store::artifact_dir(repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname).ok()?;
        dir.join("blib/meta/install.json").is_file().then_some(dir)
    }

    /// Use a prebuilt artifact: satisfy its dependencies, then copy its blib into the lib.
    fn install_prebuilt(&self, job: &mut Job, id: TaskId, dist: &Dist, dir: &Path, depth: usize) -> DepOutcome {
        job.emit(&Event::UsingArtifact { dir });
        let meta = crate::store::load_meta(dir).unwrap_or_default();
        // it's built: what its users need is its runtime dependencies, not its build ones
        // (a target's with the features asked for, as when it's built here)
        let deps = match meta.effective_prereqs(&self.features_for(&meta, depth)).and_then(|p| deps_from_prereqs(&p, &["runtime"], &self.opts.install_types)) {
            Ok(d) => d,
            Err(e) => {
                job.fail(&format!("{}: {e}", dist.distvname), true);
                return DepOutcome::Failed;
            }
        };
        if !self.install_deps_bailout(job, id, &dist.distvname, depth, &deps) {
            return DepOutcome::Failed;
        }
        if let Some(base) = &self.local_lib
            && !self.opts.no_staging
        {
            let _g = self.install_lock.lock().unwrap();
            if let Err(e) = crate::store::rollout(&self.perl.path, dir, Path::new(base), &self.perl.archname, None) {
                job.fail(&format!("Installing the artifact {} failed: {}", dist.distvname, e), true);
                return DepOutcome::Failed;
            }
        }
        job.emit(&Event::Finished { dist: &dist.distvname, how: Done::Prebuilt { into_lib: !self.opts.store_install } });
        self.artifacts.lock().unwrap().push(dir.to_path_buf());
        self.record_closure(dir, job);
        DepOutcome::Artifact(dir.to_path_buf())
    }

    fn record_closure(&self, artifact: &Path, job: &Job) {
        if self.opts.no_staging {
            let mut c = vec![artifact.to_path_buf()];
            c.extend(job.closure.iter().filter(|p| p.as_path() != artifact).cloned());
            self.closures.lock().unwrap().insert(artifact.to_path_buf(), c);
            let e = job.providers.iter().filter(|r| r.to.as_deref() != Some(artifact)).cloned().collect();
            self.edges.lock().unwrap().insert(artifact.to_path_buf(), e);
        }
    }

    /// What the run resolved, as the project's resolver records its walk: the builds, what
    /// each of their dependencies resolved to with the phases that ask for it, and the
    /// targets as the roots (no-staging builds only).
    pub fn graph(&self, report: &BuildReport) -> crate::resolve::GraphRec {
        let roots = report.roots.iter().filter_map(|(m, o)| match o {
            DepOutcome::Artifact(p) => Some(crate::resolve::Resolved { module: m.clone(), req: String::new(), phases: 0, to: Some(p.clone()) }),
            _ => None,
        });
        crate::resolve::GraphRec::from_builds(&self.artifacts(), &self.edges.lock().unwrap(), roots)
    }

    /// The index a `snapshot` resolver (Lookup::Pins where it's listed) reads, without the
    /// pins-first lookup set_local_index adds. Both are the same snapshot when both are set.
    pub fn set_pins_index(&mut self, index: PackagesIndex) {
        let _ = self.local_index.set(Some(index));
    }

    /// Count a module in perl's own lib as core only at `core`'s version (see `core_floor`)
    pub fn set_core_floor(&mut self, core: crate::perl::CoreList) {
        self.core_floor = Some(core);
    }

    /// Pass over releases that need a newer perl than `v` (the cpanfile's `requires 'perl'`,
    /// or with `running`, the perl in use) for the newest older release that fits (PER-35)
    pub fn set_perl_ceiling(&mut self, v: Version, running: bool) {
        self.perl_ceiling = Some(v);
        self.perl_ceiling_running = running;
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
        *self.picks.lock().unwrap() = picks;
    }

    /// The resolver's pick for `module`, when it has one that fits `version`: its build in
    /// the artifact repository, as a dist with nothing to look up, fetch or build
    fn picked(&self, module: &str, version: Option<&str>) -> Option<Dist> {
        if self.opts.rebuild || !self.global_merge() {
            return None;
        }
        let (dir, v) = self.picks.lock().unwrap().get(module).cloned()?;
        if !satisfy_version(&v, version.unwrap_or("0")) || !dir.join("blib/meta/install.json").is_file() {
            return None;
        }
        let a = crate::store::Artifact::load(&dir).ok()?;
        let mut d = match a.pathname() {
            "" => Dist::empty(Source::Cpan),
            p => Dist::cpan(p, None, &self.mirrors).ok()?,
        };
        if d.distvname.is_empty() {
            d.distvname = a.distname();
            (d.dist, d.version) = crate::dist::distname_info(&d.distvname);
        }
        d.module_version = Some(v);
        d.pinned = true;
        d.prebuilt = Some(dir);
        Some(d)
    }

    /// An in-memory index searched first, as `--mirror-index` would be (a snapshot's pins);
    /// `name` is what the log calls it.
    pub fn set_local_index(&mut self, name: &str, index: PackagesIndex) {
        self.opts.mirror_index = Some(name.to_string());
        let _ = self.local_index.set(Some(index));
    }

    /// Archive hashes a download must match (cpanfile.snapshot.sha256): pathname => sha256
    pub fn set_integrity(&self, hashes: HashMap<String, String>) {
        let _ = self.integrity.set(hashes);
    }

    /// the dists that stopped because their dependencies failed, not their own build
    pub fn bailed(&self) -> BTreeMap<String, Vec<String>> {
        self.bailed.lock().unwrap().clone()
    }

    /// the modules no source could be asked about, with the network errors (PER-164)
    pub fn unreachable(&self) -> BTreeMap<String, Vec<String>> {
        self.unreachable.lock().unwrap().clone()
    }

    /// the modules whose archive couldn't be downloaded, or repository cloned, and why
    pub fn fetch_failures(&self) -> BTreeMap<String, String> {
        self.fetch_failed.lock().unwrap().clone()
    }

    /// the modules passed over unbuilt because no release in their range runs on the perl
    /// ceiling: module => (the range, the lowest perl a release in it needs)
    pub fn perl_refused(&self) -> BTreeMap<String, (String, String)> {
        self.perl_refused.lock().unwrap().clone()
    }

    /// Distributions built (not reused) in this run
    pub fn built_count(&self) -> usize {
        self.installed_dists.load(Ordering::SeqCst)
    }

    /// The project cpanfile's per-module options (dist/url/mirror) for every dependency.
    pub fn set_cpanfile_options(&self, cf: CpanFile) {
        let _ = self.cpanfile_global.set(cf);
    }

    /// Artifacts built or used in this run.
    pub fn artifacts(&self) -> Vec<PathBuf> {
        self.artifacts.lock().unwrap().clone()
    }

    pub fn log_path(&self) -> PathBuf {
        self.log.path.clone()
    }

    pub fn perl(&self) -> &Perl {
        &self.perl
    }

    // ---- resolution -------------------------------------------------------------

    fn resolve_name(&self, job: &mut Job, module: &str, version: Option<&str>, dep: Option<&Dep>) -> Option<Dist> {
        // a top-level target (carmel install and cpm pass module names) takes the cpanfile's
        // options for it, as a dependency does
        let from_cpanfile;
        let dep = match dep {
            Some(d) => Some(d),
            None => match self.cpanfile_global.get().and_then(|cf| cf.options_for(module)) {
                Some(o) => {
                    let mut d = Dep::new(module, version.unwrap_or("0"), "requires");
                    (d.dist, d.mirror, d.url, d.git, d.git_ref) = (o.dist.clone(), o.mirror.clone(), o.url.clone(), o.git.clone(), o.git_ref.clone());
                    from_cpanfile = d;
                    Some(&from_cpanfile)
                }
                None => None,
            },
        };
        // a module whose dev releases count is looked up on MetaCPAN, which knows them
        if !self.opts.dev_release
            && self.sources.allows(crate::sources::Service::MetaCPAN)
            && (self.opts.dev_modules.iter().any(|m| m == module) || self.cpanfile_global.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| o.dev))
            && let Some(d) = self.search_metacpan_dev(job, module, version, true)
        {
            return Some(d);
        }
        // cpanfile options
        if let Some(dep) = dep {
            if let Some(git) = &dep.git {
                return self.git_clone(job, git, dep.git_ref.as_deref());
            }
            if let Some(url) = &dep.url {
                if let Some(i) = url.find("authors/id/") {
                    return cpan_dist(job, &format!("{module}'s url"), &url[i + "authors/id/".len()..], Some(url.clone()), &self.mirrors);
                }
                let mut d = Dist::empty(Source::Cpan);
                d.uris = vec![url.clone()];
                return Some(d);
            }
            if let Some(dist) = &dep.dist {
                let mirrors = match &dep.mirror {
                    Some(m) => vec![m.trim_end_matches('/').to_string()],
                    None => self.mirrors.clone(),
                };
                return cpan_dist(job, &format!("{module}'s dist"), dist, None, &mirrors);
            }
        }
        // git
        if let Some((url, rev)) = git_target(module) {
            return self.git_clone(job, url, rev);
        }
        // URL
        if module.starts_with("http://") || module.starts_with("https://") || module.starts_with("ftp://") || module.starts_with("file:") {
            if let Some(i) = module.find("authors/id/") {
                return cpan_dist(job, module, &module[i + "authors/id/".len()..], Some(module.to_string()), &self.mirrors);
            }
            let mut d = Dist::empty(Source::Cpan);
            d.uris = vec![module.to_string()];
            return Some(d);
        }
        // directory
        let p = Path::new(module);
        if (module.starts_with('.') || module.starts_with('/')) && p.is_dir() {
            let mut d = Dist::empty(Source::Local);
            d.dir = Some(std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
            return Some(d);
        }
        // file
        if p.is_file() {
            let mut d = Dist::empty(Source::Local);
            let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            d.uris = vec![crate::http::file_url(&abs)];
            return Some(d);
        }
        // the release the project's resolver found pinned for this target: the snapshot's
        // dist, as the lookup in its pins finds it
        if let Some(found) = self.target_pins.lock().unwrap().get(module).cloned() {
            job.emit(&Event::Resolving { module, via: Via::Pins("cpanfile.snapshot") });
            let mut d = self.cpan_module_common(&found);
            d.pinned = true;
            return Some(d);
        }
        if let Some(rest) = module.strip_prefix("cpan:///distfile/") {
            return cpan_dist(job, module, rest, None, &self.mirrors);
        }
        // PAUSEID/foo or P/PA/PAUSEID/foo
        if let Some(path) = pause_path(module) {
            return cpan_dist(job, module, &path, None, &self.mirrors);
        }
        let (found, public) = self.search_module(job, module, version)?;
        self.cooldown(job, module, version, found, public)
    }

    /// --cooldown / BEAD_COOLDOWN (PER-91): a release uploaded less than that ago is skipped
    /// for the newest older one that fits. An exact version (`== 1.0`) is taken as asked. A
    /// release found on public CPAN (`public`) whose date isn't known counts as too new
    /// (PER-202); a DarkPAN's, which MetaCPAN never dates, is used.
    fn cooldown(&self, job: &mut Job, module: &str, version: Option<&str>, dist: Dist, public: bool) -> Option<Dist> {
        // a snapshot pin is the lock's choice: an empty artifact repository installs it as a full one does
        // (PER-116: it failed, "within the cooldown, and no older release fits")
        if dist.pinned || !crate::cooldown::applies(module, Some(&dist.dist)) || version.is_some_and(|v| v.trim_start().starts_with("==")) {
            return Some(dist);
        }
        let Some(pathname) = dist.pathname.clone() else { return Some(dist) };
        let date = crate::cooldown::release_date(&self.http, &self.cache_dir, &pathname);
        match date {
            Some(date) if !crate::cooldown::too_new(date) => return Some(dist),
            None if !public => {
                job.chat(&format!("Couldn't find when {pathname} was released (not from public CPAN); using it\n"));
                return Some(dist);
            }
            _ => {}
        }
        let cool = crate::cooldown::human(crate::cooldown::secs());
        let newest = if dist.version.is_empty() { dist.distvname.clone() } else { format!("{} {}", dist.dist, dist.version) };
        let below = dist.module_version.clone().unwrap_or_else(|| dist.version.clone());
        let range = version.filter(|v| !v.is_empty()).unwrap_or("0");
        let older = crate::cooldown::older_release(&self.http, &self.cache_dir, module, version, &below).map(|f| self.cpan_module_from(&f, None));
        match (date, older) {
            (Some(date), Some(older)) => {
                job.diag(&format!("Skipping {newest} for {module}, released {} ago (cooldown {cool}): using {}\n", crate::cooldown::age(date), older.distvname), true);
                Some(older)
            }
            (Some(date), None) => {
                job.fail(&format!("{newest} for {module} was released {} ago, within the cooldown ({cool}), and no older release fits {range}", crate::cooldown::age(date)), true);
                None
            }
            (None, Some(older)) => {
                if crate::cooldown::first_mention(module) {
                    job.detail(&format!("Skipping {} for {module}: {} (cooldown {cool}); using {}\n", dist.distvname, crate::cooldown::unknown_date(), older.distvname));
                }
                Some(older)
            }
            (None, None) => {
                job.fail(&format!("{} for {module}: {}, so the cooldown ({cool}) holds it back, and no older release with a known date fits {range}", dist.distvname, crate::cooldown::unknown_date()), true);
                None
            }
        }
    }

    /// Whether the perl ceiling (PER-35) can pass `dist` over for an older release: a
    /// release found on CPAN for `module`, not one the snapshot pins, the cpanfile takes from
    /// a dist, url or git, or a requirement asks for exactly (`== 3.24`)
    fn perl_ceiling_applies(&self, module: &str, version: Option<&str>, dist: &Dist, dep: Option<&Dep>) -> bool {
        let elsewhere = |dist: &Option<String>, url: &Option<String>, git: &Option<String>| dist.is_some() || url.is_some() || git.is_some();
        dist.source == Source::Cpan
            && !dist.pinned
            && dist.dir.is_none()
            && dist.pathname.is_some()
            && !version.is_some_and(|v| v.trim_start().starts_with("=="))
            && !dep.is_some_and(|d| elsewhere(&d.dist, &d.url, &d.git))
            && !self.cpanfile_global.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| elsewhere(&o.dist, &o.url, &o.git))
    }

    /// PER-35: when `want` (`dist`'s requirement on perl) asks for a newer perl than `ceiling`, the newest older
    /// release of `module` that fits `version` and, by MetaCPAN, the ceiling (and the cooldown,
    /// when there is one). Refused, unbuilt, when MetaCPAN says no release within `version`
    /// runs on the ceiling. Fits to go on with `dist`: it fits, or nothing older is known to
    /// fit (offline, say), and the lock's check after the build says why.
    fn older_for_perl(&self, job: &mut Job, module: &str, version: Option<&str>, dist: &Dist, want: Option<String>, ceiling: &Version) -> PerlPick {
        let Some(want) = want.filter(|w| perl_too_new(w, ceiling)) else { return PerlPick::Fits };
        let below = dist.module_version.clone().unwrap_or_else(|| dist.version.clone());
        let found = crate::cooldown::older_release_for_perl(&self.http, &self.cache_dir, module, Some(&dist.dist), version, &below, ceiling);
        let Some(found) = found else {
            // every release the range allows needs a newer perl: building one only fails the lock
            if let Some(lowest) = crate::cooldown::lowest_perl_in_range(&self.http, &self.cache_dir, module, version).filter(|p| perl_too_new(p, ceiling)) {
                let range = version.unwrap_or("0").to_string();
                let shown = if range.trim_start().starts_with(|c: char| c.is_ascii_digit() || c == 'v') { format!(">= {}", range.trim()) } else { range.clone() };
                job.fail(&format!("No release of {module} matching {shown} runs on perl {}, {}: the oldest needs perl {lowest}", self.ceiling_shown(ceiling), self.ceiling_name()), true);
                self.perl_refused.lock().unwrap().insert(module.to_string(), (range, lowest));
                return PerlPick::Refused;
            }
            job.chat(&format!("{} needs perl {want}, newer than {} ({}), and no older {module} is known to fit: using it\n", dist.distvname, self.ceiling_name(), self.ceiling_shown(ceiling)));
            return PerlPick::Fits;
        };
        let older = self.cpan_module_from(&found, None);
        let allows = if self.perl_ceiling_running { format!("the perl in use is {}", self.ceiling_shown(ceiling)) } else { format!("the cpanfile's requires 'perl' allows {}", self.ceiling_shown(ceiling)) };
        job.diag(&format!("Skipping {} for {module}: it needs perl {want}, and {allows}; using {}\n", dist.distvname, older.distvname), true);
        job.emit(&Event::Resolved { module, dist: &older.distvname, pathname: older.pathname.as_deref(), uri: None });
        PerlPick::Older(Box::new(older))
    }

    /// The ceiling's version, in messages: the perl in use as 5.34.1 (not its `$]`,
    /// 5.034001); `requires 'perl'` as the cpanfile writes it
    fn ceiling_shown(&self, ceiling: &Version) -> String {
        if self.perl_ceiling_running { crate::perl::dotted(&ceiling.canonical()) } else { ceiling.canonical() }
    }

    /// What the perl ceiling is, in messages
    fn ceiling_name(&self) -> &'static str {
        if self.perl_ceiling_running { "the perl in use" } else { "the cpanfile's requires 'perl'" }
    }

    /// cpanm's git targets: a shallow clone (a full one to check out a ref) into the work
    /// directory, then built like a local directory.
    fn git_clone(&self, job: &mut Job, url: &str, rev: Option<&str>) -> Option<Dist> {
        // the URL may have credentials: they're masked wherever it's shown, and not in the
        // directory's name, which the build's output shows
        let shown = mask_uri_passwords(url);
        let name = if shown == url { sanitize(url) } else { format!("{}-{}", sanitize(&shown).replace("_____", ""), crate::index::short_hash(url)) };
        let dir = self.base.join(format!(".git-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        job.start(Step::Clone(shown.clone()));
        // Err: what git said went wrong, for the error
        let git = |args: &[&str], cwd: &Path| -> Result<(), String> {
            let out = std::process::Command::new("git").args(args).current_dir(cwd).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null()).output();
            match out {
                Ok(o) => {
                    // git may say the URL
                    let err = String::from_utf8_lossy(&o.stderr);
                    self.log.log(&String::from_utf8_lossy(&o.stdout));
                    self.log.log(&err);
                    if o.status.success() {
                        return Ok(());
                    }
                    // its error lines (`ERROR: Repository not found.`, `fatal: ...`), not the advice after them
                    let lines: Vec<&str> = err.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
                    let said: Vec<&str> = lines.iter().copied().filter(|l| ["fatal:", "error:", "ERROR:", "remote:"].iter().any(|p| l.starts_with(p))).take(2).collect();
                    let said = if said.is_empty() { lines.last().copied().unwrap_or("git failed").to_string() } else { said.join(" ") };
                    Err(mask_uri_passwords(&said))
                }
                Err(e) => {
                    self.log.log(&format!("! Couldn't run git: {e}\n"));
                    Err(format!("couldn't run git: {e}"))
                }
            }
        };
        let dirs = dir.to_string_lossy().into_owned();
        let mut args = vec!["clone", "--quiet"];
        if rev.is_none() {
            args.extend(["--depth", "1"]);
        }
        args.extend([url, &dirs]);
        if let Err(e) = git(&args, &self.base) {
            job.fail(&format!("Failed cloning git repository {shown}: {e}"), true);
            fetch_failed(format!("cloning {shown} failed: {e}"));
            return None;
        }
        job.ok("");
        if let Some(rev) = rev {
            job.start(Step::Checkout(rev.to_string()));
            if let Err(e) = git(&["checkout", "--quiet", rev], &dir) {
                job.fail(&format!("Failed to checkout '{rev}': {e}"), true);
                fetch_failed(format!("checking out '{rev}' of {shown} failed: {e}"));
                return None;
            }
            job.ok("");
        }
        let mut d = Dist::empty(Source::Local);
        d.dir = Some(dir);
        d.git = Some(url.to_string());
        d.git_ref = rev.map(str::to_string);
        Some(d)
    }

    fn search_common(&self, job: &mut Job, found: Option<Found>, want: Option<&str>) -> Option<Dist> {
        let found = found?;
        if self.opts.cascade_search {
            let v = found.version.clone().unwrap_or_default();
            if !satisfy_version(&v, want.unwrap_or("0")) {
                job.chat(&format!("Found {} {} which doesn't satisfy {}.\n", found.package, v, want.unwrap_or("")));
                return None;
            }
        }
        Some(self.cpan_module_common(&found))
    }

    fn cpan_module_common(&self, found: &Found) -> Dist {
        self.cpan_module_from(found, None)
    }

    /// A dist found in `mirror`'s index downloads from that mirror first.
    fn cpan_module_from(&self, found: &Found, mirror: Option<&str>) -> Dist {
        let mirrors = match (&found.download_uri, mirror) {
            (Some(u), _) => vec![u[..u.find("/authors/id/").unwrap_or(u.len())].to_string()],
            (None, Some(m)) => std::iter::once(m.to_string()).chain(self.mirrors.iter().filter(|x| x.as_str() != m).cloned()).collect(),
            (None, None) => self.mirrors.clone(),
        };
        // a Found's path was checked where it was made (index.rs, cooldown.rs); one that
        // wasn't is a dist with nothing to download
        let mut d = Dist::cpan(&found.distfile, None, &mirrors).unwrap_or_else(|e| {
            self.log.log(&format!("-> {}: {e}\n", found.package));
            Dist::empty(Source::Cpan)
        });
        d.module = Some(found.package.clone());
        if let Some(v) = &found.version
            && v != "undef" {
                d.module_version = Some(v.clone());
            }
        d
    }

    /// Look `module` up in the sources, in order (see `Lookup`), and whether it was found on
    /// public CPAN (MetaDB, MetaCPAN, a public mirror's index), not a DarkPAN (PER-202)
    fn search_module(&self, job: &mut Job, module: &str, version: Option<&str>) -> Option<(Dist, bool)> {
        let vs = version.unwrap_or("");
        for src in self.lookups() {
            if matches!(src, Lookup::Pins { .. } | Lookup::IndexFile(..)) {
                lookup_answered();
            }
            match src {
                Lookup::Pins { name, strict } => {
                    job.emit(&Event::Resolving { module, via: Via::Pins(&mask_uri_passwords(&name)) });
                    job.chat(&mask_uri_passwords(&format!("Searching {module} on mirror index {name} ...\n")));
                    let index = self.local_index.get_or_init(|| PackagesIndex::load_file(Path::new(&name)).ok());
                    let found = index.as_ref().and_then(|i| i.lookup(module));
                    if let Some(mut d) = self.search_common(job, found, version) {
                        d.pinned = true;
                        return Some((d, false));
                    }
                    if strict {
                        job.fail(&mask_uri_passwords(&format!("Finding {module} ({vs}) on mirror index {name} failed.")), false);
                        return None;
                    }
                }
                Lookup::Preferred(mirror) => {
                    job.emit(&Event::Resolving { module, via: Via::Mirror(&mask_uri_passwords(&mirror)) });
                    job.chat(&mask_uri_passwords(&format!("Searching {module} on mirror {mirror} ...\n")));
                    if let Some(f) = self.mirror_index_asked(&mirror).and_then(|i| i.lookup(module))
                        && satisfy_version(f.version.as_deref().unwrap_or(""), version.unwrap_or("0"))
                    {
                        return Some((self.cpan_module_from(&f, Some(&mirror)), crate::cooldown::public_cpan(&mirror)));
                    }
                }
                Lookup::MetaDB => {
                    if let Some(d) = self.search_cpanmetadb(job, module, version) {
                        return Some((d, true));
                    }
                }
                Lookup::MetaCPAN => {
                    if let Some(d) = self.search_metacpan(job, module, version) {
                        return Some((d, true));
                    }
                }
                Lookup::Index(mirror) => {
                    job.emit(&Event::Resolving { module, via: Via::Mirror(&mask_uri_passwords(&mirror)) });
                    job.chat(&mask_uri_passwords(&format!("Searching {module} on mirror {mirror} ...\n")));
                    let found = self.mirror_index_asked(&mirror).and_then(|i| i.lookup(module));
                    if let Some(f) = &found
                        && self.search_common(job, found.clone(), version).is_some()
                    {
                        return Some((self.cpan_module_from(f, Some(&mirror)), crate::cooldown::public_cpan(&mirror)));
                    }
                    job.fail(&mask_uri_passwords(&format!("Finding {module} ({vs}) on mirror {mirror} failed.")), false);
                }
                Lookup::Fixed(pins) => {
                    if let Some((_, v)) = pins.iter().find(|(m, _)| m == module)
                        && let Some(d) = self.search_metacpan(job, module, Some(&format!("== {v}")))
                    {
                        return Some((d, true));
                    }
                }
                Lookup::IndexFile(file, mirror) => {
                    job.emit(&Event::Resolving { module, via: Via::File(&file) });
                    job.chat(&format!("Searching {module} in {} ...\n", file.display()));
                    let found = self.file_index(&file).and_then(|i| i.lookup(module));
                    if let Some(f) = &found
                        && self.search_common(job, found.clone(), version).is_some()
                    {
                        return Some((self.cpan_module_from(f, Some(&mirror)), crate::cooldown::public_cpan(&mirror)));
                    }
                    job.fail(&format!("Finding {module} ({vs}) in {} failed.", file.display()), false);
                }
            }
        }
        None
    }

    /// The lookup order: `--resolver` if given, else cpanm's (pins, a preferred project
    /// mirror, MetaDB/MetaCPAN, then each mirror's 02packages).
    fn lookups(&self) -> Vec<Lookup> {
        let mut v = vec![];
        if let Some(name) = &self.opts.mirror_index {
            v.push(Lookup::Pins { name: name.clone(), strict: !self.opts.cascade_search });
        }
        if !self.opts.resolvers.is_empty() {
            v.extend(self.opts.resolvers.iter().cloned());
            // Fixed pins some modules; everything else is looked up as usual
            if !self.opts.resolvers.iter().all(|r| matches!(r, Lookup::Fixed(_))) {
                return v;
            }
        }
        if self.opts.mirror_first
            && let Some(m) = self.mirrors.first()
        {
            v.push(Lookup::Preferred(m.clone()));
        }
        // mirror-only: the mirrors' indexes, not cpanmetadb or MetaCPAN (crate::sources)
        if self.sources.allows(crate::sources::Service::MetaDB) {
            if self.opts.dev_release || self.opts.metacpan {
                v.extend([Lookup::MetaCPAN, Lookup::MetaDB]);
            } else {
                v.extend([Lookup::MetaDB, Lookup::MetaCPAN]);
            }
        }
        v.extend(self.mirrors.iter().map(|m| Lookup::Index(m.clone())));
        v
    }

    fn file_index(&self, file: &Path) -> Option<Arc<PackagesIndex>> {
        let cell = {
            let mut m = self.mirror_indexes.lock().unwrap();
            m.entry(format!("file:{}", file.display())).or_insert_with(|| Arc::new(OnceLock::new())).clone()
        };
        cell.get_or_init(|| match PackagesIndex::load_file(file) {
            Ok(i) => Ok(Arc::new(i)),
            Err(e) => {
                self.log.chat(&format!("! {e}\n"));
                Err(e.to_string())
            }
        })
        .clone()
        .ok()
    }

    fn mirror_index(&self, mirror: &str) -> Option<Arc<PackagesIndex>> {
        self.mirror_index_result(mirror).ok()
    }

    /// `mirror_index` for a lookup: the mirror answered it, or couldn't be reached
    fn mirror_index_asked(&self, mirror: &str) -> Option<Arc<PackagesIndex>> {
        match self.mirror_index_result(mirror) {
            Ok(i) => {
                lookup_answered();
                Some(i)
            }
            Err(e) => {
                lookup_failed(&e);
                None
            }
        }
    }

    fn mirror_index_result(&self, mirror: &str) -> Result<Arc<PackagesIndex>, String> {
        let cell = {
            let mut m = self.mirror_indexes.lock().unwrap();
            m.entry(mirror.to_string()).or_insert_with(|| Arc::new(OnceLock::new())).clone()
        };
        cell.get_or_init(|| {
            let _g = self.fetch_sem.acquire();
            match index::mirror_index(&self.http, &self.cache_dir, mirror, Duration::from_secs(3600)) {
                Ok(i) => Ok(Arc::new(i)),
                Err(e) => {
                    let e = mask_uri_passwords(&e.to_string());
                    self.log.chat(&format!("! {e}\n"));
                    Err(e)
                }
            }
        })
        .clone()
    }

    fn search_cpanmetadb(&self, job: &mut Job, module: &str, version: Option<&str>) -> Option<Dist> {
        let vs = version.unwrap_or("");
        let ranged = with_version_range(version);
        // Fast path: a plain lookup is answered from the mirror's cached 02packages
        // index, which is the data cpanmetadb serves, when the mirror is CPAN's own (a
        // DarkPAN's index isn't what cpanmetadb has, and cpanm asks cpanmetadb first). A range
        // the latest release satisfies too: cpanmetadb's history gives the same highest match
        // (PER-64) unless versions went backwards on CPAN; only a range the latest misses
        // (`!= latest`, `< latest`) needs the history.
        if !self.opts.dev_release
            && let Some(mirror) = self.mirrors.first()
                && is_cpan_mirror(mirror)
                && let Some(idx) = self.mirror_index(mirror) {
                    job.emit(&Event::Resolving { module, via: Via::MetaDB });
                    job.chat(&format!("Searching {module} ({vs}) on packages index ...\n"));
                    if let Some(found) = idx.lookup(module)
                        && (!ranged || satisfy_version(found.version.as_deref().unwrap_or(""), vs))
                    {
                        return self.search_common(job, Some(found), version);
                    }
                }
        job.emit(&Event::Resolving { module, via: Via::MetaDB });
        job.chat(&format!("Searching {module} ({vs}) on cpanmetadb ...\n"));
        let found = {
            let _g = self.fetch_sem.acquire();
            asked(&self.log, index::search_cpanmetadb(&self.http, &self.opts.cpanmetadb, module, if ranged { version } else { None }, self.opts.metadb_newest_first))
        };
        if let Some(d) = self.search_common(job, found, version) {
            return Some(d);
        }
        job.fail(&format!("Finding {module} on cpanmetadb failed."), false);
        None
    }

    fn search_metacpan(&self, job: &mut Job, module: &str, version: Option<&str>) -> Option<Dist> {
        self.search_metacpan_dev(job, module, version, self.opts.dev_release)
    }

    fn search_metacpan_dev(&self, job: &mut Job, module: &str, version: Option<&str>, dev: bool) -> Option<Dist> {
        let vs = version.unwrap_or("");
        job.emit(&Event::Resolving { module, via: Via::MetaCPAN });
        job.chat(&format!("Searching {module} ({vs}) on metacpan ...\n"));
        let found = {
            let _g = self.fetch_sem.acquire();
            asked(&self.log, index::search_metacpan(&self.http, module, version.filter(|v| !v.is_empty() && *v != "0"), dev))
        };
        if let Some(d) = self.search_common(job, found, version) {
            return Some(d);
        }
        job.fail(&format!("Finding {module} ({vs}) on metacpan failed."), false);
        None
    }

    // ---- fetch ------------------------------------------------------------------

    fn fetch_module(&self, job: &mut Job, dist: &mut Dist) -> Option<PathBuf> {
        let uris = with_cpan_fallback(&dist.uris);
        // why each url failed, for the dist's error
        let mut causes: Vec<String> = vec![];
        let r = self.fetch_module_from(job, dist, uris, &mut causes);
        if r.is_none() {
            fetch_failed(causes.join("; "));
        }
        r
    }

    fn fetch_module_from(&self, job: &mut Job, dist: &mut Dist, uris: Vec<String>, causes: &mut Vec<String>) -> Option<PathBuf> {
        'uris: for uri in uris {
            let fname = if !dist.filename.is_empty() { dist.filename.clone() } else { uri.clone() };
            let name = fname.rsplit('/').next().unwrap_or(&fname).to_string();
            // a file: url's name as the file has it (`Foo%20Bar-1.0.tar.gz` is `Foo Bar-1.0.tar.gz`)
            let name = match crate::http::file_url_path(&fname).and_then(Result::ok) {
                Some(p) if dist.filename.is_empty() => p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(name),
                _ => name,
            };
            let work = work_name(dist, &name);
            let dest = match self.work_path(&work) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("Not fetching {uri}: {e}"), false);
                    causes.push(format!("not fetching {uri}: {e}"));
                    continue 'uris;
                }
            };
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            // ordinary unpacks go before the lookahead's, urgent ones before both
            let level = if self.is_urgent() { crate::sync::LEVELS - 1 } else { 1 };
            let mut ahead = self.fetched_ahead(dist, &uri, &work, level);
            // an archive that fails its hash or to unpack may be a bad copy in the download
            // cache (an error page saved as .tar.gz, a file cut short): it's taken out, and
            // downloaded once more before the dist fails (PER-149)
            let mut refetched = false;
            let dir = loop {
                job.start(Step::Fetch(mask_uri_passwords(&uri)));
                // once: a 404 won't pass, and Http has retried what might (a dropped
                // connection, a 5xx)
                let file = match ahead.is_some() {
                    true => Ok(dest.clone()),
                    false => match self.download_cached(dist, &uri, &dest) {
                        Ok(true) => Ok(dest.clone()),
                        Ok(false) => Err("not found (HTTP 404)".to_string()),
                        Err(e) => Err(mask_uri_passwords(e.to_string().trim())),
                    },
                };
                let file = match file {
                    Ok(f) => f,
                    Err(why) => {
                        job.fail(&mask_uri_passwords(&format!("Failed to download {uri}: {why}")), false);
                        causes.push(mask_uri_passwords(&format!("{uri}: {why}")));
                        continue 'uris;
                    }
                };
                job.ok("");

                crate::trace::mark(|| format!("fetched {name}"));
                // the archive's hash: recorded in the artifact, and checked against the lock
                match crate::perls::sha256_file(&file) {
                    Ok(got) => {
                        if let Some(p) = &dist.pathname
                            && let Some(want) = self.integrity.get().and_then(|h| h.get(p))
                            && *want != got
                        {
                            if !refetched && self.evict_cached(dist, &uri, &work) {
                                job.fail(&format!("{name} doesn't match cpanfile.snapshot.sha256 (expected {want}, got {got}). Removed it from the download cache; downloading it again"), false);
                                (refetched, ahead) = (true, None);
                                continue;
                            }
                            job.fail(&format!("{name} doesn't match cpanfile.snapshot.sha256 (expected {want}, got {got}). The archive changed since it was locked; refusing to install it"), true);
                            return None;
                        }
                        dist.sha256 = Some(got);
                    }
                    // a locked archive that can't be hashed can't be checked: not installed (PER-116)
                    Err(e) if dist.pathname.as_ref().is_some_and(|p| self.integrity.get().is_some_and(|h| h.contains_key(p))) => {
                        job.fail(&format!("Can't hash {name} to check it against cpanfile.snapshot.sha256: {e}; refusing to install it"), true);
                        return None;
                    }
                    Err(e) => self.log.log(&format!("! hashing {}: {e}\n", file.display())),
                }
                job.chat(&format!("Unpacking {name}\n"));
                let udir = self.unpack_dir(&work);
                let _ = std::fs::create_dir_all(&udir);
                let unpacked = match ahead.take() {
                    Some(d) => Ok(d),
                    None => {
                        let _g = self.unpack_sem.acquire_at(level);
                        crate::unpack::unpack(&file, &udir)
                    }
                };
                match unpacked {
                    Ok(d) => {
                        crate::trace::mark(|| format!("unpacked {name}"));
                        for w in crate::unpack::take_warnings(&d) {
                            job.diag(&format!("! {w}\n"), false);
                        }
                        break d;
                    }
                    Err(e) if !refetched && self.evict_cached(dist, &uri, &work) => {
                        job.fail(&format!("Failed to unpack {name}: {e}. Removed it from the download cache; downloading it again"), false);
                        refetched = true;
                    }
                    Err(e) => {
                        job.fail(&format!("Failed to unpack {name}: {e}"), false);
                        causes.push(format!("failed to unpack {name}: {e}"));
                        continue 'uris;
                    }
                }
            };
            // only an archive that unpacked (and matched its lock) is kept for later runs
            self.cache_store(dist, &uri, &dest);

            if let Some(save) = &self.opts.save_dists {
                let path = match &dist.pathname {
                    Some(p) => format!("{save}/authors/id/{p}"),
                    None => format!("{save}/vendor/{name}"),
                };
                match crate::dist::contained(Path::new(save), Path::new(&path)) {
                    Ok(_) => {
                        job.chat(&format!("Copying {name} to {path}\n"));
                        if let Some(parent) = Path::new(&path).parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let _ = std::fs::copy(&dest, &path);
                    }
                    Err(e) => job.diag(&format!("Not saving {name}: {e}\n"), true),
                }
            }

            // dist name/version from the directory if we didn't know it (URL / file)
            if dist.distvname.is_empty() {
                let d = crate::dist::DistnameInfo::new(&name);
                dist.distvname = d.distvname;
                dist.dist = d.dist;
                dist.version = d.version;
            }
            return Some(dir);
        }
        None
    }

    /// Where the archive named `work` (work_name) goes in the work directory: an error for
    /// one that would leave it
    fn work_path(&self, work: &str) -> Result<PathBuf> {
        crate::dist::contained(&self.base, &self.base.join(work))
    }

    /// Where an archive unpacks: each dist into its own dir, to avoid clashes between parallel jobs
    fn unpack_dir(&self, name: &str) -> PathBuf {
        self.base.join(format!(".unpack-{}", sanitize(name)))
    }

    /// The download cache's copy of `uri`'s archive: PAUSE paths are immutable, so it's
    /// reused across runs. None for an archive that isn't cached (file:, no PAUSE path), or
    /// whose path would leave the cache (PER-200: a PAUSE path is checked when it's made,
    /// this is checked again before anything is read, written or deleted)
    fn cache_entry(&self, dist: &Dist, uri: &str) -> Option<PathBuf> {
        let p = dist.pathname.as_ref().filter(|_| !uri.starts_with("file:"))?;
        let root = self.cache_dir.join("dists");
        crate::dist::contained(&root, &root.join(cache_namespace(uri)).join(p))
            .map_err(|e| self.log.log(&format!("-> not caching {p}: {e}\n")))
            .ok()
    }

    /// Download through the content cache. A download goes in only once it unpacked and
    /// matched its lock (cache_store), so a broken one isn't handed out again.
    fn download_cached(&self, dist: &Dist, uri: &str, dest: &Path) -> Result<bool> {
        // an empty file is what an earlier bead left when it copied a cached archive onto a
        // hard link of itself: not a cache hit
        if let Some(c) = self.cache_entry(dist, uri)
            && std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
                place_cached(&c, dest)?;
                return Ok(true);
            }
        let _g = self.fetch_sem.acquire();
        self.http.download(uri, dest)
    }

    /// Keep the archive at `file` in the download cache, unless it's there already
    fn cache_store(&self, dist: &Dist, uri: &str, file: &Path) {
        let Some(c) = self.cache_entry(dist, uri) else { return };
        if std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return;
        }
        if let Some(parent) = c.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp = crate::atomic::temp_path(&c);
        if std::fs::copy(file, &tmp).is_ok() {
            let _ = std::fs::rename(&tmp, &c);
        }
        let _ = std::fs::remove_file(&tmp);
    }

    /// Take a bad archive out of the download cache, with the work copy and what it
    /// unpacked to, so the next fetch downloads it anew. False when `uri` isn't cached, so
    /// another download would fetch the same thing.
    fn evict_cached(&self, dist: &Dist, uri: &str, name: &str) -> bool {
        let Some(c) = self.cache_entry(dist, uri) else { return false };
        let _ = std::fs::remove_file(&c);
        if let Ok(w) = self.work_path(name) {
            let _ = std::fs::remove_file(w);
        }
        let _ = std::fs::remove_dir_all(self.unpack_dir(name));
        true
    }

    // ---- module checks ----------------------------------------------------------

    /// What a module found in perl's own lib counts as, by the one core rule
    /// (`perl::core_count`); None for one found elsewhere (local::lib, site), which counts at
    /// its installed version
    fn perl_lib_count(&self, module: &str, found: &crate::perl::Installed) -> Option<CoreCount> {
        found.from_perl_lib.then(|| crate::perl::core_count(module, found, self.target_core.as_ref().or(self.core_floor.as_ref()), self.opts.self_contained))
    }

    /// cpanm's check_module: (satisfied?, installed version)
    fn check_module(&self, module: &str, want: &str) -> (bool, Option<String>) {
        let found = match self.checker.find(module, &self.search_inc, &self.perl_lib_dirs) {
            Ok(Some(f)) => f,
            _ => {
                self.warn_removed_core(module);
                return (false, None);
            }
        };
        let (version, deprecated) = match self.perl_lib_count(module, &found) {
            None => (found.version.clone(), false),
            Some(CoreCount::Absent) => return (false, None),
            Some(CoreCount::Version(v)) => (v, false),
            Some(CoreCount::Deprecated(v)) => (v, true),
        };
        self.local_versions.lock().unwrap().insert(module.to_string(), version.clone());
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

    /// cpm's warning for a module that's core in --target-perl's perl but not in this one
    fn warn_removed_core(&self, module: &str) {
        static WARNED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
        let Some(core) = &self.target_core else { return };
        if !core.versions.contains_key(module) || self.checker.is_core(module) {
            return;
        }
        if WARNED.lock().unwrap().get_or_insert_with(HashSet::new).insert(module.to_string()) {
            eprintln!("WARN {module} used to be core in {}, but not in {}, so will be installed", normal_version(&core.perl_version), normal_version(&self.perl.version));
        }
    }

    fn check_perl_version(&self, want: &str) -> bool {
        satisfy_version(self.perl_version(), want)
    }

    /// The perl version requirements are checked against: --target-perl's, or this perl's
    pub fn requirement_perl_version(&self) -> &str {
        self.perl_version()
    }

    fn perl_version(&self) -> &str {
        self.target_core.as_ref().map_or(&self.perl.version, |c| &c.perl_version)
    }

    /// CPAN::Meta::Check::check_requirements over the requires-type deps.
    fn unsatisfied_deps(&self, deps: &[Dep]) -> Vec<String> {
        let mut reqs = Requirements::default();
        for d in deps.iter().filter(|d| d.is_requirement()) {
            reqs.add(&d.module, if d.requires_version().is_empty() { "0" } else { d.requires_version() });
        }
        let mut fail = vec![];
        for (module, want) in &reqs.map {
            if module == "perl" {
                if !satisfy_version(self.perl_version(), want) {
                    fail.push(format!("Your Perl ({}) is not in the range '{}'", self.perl_version(), want));
                }
                continue;
            }
            match self.checker.find(module, &self.search_inc, &self.perl_lib_dirs) {
                Ok(Some(mut f)) => {
                    match self.perl_lib_count(module, &f) {
                        None => {}
                        Some(CoreCount::Version(v)) => f.version = v,
                        Some(CoreCount::Absent | CoreCount::Deprecated(_)) => {
                            fail.push(format!("Module '{module}' is not installed"));
                            continue;
                        }
                    }
                    let v = f.version.clone().unwrap_or_else(|| "0".into());
                    if !satisfy_version(&v, want) {
                        fail.push(format!("Installed version ({}) of {} is not in range '{}'", f.version.unwrap_or_else(|| "undef".into()), module, want));
                    }
                }
                _ => fail.push(format!("Module '{module}' is not installed")),
            }
        }
        fail
    }

    // ---- dependencies -----------------------------------------------------------

    fn install_deps(&self, job: &mut Job, id: TaskId, depth: usize, deps: &[Dep]) -> (bool, Vec<String>) {
        let mut install: Vec<Dep> = vec![];
        let mut seen = HashSet::new();
        let mut fail = vec![];
        for dep in deps {
            if seen.contains(&dep.module) {
                continue;
            }
            if dep.module == "perl" {
                if dep.is_requirement() && !self.check_perl_version(&dep.version) {
                    job.diag(&format!("Needs perl {}, you have {}\n", dep.version, self.perl_version()), false);
                    fail.push("perl".to_string());
                }
            } else if self.should_install(job, &dep.module, &dep.version) {
                install.push(dep.clone());
                seen.insert(dep.module.clone());
            }
        }

        if !install.is_empty() {
            // cpanm prints this unless --quiet; bead shows it with --verbose (bead's own -v), since
            // most dependencies come from the artifact repository and the line is mostly noise
            job.detail(&format!("==> Found dependencies: {}\n", install.iter().map(|d| d.module.as_str()).collect::<Vec<_>>().join(", ")));
        }

        // this job's build lock isn't held while it waits for others (one of them may be
        // waiting for it, in another process)
        let held = if install.is_empty() { None } else { job.build_lock.take().map(|l| l.release()) };
        let outcomes: Vec<DepOutcome> = if install.len() == 1 || self.opts.jobs == 1 {
            install.iter().map(|dep| self.install_dep(&dep.module, depth + 1, Some(&dep.version), Some(id), Some(dep))).collect()
        } else {
            let urgent = self.is_urgent();
            crate::threads::par_map(&install, "dependency", |dep| self.started(&dep.module), || DepOutcome::Failed, |dep| {
                let _scope = TaskScope::enter(None, urgent);
                self.install_dep(&dep.module, depth + 1, Some(&dep.version), Some(id), Some(dep))
            })
        };
        if let Some((path, name)) = held {
            job.build_lock = self.take_build_lock(job, &path, &name);
        }

        if self.opts.scandeps {
            return (true, vec![]);
        }
        if self.opts.no_staging {
            // nothing was installed anywhere: the outcomes are the answer
            let closures = self.closures.lock().unwrap();
            for o in &outcomes {
                if let DepOutcome::Artifact(p) = o {
                    for a in closures.get(p).map(|c| c.as_slice()).unwrap_or(std::slice::from_ref(p)) {
                        if !job.closure.contains(a) {
                            job.closure.push(a.clone());
                        }
                    }
                }
            }
            drop(closures);
            for (dep, o) in install.iter().zip(&outcomes) {
                let to = match o {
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
            return (fail.is_empty(), fail);
        }
        let mut not_ok = self.unsatisfied_deps(deps);
        if !fail.is_empty() && not_ok.is_empty() {
            not_ok = fail;
        }
        (not_ok.is_empty(), not_ok)
    }

    fn install_deps_bailout(&self, job: &mut Job, id: TaskId, target: &str, depth: usize, deps: &[Dep]) -> bool {
        let (ok, fail) = self.install_deps(job, id, depth, deps);
        if !ok {
            job.fail(&format!("Installing the dependencies failed: {}", fail.join(", ")), true);
            job.fail(&format!("Bailing out the installation for {target}."), true);
            self.bailed.lock().unwrap().insert(target.to_string(), fail);
            return false;
        }
        true
    }

    // ---- build ------------------------------------------------------------------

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
        if let Some(cf) = self.cpanfile_global.get() {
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

    fn deps_only(&self, depth: usize) -> bool {
        (self.opts.installdeps && depth == 0) || self.opts.showdeps || self.opts.scandeps
    }

    /// `build_stuff`, starting at once the requirements a static META declares
    /// (`dynamic_config: 0`, so they're exactly what MYMETA will say): they configure and
    /// build while this dist does, and a long build deep in the tree (Net-SSLeay under
    /// LWP-Protocol-https) starts before the dists above it have configured (PER-36). The
    /// dependency step then finds them done or in progress ("Already tried").
    fn build_stuff(&self, job: &mut Job, id: TaskId, stuff: &str, dist: &Dist, dir: &Path, depth: usize) -> DepOutcome {
        self.state.lock().unwrap().builds.insert(id, BuildNode { xs: compiles_c(dir), ..Default::default() });
        self.queue_requirements(dir);
        let early = self.opts.no_staging
            && self.opts.notest
            && self.opts.jobs > 1
            && self.opts.cmd == Cmd::Install
            && !(self.opts.showdeps || self.opts.scandeps || self.opts.installdeps || self.opts.test_only || self.deps_only(depth))
            && !crate::disabled("static-early");
        let meta = if early { Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).filter(|m| m.dynamic_config == Some(false)) } else { None };
        let Some(meta) = meta else {
            return self.build_stuff_inner(job, id, stuff, dist, dir, depth);
        };
        // one its requirements can't be merged for goes the usual way, which fails it once
        let Ok(mut deps) = meta.effective_prereqs(&self.features_for(&meta, depth)).and_then(|p| deps_from_prereqs(&p, &["build", "runtime"], &self.opts.install_types)) else {
            return self.build_stuff_inner(job, id, stuff, dist, dir, depth);
        };
        self.merge_with_cpanfile(&mut deps, false);
        let early: Vec<Dep> = deps.into_iter().filter(|d| d.is_requirement() && d.module != "perl" && self.should_install(job, &d.module, &d.version)).collect();
        if early.is_empty() {
            return self.build_stuff_inner(job, id, stuff, dist, dir, depth);
        }
        // a head start only: past the thread budget it's skipped, and the dependency is
        // installed when the dist asks for it
        let urgent = self.is_urgent();
        std::thread::scope(|s| {
            // one another thread has started needs no head start
            for dep in early.iter().filter(|d| !self.started(&d.module)) {
                crate::threads::spawn(s, "static-early dependency", move || {
                    let _scope = TaskScope::enter(None, urgent);
                    self.install_dep(&dep.module, depth + 1, Some(&dep.version), Some(id), Some(dep));
                });
            }
            let outcome = self.build_stuff_inner(job, id, stuff, dist, dir, depth);
            // not held while the scope waits for the head-start threads
            job.build_lock = None;
            outcome
        })
    }

    fn build_stuff_inner(&self, job: &mut Job, id: TaskId, stuff: &str, dist: &Dist, dir: &Path, depth: usize) -> DepOutcome {
        let build_opts = self.build_options(dist);
        if let Some(o) = build_opts {
            job.configure_args = o.configure_args.clone();
            job.build_env = o.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            job.chat(&format!("Building with the cpanfile's options: {}\n", o.build_options_json()));
        }
        job.pref = self.pref(dist);
        let mut has_skeleton = false;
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
                    has_skeleton = true;
                }
                (m, false)
            }
        };

        let features = self.features_for(&meta, depth);

        let cpanfile_root = self.deps_only(depth) && dir.join(&self.opts.cpanfile_path).exists();
        // configure_args go to a Makefile.PL, which a static install doesn't run
        let static_install = build_opts.is_none() && !job.pref.as_ref().is_some_and(|a| a.changes_build()) && self.opts.static_install && !crate::disabled("static") && !self.opts.sudo && !self.opts.uninstall_shadows && self.local_lib.is_some() && has_meta && !cpanfile_root && !self.deps_only(depth) && crate::static_install::opts_in(dir, &meta);
        let mut config_deps = if has_meta {
            match meta.effective_prereqs(&features).and_then(|p| deps_from_prereqs(&p, &["configure"], &self.opts.install_types)) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return DepOutcome::Failed;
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
        let skip_configure = self.opts.skip_configure || static_install || (no_dynamic && self.deps_only(depth));
        // a static install needs no configure deps, but a project's snapshot pins them (as
        // Carmel's does): build them into the artifact repository anyway, so the snapshot is the same
        // whether or not this dist happened to install statically
        let pin_config_deps = static_install && self.opts.pin_configure_deps;
        if pin_config_deps {
            // nothing here needs them: in the background, unless there's no background
            let bg = self.background.lock().unwrap().clone();
            match bg {
                Some(tx) => {
                    for d in config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl" && self.should_install(job, &d.module, &d.version)) {
                        let _ = tx.send(d.clone());
                    }
                }
                None => {
                    if !self.install_deps_bailout(job, id, &target, depth, &config_deps) {
                        return DepOutcome::Failed;
                    }
                }
            }
        }
        if !skip_configure && !{
            // a dist waits on these before it can configure: they go first
            let _scope = TaskScope::enter(CUR_TASK.get(), true);
            self.install_deps_bailout(job, id, &target, depth, &config_deps)
        } {
            return DepOutcome::Failed;
        }
        crate::trace::mark(|| format!("configurable {}", trace_name(dir)));

        let state = if static_install {
            job.chat("Distribution opts in x_static_install: 1\n");
            job.start(Step::Configure(target.clone()));
            let ok = crate::static_install::write_mymeta(dir);
            job.ok(if ok { "OK" } else { "N/A" });
            ConfigureState { configured: true, configured_ok: ok, use_module_build: false, cpanfile: None }
        } else {
            job.start(Step::Configure(target.clone()));
            let st = self.configure_this(job, dist, dir, &meta, depth);
            if !st.configured_ok {
                job.record_failure(&format!("Configuring {target}"));
            }
            if st.configured_ok
                && let Some(a) = &job.pref
                && let Err(e) = crate::distroprefs::add_depends(a, dir)
            {
                job.fail(&format!("Adding the depends of distroprefs {} to MYMETA.json failed: {e}", a.label), false);
            }
            job.ok(if st.configured_ok { "OK" } else { "N/A" });
            st
        };

        // provides, as cpanm does it: after configure, before the build generates files
        // (a artifact needs them whatever its source: they're how it's found again)
        let provides = if ((has_meta || has_skeleton) && dist.source == Source::Cpan) || self.opts.artifact_repo.is_some() { Some(self.provides_for(dir, &meta)) } else { None };

        let mut want_phases: Vec<&str> = if self.opts.notest && !self.deps_only(depth) { vec!["build", "runtime"] } else { vec!["build", "test", "runtime"] };
        if self.opts.with_develop && depth == 0 {
            want_phases.push("develop");
        }
        if self.opts.with_configure && depth == 0 {
            want_phases.push("configure");
        }

        let mut deps = match &state.cpanfile {
            Some(cf) => {
                let feats = self.features_from(&cf.features, depth);
                // a conflict in the cpanfile, between a feature and the rest or between
                // phases, fails as CPAN::Meta::Requirements croaks in cpanm
                let prereqs = match cf.prereqs_with(&feats) {
                    Ok(p) => p,
                    Err(e) => {
                        job.fail(&format!("{e:#}"), true);
                        return DepOutcome::Failed;
                    }
                };
                let reqs = match prereqs.merged_requirements(&want_phases, "requires", Some("the cpanfile")) {
                    Ok(r) => r,
                    Err(e) => {
                        job.fail(&e, true);
                        return DepOutcome::Failed;
                    }
                };
                *self.cpanfile_requirements.lock().unwrap() = Some(reqs);
                // the cpanfile's requires merged above; its recommends and suggests here
                match deps_from_prereqs(&prereqs, &want_phases, &self.opts.install_types) {
                    Ok(d) => d,
                    Err(e) => {
                        job.fail(&format!("the cpanfile: {e}"), true);
                        return DepOutcome::Failed;
                    }
                }
            }
            None => match self.find_prereqs(job, dir, &meta, depth, &want_phases) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return DepOutcome::Failed;
                }
            },
        };
        if stuff.len() > 8 && stuff.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("Bundle::")) {
            deps.extend(bundle_deps(dir, stuff));
        }
        self.merge_with_cpanfile(&mut deps, state.cpanfile.is_some());
        if static_install && !self.opts.notest {
            // the static test runner uses TAP::Harness (cpanm adds this dependency too)
            deps.push(Dep::new("TAP::Harness::Env", "0", "requires").on(crate::store::phase::TEST));
        }
        let mut meta_name = meta.name.clone();
        let mut meta_version = meta.version.clone();
        if let Some((_, m)) = Meta::load_first(dir, &["MYMETA.json", "MYMETA.yml"])
            && !m.name.is_empty() {
                meta_name = m.name;
                meta_version = m.version;
            }

        if self.opts.showdeps {
            for dep in config_deps.iter().chain(deps.iter()) {
                let v = if dep.version.is_empty() || dep.version == "0" { String::new() } else { format!("~{}", dep.version) };
                println!("{}{}", dep.module, v);
            }
            return DepOutcome::Satisfied;
        }

        let distname = if !meta_name.is_empty() { format!("{meta_name}-{meta_version}") } else { stuff.to_string() };

        if self.opts.scandeps {
            let name = if dist.distvname.is_empty() { distname.clone() } else { dist.distvname.clone() };
            let parent = self.task_parents.lock().unwrap().get(&id).copied();
            self.scan_nodes.lock().unwrap().push((id, parent, name, dist.pathname.clone()));
        }

        // a artifact without tests needs only its build requires to run make; the runtime
        // ones install alongside the build and must be done before the artifact is saved
        // (PER-53: Moose's make waited ~400ms on Class::Load::XS's chain it doesn't use)
        let split = self.opts.no_staging
            && self.opts.notest
            && self.opts.jobs > 1
            && state.cpanfile.is_none()
            && !(self.opts.showdeps || self.opts.scandeps || self.opts.installdeps || self.opts.test_only)
            && std::env::var_os("BEAD_NO_SPLIT_DEPS").is_none()
            && !crate::disabled("split-deps");
        let (deps, later): (Vec<Dep>, Vec<Dep>) = if split {
            // its phases merged above; the build phase's alone can't fail
            let mut build = self.find_prereqs(job, dir, &meta, depth, &["build"]).unwrap_or_default();
            self.merge_with_cpanfile(&mut build, false);
            let names: HashSet<String> = build.iter().map(|d| d.module.clone()).collect();
            let (now, later): (Vec<Dep>, Vec<Dep>) = deps.into_iter().partition(|d| names.contains(&d.module) || d.module == "perl");
            (now, later)
        } else {
            (deps, vec![])
        };
        if !self.install_deps_bailout(job, id, &distname, depth, &deps) {
            return DepOutcome::Failed;
        }
        crate::trace::mark(|| format!("buildable {}", trace_name(dir)));

        if self.opts.scandeps {
            if !state.configured_ok && !skip_configure {
                job.diag(&format!("!\n! Configuring {distname} failed. See {} for details.\n! You might have to install the following modules first to get --scandeps working correctly.\n!\n", self.log.path.display()), true);
            }
            return DepOutcome::Satisfied;
        }

        if self.opts.installdeps && depth == 0 {
            if state.configured_ok {
                job.diag(&format!("<== Installed dependencies for {stuff}. Finishing.\n"), false);
                return DepOutcome::Satisfied;
            } else {
                job.diag(&format!("! Configuring {} failed. See {} for details.\n", distname, self.log.path.display()), true);
                return DepOutcome::Failed;
            }
        }

        // another process built it while this one let go of the lock for the dependencies
        if !self.opts.test_only
            && job.build_lock.is_some()
            && let Some(prebuilt) = self.prebuilt(dist)
        {
            job.build_lock = None;
            return self.install_prebuilt(job, id, dist, &prebuilt, depth);
        }

        let perl = self.perl.path.to_string_lossy().into_owned();
        let building = Step::Build { dist: distname.clone(), test: !self.opts.notest };
        let run_build = |job: &mut Job| -> Option<bool> {
        Some(if static_install {
            job.start(building.clone());
            self.static_build(job, dir, &meta, &distname, depth)
        } else if state.use_module_build && dir.join("Build").is_file() {
            job.start(building.clone());
            self.build(job, dir, &meta, vec![perl.clone(), "./Build".into()], depth)
                && self.test(job, dir, &meta, vec![perl.clone(), "./Build".into(), "test".into()], &distname, depth)
                && self.install(job, dir, &meta, vec![perl.clone(), "./Build".into(), "install".into()], &["--uninst", "1"], depth)
        } else if dir.join("Makefile").exists() {
            job.start(building.clone());
            self.make_build(job, dir, &meta, depth)
                && self.test(job, dir, &meta, vec![self.make.clone(), "test".into()], &distname, depth)
                && self.install(job, dir, &meta, vec![self.make.clone(), "install".into()], &["UNINST=1"], depth)
        } else {
            let why = if state.configured && !state.configured_ok {
                format!("Configure failed for {distname}.")
            } else {
                if dir.join(".git").exists() {
                    // bead builds a git checkout as it would a release tarball; it doesn't run
                    // the author's release tool
                    let tool = if dir.join("dist.ini").exists() { " (it looks like a Dist::Zilla repository)" } else if dir.join("minil.toml").exists() { " (it looks like a Minilla repository)" } else { "" };
                    format!("This git checkout has no Makefile.PL or Build.PL{tool}. bead builds git sources as released dists: point `ref` at a branch or tag with the built dist.")
                } else {
                    "The distribution doesn't have a proper Makefile.PL/Build.PL".to_string()
                }
            };
            job.fail(&format!("{} See {} for details.", why, self.log.path.display()), true);
            return None;
        })
        };
        let installed = if later.is_empty() {
            match run_build(job) {
                Some(ok) => ok,
                None => return DepOutcome::Failed,
            }
        } else {
            let later_deps = || {
                let mut rj = Job::new(&self.log);
                let ok = self.install_deps_bailout(&mut rj, id, &distname, depth, &later);
                (ok, rj.closure, rj.providers)
            };
            // when other threads have started them all, there's nothing to do alongside the
            // build but wait
            let only_waits = later.iter().all(|d| self.started(&d.module));
            let (built, (later_ok, rj_closure, rj_providers)) = std::thread::scope(|s| match (!only_waits).then(|| crate::threads::spawn(s, "split-deps runtime dependencies", later_deps)).flatten() {
                Some(h) => {
                    let built = run_build(job);
                    // not held while it waits for the dependencies (the first import wins)
                    if !h.is_finished() {
                        job.build_lock = None;
                    }
                    (built, h.join().unwrap_or((false, vec![], vec![])))
                }
                // no thread to spare (or no need for one): the build, then its later dependencies
                None => {
                    let built = run_build(job);
                    job.build_lock = None;
                    (built, later_deps())
                }
            });
            for p in rj_closure {
                if !job.closure.contains(&p) {
                    job.closure.push(p);
                }
            }
            job.providers.extend(rj_providers);
            if !later_ok {
                return DepOutcome::Failed;
            }
            match built {
                None => return DepOutcome::Failed,
                Some(true) => true,
                // it may have needed a runtime requirement it didn't declare for the build:
                // once more, with all of them there
                Some(false) => {
                    self.log.log("-> building again with the runtime requirements on @INC\n");
                    match run_build(job) {
                        Some(ok) => ok,
                        None => return DepOutcome::Failed,
                    }
                }
            }
        };

        if installed && self.opts.test_only {
            job.ok("");
            job.emit(&Event::Finished { dist: &distname, how: Done::Tested });
            DepOutcome::Satisfied
        } else if installed {
            let local = dist.module.as_ref().and_then(|m| self.local_versions.lock().unwrap().get(m).cloned().flatten());
            let version = dist.module_version.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| if !meta_version.is_empty() { meta_version.clone() } else { dist.version.clone() });
            let how = match &local {
                Some(l) if l == &version => format!("reinstalled {distname}"),
                Some(l) => {
                    let downgrade = Version::parse(&version).zip(Version::parse(l)).map(|(a, b)| a < b).unwrap_or(false);
                    format!("installed {} ({} from {})", distname, if downgrade { "downgraded" } else { "upgraded" }, l)
                }
                None => format!("installed {distname}"),
            };
            job.ok("");
            job.emit(&Event::Finished { dist: &distname, how: if self.opts.store_install { Done::Built } else { Done::Installed(&how) } });
            self.installed_dists.fetch_add(1, Ordering::SeqCst);
            let module_name = crate::pmfile::find_module_name(dir).unwrap_or_else(|| meta_name.replace('-', "::"));
            let configure: serde_json::Map<String, serde_json::Value> = config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl").map(|d| (d.module.clone(), serde_json::Value::from(if d.version.is_empty() { "0" } else { d.version.as_str() }))).collect();
            match self.save_meta(job, stuff, dist, dir, provides.unwrap_or_default(), &module_name, &meta_name, &meta_version, configure) {
                Ok(Some((artifact, ours))) => {
                    if ours && let Some(ib) = self.env_get("PERL_MM_OPT").and_then(|o| o.split_whitespace().find_map(|w| w.strip_prefix("INSTALL_BASE=").map(String::from))) {
                        crate::store::fix_staging_paths(&artifact, &Path::new(&ib).join("lib/perl5").join(&self.perl.archname), &job.closure);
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
            let what = if self.opts.test_only { "Testing" } else { "Installing" };
            job.fail(&format!("{} {} failed. See {} for details. Retry with --force to force install it.", what, stuff, self.log.path.display()), true);
            DepOutcome::Failed
        }
    }

    /// Build blib for a dist that opts in to static install (x_static_install: 1)
    fn static_build(&self, job: &mut Job, dir: &Path, meta: &Meta, distname: &str, depth: usize) -> bool {
        if let Err(e) = crate::static_install::build(dir, meta, &self.perl.path, &Some(self.perl.cfg("startperl").to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("#!{}", self.perl.path.display()))) {
            job.fail(&format!("Static build failed: {e}"), true);
            return false;
        }
        if self.opts.pod2man
            && let Err(e) = crate::static_install::manify(dir, &self.perl.path, Some(self.perl.cfg("man1ext")).filter(|e| !e.is_empty()).unwrap_or("1"), Some(self.perl.cfg("man3ext")).filter(|e| !e.is_empty()).unwrap_or("3pm"))
        {
            job.fail(&format!("Static build failed: making man pages: {e}"), true);
            return false;
        }
        self.log.log("Built blib statically\n");
        let files = crate::static_install::test_files(dir, true);
        if !files.is_empty() {
            let mut cmd = vec![
                self.perl.path.to_string_lossy().into_owned(),
                "-MExtUtils::Command::MM".into(),
                "-MTest::Harness".into(),
                "-e".into(),
                "undef *Test::Harness::Switches; test_harness(0, 'blib/lib', 'blib/arch')".into(),
            ];
            cmd.extend(files);
            if !self.test(job, dir, meta, cmd, distname, depth) {
                return false;
            }
        }
        if depth == 0 && self.opts.test_only {
            return true;
        }
        if self.opts.no_staging {
            return true;
        }
        let Some(base) = &self.local_lib else { return false };
        let _g = self.install_lock.lock().unwrap();
        let main_module = crate::pmfile::find_module_name(dir).unwrap_or_else(|| meta.name.replace('-', "::"));
        match crate::static_install::install(&self.perl.path, dir, Path::new(base), &self.perl.archname, &main_module) {
            Ok(()) => true,
            Err(e) => {
                job.fail(&format!("Static install failed: {e}"), true);
                false
            }
        }
    }

    /// cpanm's save_meta: blib/meta installed with ExtUtils::Install into
    /// lib/perl5/$archname/.meta/$distvname, under sudo with --sudo (PER-103: bead wrote it
    /// itself, and into a root-owned lib that failed without a word). A failure is logged, as
    /// in cpanm, and doesn't fail the install.
    fn install_meta(&self, job: &Job, dir: &Path, distvname: &str) {
        let base = match self.env_get("PERL_MM_OPT").and_then(|o| o.split_whitespace().find_map(|w| w.strip_prefix("INSTALL_BASE=").map(String::from))) {
            Some(ib) => format!("{ib}/lib/perl5"),
            None => self.perl.cfg("sitelibexp").to_string(),
        };
        let dest = Path::new(&base).join(&self.perl.archname).join(".meta").join(distvname);
        let mut cmd = vec![self.perl.path.display().to_string(), "-MExtUtils::Install=install".into(), "-e".into(), "install({ 'blib/meta' => shift })".into(), dest.display().to_string()];
        if self.opts.sudo {
            cmd.insert(0, "sudo".into());
        }
        let spec = self.spec(job, dir, cmd, vec![], None);
        let _g = self.install_lock.lock().unwrap();
        runner::run(&self.log, &spec, None, &self.base);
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

    /// Record the install (cpanm's .meta/<dist>/install.json in the lib, for CPAN dists)
    /// and publish the build as an artifact when there's a artifact repository. Returns the artifact.
    #[allow(clippy::too_many_arguments)]
    fn save_meta(
        &self,
        job: &Job,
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
        if !from_cpan && self.opts.artifact_repo.is_none() {
            return Ok(None);
        }
        // a dist that's no PAUSE path (a URL, a file, a directory) and has no META is named
        // by its configure's MYMETA, as its build's lines are, not by a guess from its
        // archive's name (PER-180: a VERSION_FROM that EUMM can't read is version 0). With
        // a META the archive's name stays (a patched Foo-1.0-patched.tar.gz)
        let by_meta = dist.pathname.is_none() && !meta_name.is_empty() && !["META.json", "META.yml"].iter().any(|f| dir.join(f).is_file());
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
            "target": target,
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
        // where a git build came from: a cpanfile's git/ref picks builds by it (PER-90)
        if let Some(g) = &dist.git {
            json["git"] = g.clone().into();
            json["git_ref"] = dist.git_ref.clone().into();
        }
        // made with the cpanfile's build options: only a project asking for them uses it (PER-73)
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
        // a artifact's lib is thrown away; rollout installs .meta from the artifact (PER-46)
        if from_cpan && self.opts.artifact_repo.is_none() {
            self.install_meta(job, dir, &distvname);
        }
        let Some(repo) = &self.opts.artifact_repo else { return Ok(None) };
        // a build in our work dir can be moved into the artifact repository; the user's own directory is copied
        let copy = !dir.starts_with(&self.base);
        let owner = self.store_owner(dist, if from_cpan { &dist.cpanid } else { "" });
        // a forced rebuild replaces what's there; else the first copy wins (another process's,
        // built at the same moment, which it may be installing from)
        let (artifact, ours) = crate::store::import(dir, repo, &owner, &distvname, copy, !self.reuses_artifact(dist))?;
        if !ours {
            self.log.log(&format!("-> using the artifact {} another process imported first\n", artifact.display()));
        }
        self.artifacts.lock().unwrap().push(artifact.clone());
        Ok(Some((artifact, ours)))
    }

    /// cpanm's extract_meta_prereqs: the first of MYMETA.json, MYMETA.yml (then META.json,
    /// META.yml for a static META) that exists; if that one doesn't load, no deps. Features
    /// are chosen from that file's own (a Makefile.PL may add some to MYMETA).
    fn find_prereqs(&self, job: &mut Job, dir: &Path, meta: &Meta, depth: usize, phases: &[&str]) -> Result<Vec<Dep>, String> {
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
        if dir.join("Makefile.PL").exists() || dir.join("Build.PL").exists() {
            job.fail("No MYMETA file is found after configure. Your toolchain is too old?", false);
        }
        Ok(vec![])
    }

    fn use_unsafe_inc(&self, job: &mut Job, meta: &Meta) -> String {
        if let Ok(v) = std::env::var("PERL_USE_UNSAFE_INC") {
            return v;
        }
        if let Some(v) = &meta.x_use_unsafe_inc {
            job.chat(&format!("Distribution opts in x_use_unsafe_inc: {v}\n"));
            return v.clone();
        }
        "1".into()
    }

    /// Whether an artifact's blib/arch has a file other than MakeMaker's `.exists` markers
    fn arch_has_files(&self, artifact: &Path) -> bool {
        fn any_file(dir: &Path) -> bool {
            std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().any(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { any_file(&e.path()) } else { e.file_name() != ".exists" }))
        }
        if let Some(&b) = self.arch_files.lock().unwrap().get(artifact) {
            return b;
        }
        let b = any_file(&artifact.join("blib/arch"));
        self.arch_files.lock().unwrap().insert(artifact.to_path_buf(), b);
        b
    }

    fn spec(&self, job: &Job, dir: &Path, argv: Vec<String>, extra_env: Vec<(String, String)>, args: Option<&String>) -> Spec {
        let mut env = self.env.clone();
        if !job.closure.is_empty() {
            // the dependencies' blibs first, then whatever PERL5LIB/PATH the lib setup gave
            let mut libs = vec![];
            let mut bins = vec![];
            for a in &job.closure {
                // a pure-Perl build's blib/arch has only MakeMaker's .exists files: left off,
                // each perl the step runs has one directory fewer to look through (PER-171)
                if self.arch_has_files(a) {
                    libs.push(a.join("blib/arch").display().to_string());
                }
                libs.push(a.join("blib/lib").display().to_string());
                if a.join("blib/script").is_dir() {
                    bins.push(a.join("blib/script").display().to_string());
                }
            }
            if let Some(old) = self.env_get("PERL5LIB").filter(|s| !s.is_empty()) {
                libs.push(old);
            }
            env.push(("PERL5LIB".into(), libs.join(path_sep())));
            if !bins.is_empty() {
                if let Some(old) = self.env_get("PATH") {
                    bins.push(old);
                }
                env.push(("PATH".into(), bins.join(path_sep())));
            }
        }
        // the target perl first in PATH, so `perl` in Makefiles and tests is the same perl
        if let Some(bin) = self.perl.path.parent() {
            let path = env.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).or_else(|| self.env_get("PATH")).unwrap_or_default();
            env.push(("PATH".into(), format!("{}:{}", bin.display(), path)));
        }
        env.extend(extra_env);
        env.extend(job.build_env.iter().cloned());
        let argv = match args {
            Some(a) if !a.is_empty() => Argv::Shell(format!("{} {}", argv.iter().map(|s| runner::shell_quote(s)).collect::<Vec<_>>().join(" "), a)),
            _ => Argv::List(argv),
        };
        Spec { argv, cwd: dir.to_path_buf(), env, env_remove: vec![] }
    }

    /// Whether the current thread's work is on a configure dependency's path.
    fn is_urgent(&self) -> bool {
        !crate::disabled("config-first") && (URGENT.get() || CUR_TASK.get().is_some_and(|t| self.urgent.lock().unwrap().contains(&t)))
    }

    /// A build slot for a `step` in `dir` (BEAD_TRACE marks when it starts waiting, with the
    /// slot's rank: the gap to the step's `start` is time spent queued for a slot). Dropping
    /// it records the step as done and its time for the ranks of later steps.
    fn slot(&self, dir: &Path, step: StepKind) -> Slot<'_> {
        let task = CUR_TASK.get();
        let rank = task.filter(|_| !crate::disabled("chain-first")).map_or(0, |t| {
            let st = self.state.lock().unwrap();
            let own = match (step, st.builds.get(&t)) {
                (StepKind::Test, _) | (_, None) => 0,
                (StepKind::Configure, _) => st.remaining_ms(t),
                (StepKind::Build, Some(b)) => st.step_ms(if b.xs { 2 } else { 1 }),
            };
            st.chain_ms(t, own)
        });
        crate::trace::mark(|| format!("wait {} chain={rank}ms", trace_name(dir)));
        let guard = self.work_sem.acquire_ranked(self.slot_level(dir, step), rank);
        Slot { engine: self, _guard: guard, task, step, started: Instant::now() }
    }

    /// Who gets a free build slot first (PER-36): what some dist needs before it can
    /// configure (PER-84); then configure steps, which find the rest of the tree, so a long
    /// build deep in it starts sooner; then builds that compile C, the longest steps; then
    /// the rest.
    fn slot_level(&self, dir: &Path, step: StepKind) -> usize {
        if self.is_urgent() {
            return crate::sync::LEVELS - 1;
        }
        match step {
            StepKind::Configure if !crate::disabled("discover-first") => 2,
            StepKind::Build if !crate::disabled("xs-first") && compiles_c(dir) => 1,
            _ => 0,
        }
    }

    /// A step finished (`slot`'s guard dropped): record how far its dist got and how long it took
    fn step_done(&self, task: Option<TaskId>, step: StepKind, ms: u64) {
        let Some(task) = task else { return };
        let mut st = self.state.lock().unwrap();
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
            StepKind::Test => return,
        };
        let t = &mut st.step_ms[kind];
        t.0 += ms;
        t.1 += 1;
    }

    fn run_step(&self, spec: &Spec, timeout: u64, step: StepKind) -> Outcome {
        let _g = self.slot(&spec.cwd, step);
        let t = if timeout > 0 && !self.opts.verbose { Some(Duration::from_secs(timeout)) } else { None };
        runner::run(&self.log, spec, t, &self.base)
    }

    fn configure_this(&self, job: &mut Job, _dist: &Dist, dir: &Path, meta: &Meta, depth: usize) -> ConfigureState {
        let cf_path = dir.join(&self.opts.cpanfile_path);
        if cf_path.exists() && self.deps_only(depth) {
            return match CpanFile::load(&cf_path, Some(&self.perl.path)) {
                Ok(cf) => {
                    let _ = self.cpanfile_global.set(cf.clone());
                    ConfigureState { configured: true, configured_ok: true, use_module_build: false, cpanfile: Some(cf) }
                }
                Err(e) => {
                    job.fail(&e.to_string(), true);
                    ConfigureState { configured: true, configured_ok: false, ..Default::default() }
                }
            };
        }
        if self.opts.skip_configure {
            let eumm = dir.join("Makefile").exists();
            let mb = dir.join("Build").is_file();
            return ConfigureState { configured: true, configured_ok: eumm || mb, use_module_build: mb, cpanfile: None };
        }
        if self.deps_only(depth) && meta.dynamic_config == Some(false) {
            // Menlo: configured_ok => exists $dist->{meta}{prereqs}
            return ConfigureState { configured: true, configured_ok: meta.has_prereqs, use_module_build: false, cpanfile: None };
        }
        let mut st = ConfigureState::default();
        let pid = std::process::id().to_string();
        let mut mm_opt = self.env_get("PERL_MM_OPT").unwrap_or_default();
        let mut mb_opt = self.env_get("PERL_MB_OPT").unwrap_or_default();
        if !self.opts.pod2man {
            mm_opt.push_str(" INSTALLMAN1DIR=none INSTALLMAN3DIR=none");
            mb_opt.push_str(" --config installman1dir= --config installsiteman1dir= --config installman3dir= --config installsiteman3dir=");
        }
        if self.opts.pure_perl {
            mm_opt.push_str(" PUREPERL_ONLY=1");
            mb_opt.push_str(" --pureperl-only");
        }
        let unsafe_inc = self.use_unsafe_inc(job, meta);
        let env = vec![
            ("PERL5_CPAN_IS_RUNNING".to_string(), pid.clone()),
            ("PERL5_CPANPLUS_IS_RUNNING".to_string(), pid.clone()),
            ("PERL5_CPANM_IS_RUNNING".to_string(), pid),
            ("PERL_MM_USE_DEFAULT".to_string(), if self.opts.interactive { "".into() } else { "1".into() }),
            ("PERL_MM_OPT".to_string(), mm_opt),
            ("PERL_MB_OPT".to_string(), mb_opt),
            ("PERL_USE_UNSAFE_INC".to_string(), unsafe_inc),
        ];
        let mut env = env;
        let run_args = if depth == 0 { self.opts.build_args.get("configure") } else { None };
        if let Some(a) = &job.pref {
            env.extend(a.env_for("pl"));
        }
        // the cpanfile's configure_args for this dist (else its distroprefs' pl.args), then
        // the run's --configure-args
        let own = job.configure_args.clone().or_else(|| job.pref.as_ref().and_then(|a| a.args_for("pl").cloned()));
        let joined = match (&own, run_args) {
            (Some(c), Some(r)) => Some(format!("{c} {r}")),
            (Some(c), None) => Some(c.clone()),
            (None, r) => r.cloned(),
        };
        let args = joined.as_ref();
        let perl = self.perl.path.to_string_lossy().into_owned();

        if dir.join("Build.PL").exists() {
            job.chat("Running Build.PL\n");
            let spec = self.with_has_compiler(self.spec(job, dir, vec![perl.clone(), "Build.PL".into()], env.clone(), args));
            match self.run_step(&spec, self.opts.configure_timeout, StepKind::Configure) {
                Outcome::Ok => st.configured_ok = dir.join("Build").is_file(),
                Outcome::TimedOut => job.fail(&runner::timeout_message(self.opts.configure_timeout), false),
                Outcome::Failed => {}
            }
            st.use_module_build = true;
            st.configured = true;
        }
        if !st.configured_ok && dir.join("Makefile.PL").exists() {
            job.chat("Running Makefile.PL\n");
            let spec = self.with_has_compiler(self.spec(job, dir, vec![perl, "Makefile.PL".into()], env, args));
            match self.run_step(&spec, self.opts.configure_timeout, StepKind::Configure) {
                Outcome::Ok => st.configured_ok = dir.join("Makefile").exists(),
                Outcome::TimedOut => job.fail(&runner::timeout_message(self.opts.configure_timeout), false),
                Outcome::Failed => {}
            }
            if st.configured_ok {
                st.use_module_build = false;
            }
            st.configured = true;
        }
        st
    }

    /// A configure step's spec with Bead::HasCompiler loaded, once the probe found a compiler.
    /// Its runtime goes first on PERL5LIB, and as -I in PERL5OPT only when its path has no
    /// whitespace: perl splits PERL5OPT on it, which broke every Makefile.PL there. A ':' in
    /// it (PERL5LIB's separator) leaves the step without it: it only saves time.
    fn with_has_compiler(&self, mut spec: Spec) -> Spec {
        let Some(Some(rt)) = self.cc_ok.get() else { return spec };
        let rt = rt.to_string_lossy();
        if rt.contains(':') {
            return spec;
        }
        let last = |env: &[(String, String)], key: &str| env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).or_else(|| std::env::var(key).ok()).unwrap_or_default();
        // -I too when the path allows it (no whitespace), so a step that resets PERL5LIB still finds it
        let inc = if rt.contains(char::is_whitespace) { String::new() } else { format!(" -I{rt}") };
        let lib = last(&spec.env, "PERL5LIB");
        let opt = last(&spec.env, "PERL5OPT");
        spec.env.push(("PERL5LIB".into(), if lib.is_empty() { rt.into_owned() } else { format!("{rt}{}{lib}", path_sep()) }));
        spec.env.push(("PERL5OPT".into(), format!("{opt}{inc} -MBead::HasCompiler").trim_start().to_string()));
        spec
    }

    fn base_env(&self, job: &mut Job, meta: &Meta, test: bool) -> Vec<(String, String)> {
        let mut env = vec![
            ("PERL_MM_USE_DEFAULT".to_string(), if self.opts.interactive { "".into() } else { "1".into() }),
            ("PERL_USE_UNSAFE_INC".to_string(), self.use_unsafe_inc(job, meta)),
        ];
        if test {
            env.push(("NONINTERACTIVE_TESTING".into(), if self.opts.interactive { "".into() } else { "1".into() }));
        }
        env
    }

    /// `make`, with -jN when CPUs are idle: N takes the build slots free right now (they're
    /// held while it runs), so a big XS dist at the end of the tree (Moose: 1.9s -> 0.9s)
    /// uses the machine. Not every Makefile is parallel-safe: a failed parallel make is
    /// retried serially.
    fn make_build(&self, job: &mut Job, dir: &Path, meta: &Meta, depth: usize) -> bool {
        if self.opts.jobs > 1 && !crate::disabled("make-j") {
            let quiet = self.quiet_cc_for(dir);
            // the step's own slot first, then the free ones on top; the step doesn't take a
            // slot again (taking the extras first could leave none for it: a hang)
            let own = self.slot(dir, StepKind::Build);
            let extra = self.work_sem.try_acquire_up_to(7);
            // at least -j4 even when every slot is taken: the -j is fixed when make starts,
            // and a long XS build (Moose's make: 0.66s at -j8, 1.7s plain) that happens to
            // start in a busy moment shouldn't run serially after the others finish
            let j = (extra.len() + 1).max(4.min(self.opts.jobs));
            if j > 1 {
                let ok = self.build_held(job, dir, meta, self.make_cmd(dir, Some(j)), depth, quiet);
                drop(extra);
                drop(own);
                if ok {
                    return true;
                }
                let _ = crate::runner::take_last_failure();
                job.chat("Parallel make failed; retrying with plain make\n");
                self.log.log("-> parallel make failed; retrying with plain make\n");
            } else {
                drop(own);
            }
        }
        self.build(job, dir, meta, self.make_cmd(dir, None), depth)
    }

    /// `make [-jN]`, and for a MakeMaker Makefile `MKPATH=mkdir -p`: EUMM's MKPATH is
    /// `perl -MExtUtils::Command -e mkpath` (File::Path::mkpath, mode 0777 under the umask,
    /// as mkdir -p), run once per blib directory, ~10 perl start-ups per dist (PER-86).
    /// A macro on make's command line reaches sub-makes too.
    fn make_cmd(&self, dir: &Path, j: Option<usize>) -> Vec<String> {
        let mut cmd = vec![self.make.clone()];
        if let Some(j) = j {
            cmd.push(format!("-j{j}"));
        }
        if !crate::disabled("mm-shell") && is_makemaker_makefile(dir) {
            cmd.push("MKPATH=mkdir -p".into());
        }
        cmd
    }

    /// Whether build steps tell clang, through its driver's CCC_OVERRIDE_OPTIONS (a leading
    /// `#` keeps it silent), not to warn about compound tokens split by a macro. Perl's
    /// headers set it off (STMT_START/STMT_END as `({ ... })`, the hash macros), and clang
    /// takes a while to print them all: Moose's make, 851 warnings and a 1.6MB log, takes
    /// ~0.58s -> ~0.46s at -j8, and each smaller XS dist's 10-40ms less (PER-55). Only for a compiler that takes the
    /// flag without a word (an older clang would warn about an unknown option, and fail with
    /// -Werror; gcc ignores the variable), and not over the user's own CCC_OVERRIDE_OPTIONS.
    fn mute_token_split(&self) -> bool {
        *self.cc_quiet.get_or_init(|| {
            if crate::disabled("quiet-cc") || std::env::var_os("CCC_OVERRIDE_OPTIONS").is_some() || self.opts.pure_perl {
                return false;
            }
            let cc = self.perl.cfg("cc");
            let mut words = cc.split_whitespace();
            let Some(prog) = words.next() else { return false };
            std::process::Command::new(prog)
                .args(words)
                .args(["-Werror", QUIET_CC_FLAG, "-fsyntax-only", "-x", "c", "/dev/null"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    }

    /// Whether this build step mutes clang's token-split warnings: asked before the step
    /// takes its slot, so the compiler probe isn't timed as a build, and only of a build that
    /// may compile C
    fn quiet_cc_for(&self, dir: &Path) -> bool {
        build_may_compile(dir) && self.mute_token_split()
    }

    fn build(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, depth: usize) -> bool {
        let quiet = self.quiet_cc_for(dir);
        let _g = self.slot(dir, StepKind::Build);
        self.build_held(job, dir, meta, cmd, depth, quiet)
    }

    /// `build` with the caller holding the step's slot(s); `quiet` is `quiet_cc_for`'s answer
    fn build_held(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, depth: usize, quiet: bool) -> bool {
        let mut env = self.base_env(job, meta, false);
        if quiet {
            env.push(("CCC_OVERRIDE_OPTIONS".into(), format!("#+{QUIET_CC_FLAG}")));
        }
        let args = self.step_args(job, "make", if depth == 0 { self.opts.build_args.get("build") } else { None });
        if let Some(a) = &job.pref {
            env.extend(a.env_for("make"));
        }
        let spec = self.spec(job, dir, cmd, env, args.as_ref());
        let t = if self.opts.build_timeout > 0 && !self.opts.verbose { Some(Duration::from_secs(self.opts.build_timeout)) } else { None };
        match runner::run(&self.log, &spec, t, &self.base) {
            Outcome::Ok => true,
            Outcome::TimedOut => {
                job.fail(&runner::timeout_message(self.opts.build_timeout), false);
                false
            }
            Outcome::Failed => false,
        }
    }

    /// A step's extra arguments: its distroprefs' `args` for the phase, then the run's own
    fn step_args(&self, job: &Job, phase: &str, run: Option<&String>) -> Option<String> {
        match (job.pref.as_ref().and_then(|a| a.args_for(phase)), run) {
            (Some(p), Some(r)) => Some(format!("{p} {r}")),
            (Some(p), None) => Some(p.clone()),
            (None, r) => r.cloned(),
        }
    }

    fn test(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, distname: &str, depth: usize) -> bool {
        if self.opts.notest {
            return true;
        }
        if let Some(a) = job.pref.clone().filter(|a| a.skip_test) {
            job.chat(&format!("Skipping the tests of {distname}, as distroprefs {} says\n", a.label));
            return true;
        }
        let mut env = self.base_env(job, meta, true);
        let args = self.step_args(job, "test", if depth == 0 { self.opts.build_args.get("test") } else { None });
        if let Some(a) = &job.pref {
            env.extend(a.env_for("test"));
        }
        let spec = self.spec(job, dir, cmd, env, args.as_ref());
        match self.run_step(&spec, self.opts.test_timeout, StepKind::Test) {
            Outcome::Ok => true,
            other => {
                if matches!(other, Outcome::TimedOut) {
                    job.fail(&runner::timeout_message(self.opts.test_timeout), false);
                }
                if self.opts.force {
                    job.fail(&format!("Testing {distname} failed but installing it anyway."), false);
                    true
                } else {
                    job.fail("", false);
                    false
                }
            }
        }
    }

    fn install(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, uninst: &[&str], depth: usize) -> bool {
        if (depth == 0 && self.opts.test_only) || self.opts.no_staging {
            return true;
        }
        self.run_install(job, dir, meta, cmd, uninst, depth, vec![], &[])
    }

    /// cpanm's install step: `make install` / `./Build install` with the install env and args
    /// of the dist's distroprefs, under sudo with --sudo, one at a time
    #[allow(clippy::too_many_arguments)]
    fn run_install(&self, job: &mut Job, dir: &Path, meta: &Meta, mut cmd: Vec<String>, uninst: &[&str], depth: usize, extra_env: Vec<(String, String)>, env_remove: &[&str]) -> bool {
        let mut env = vec![("PERL_USE_UNSAFE_INC".to_string(), self.use_unsafe_inc(job, meta))];
        env.extend(extra_env);
        if let Some(a) = &job.pref {
            env.extend(a.env_for("install"));
        }
        if self.opts.sudo {
            cmd.insert(0, "sudo".into());
        }
        if self.opts.uninstall_shadows && self.env_get("PERL_MM_OPT").is_none() {
            cmd.extend(uninst.iter().map(|s| s.to_string()));
        }
        let args = self.step_args(job, "install", if depth == 0 { self.opts.build_args.get("install") } else { None });
        let mut spec = self.spec(job, dir, cmd, env, args.as_ref());
        spec.env.retain(|(k, _)| !env_remove.contains(&k.as_str()));
        spec.env_remove.extend(env_remove.iter().map(|k| k.to_string()));
        let _g = self.install_lock.lock().unwrap();
        matches!(runner::run(&self.log, &spec, None, &self.base), Outcome::Ok)
    }

    /// `bead lib install --use-install-command`: the dist's own `make install` / `./Build
    /// install`, run in its build in the artifact repository through cpanm's install step
    /// (run_install), into the install base `base` (INSTALL_BASE / --install_base, as cpanm's
    /// -l/-L pass it) or, with None, the perl's site library. The build was configured for
    /// bead's staging lib, so the destination's directories go on the command line.
    /// Ok(false): the build has neither a Makefile nor a Build script (a static install).
    pub fn install_command(&self, artifact: &Path, base: Option<&Path>) -> std::result::Result<bool, String> {
        let mut job = Job::new(&self.log);
        let meta = crate::store::load_meta(artifact).unwrap_or_default();
        let perl = self.perl.path.to_string_lossy().into_owned();
        let mb = artifact.join("Build").is_file();
        if !mb && !artifact.join("Makefile").exists() {
            return Ok(false);
        }
        let mut cmd = if mb { vec![perl, "./Build".into(), "install".into()] } else { vec![self.make.clone(), "install".into()] };
        let (env, remove): (Vec<(String, String)>, &[&str]) = match base {
            Some(b) => {
                let b = b.display().to_string();
                if mb {
                    cmd.push(format!("--install_base={b}"));
                } else {
                    cmd.push(format!("INSTALL_BASE={b}"));
                    // the .packlist ExtUtils::Install merges into the new one is the base's,
                    // not the same dist's in the perl's site library (whose files the base's
                    // .packlist would list, for `bead lib uninstall` to refuse)
                    let arch = format!("{b}/lib/perl5/{}", self.perl.archname);
                    cmd.extend([format!("SITEARCHEXP={arch}"), format!("VENDORARCHEXP={arch}")]);
                }
                (vec![("PERL_MM_OPT".into(), format!("INSTALL_BASE={b}")), ("PERL_MB_OPT".into(), format!("--install_base \"{b}\""))], &[])
            }
            None if mb => {
                // Module::Build reads PERL_MB_OPT on every run: bead's own names the staging lib
                cmd.push("--install_base=".into());
                (vec![], &["PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT"])
            }
            None => {
                cmd.push("INSTALL_BASE=".into());
                for fam in ["", "SITE", "VENDOR"] {
                    for what in ["LIB", "ARCH", "BIN", "SCRIPT", "MAN1DIR", "MAN3DIR"] {
                        let var = match (fam, what) {
                            ("", "LIB") => "INSTALLPRIVLIB".to_string(),
                            ("", "ARCH") => "INSTALLARCHLIB".to_string(),
                            _ => format!("INSTALL{fam}{what}"),
                        };
                        let v = self.perl.cfg(&var.to_lowercase());
                        cmd.push(format!("{var}={}", if v.is_empty() && what.starts_with("MAN") { "none" } else { v }));
                    }
                }
                (vec![], &["PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT"])
            }
        };
        let ok = self.run_install(&mut job, artifact, &meta, cmd, if mb { &["--uninst", "1"] } else { &["UNINST=1"] }, 0, env, remove);
        if ok { Ok(true) } else { Err(format!("{} install failed. See {} for details.", if mb { "./Build" } else { "make" }, self.log.path.display())) }
    }

    // ---- uninstall ----------------------------------------------------------------

    fn uninstall_module(&self, module: &str) -> bool {
        let mut job = Job::new(&self.log);
        let inc: Vec<String> = match &self.local_lib {
            Some(ll) => vec![format!("{}/lib/perl5/{}", ll, self.perl.archname), format!("{}/lib/perl5", ll)],
            None => vec![self.perl.cfg("installsitearch").to_string(), self.perl.cfg("installsitelib").to_string()],
        };
        let found = self.checker.find(module, &inc, &self.perl_lib_dirs).ok().flatten();
        let packlist = found.as_ref().and_then(|f| find_packlist(&inc, &f.file));
        let (Some(found), Some(packlist)) = (found, packlist) else {
            job.fail(
                &format!(
                    "{} is not found in the following directories and can't be uninstalled.\n\n{}\n\n",
                    module,
                    inc.iter().map(|d| format!("  {d}")).collect::<Vec<_>>().join("  \n")
                ),
                true,
            );
            return false;
        };
        let files = read_packlist(&packlist);
        let shadow = self.perl.inc.iter().filter(|d| self.checker.find(module, &[d.to_string()], &[]).ok().flatten().is_some()).count() >= 2;
        let _ = found;
        let files: Vec<String> = if shadow || self.local_lib.is_some() {
            files.into_iter().filter(|f| self.should_unlink(f)).collect()
        } else {
            files
        };
        job.diag(&format!("{module} contains the following files:\n\n"), false);
        for f in &files {
            job.diag(&format!("  {f}\n"), false);
        }
        job.diag("\n", false);
        job.diag("\n", false);
        for f in files.iter().chain(std::iter::once(&packlist.to_string_lossy().into_owned())) {
            job.diag(&format!("Unlink: {f}\n"), false);
            if let Err(e) = std::fs::remove_file(f) {
                job.fail(&format!("{e}: {f}"), false);
            }
        }
        job.diag("\n", false);
        job.diag(&format!("Successfully uninstalled {module}\n"), true);
        true
    }

    fn should_unlink(&self, file: &str) -> bool {
        if let Some(ll) = &self.local_lib {
            path_under(file, ll)
        } else {
            !["installbin", "installscript", "installman1dir", "installman3dir"]
                .iter()
                .map(|k| self.perl.cfg(k))
                .any(|d| !d.is_empty() && path_under(file, d))
        }
    }
}

/// What a dist without a CPAN name is built from, the same for a path and a `file:` url
/// naming one archive: its directory or file (real path), else its url
fn source_key(dist: &Dist) -> Option<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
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

/// Whether `file` is in `dir`, by path components: /tmp/l doesn't hold /tmp/lib2/x (cpanm
/// compares the strings)
fn path_under(file: &str, dir: &str) -> bool {
    Path::new(file).starts_with(dir)
}

fn read_packlist(p: &Path) -> Vec<String> {
    crate::libs::read_packlist(p).into_iter().map(|f| f.to_string_lossy().into_owned()).collect()
}

fn find_packlist(inc: &[String], module_file: &str) -> Option<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.file_name().map(|n| n == ".packlist").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    let mut packlists = vec![];
    for d in inc {
        walk(&Path::new(d).join("auto"), &mut packlists);
    }
    packlists.into_iter().find(|p| read_packlist(p).iter().any(|l| l == module_file))
}

#[derive(Default)]
struct ConfigureState {
    configured: bool,
    configured_ok: bool,
    use_module_build: bool,
    cpanfile: Option<CpanFile>,
}

fn access_w(p: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    match CString::new(p.as_os_str().as_bytes()) {
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 },
        Err(_) => false,
    }
}

/// Tarballs from the public CPAN mirror network share one cache namespace (a PAUSE path
/// names the same file on all of them). Any other mirror (a darkpan) gets its own, keyed by
/// its whole base URL: two on one host (https://host/teamA, https://host/teamB) may each
/// have a different A/AU/AUTHOR/Priv-1.0.tar.gz (PER-149). One at a host's root, without
/// credentials, keeps the host name it always had; any other is its host and path plus a
/// hash of the whole base URL, credentials included, which never appear in the name.
fn cache_namespace(uri: &str) -> String {
    let base = uri.split("/authors/id/").next().unwrap_or(uri);
    let (scheme, rest) = base.split_once("://").unwrap_or(("", base));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (userinfo, host) = match authority.rsplit_once('@') {
        Some((u, h)) => (Some(u), h),
        None => (None, authority),
    };
    let host = host.to_ascii_lowercase();
    if public_cpan_host(&host) {
        return "cpan".into();
    }
    let path = path.trim_matches('/');
    if path.is_empty() && userinfo.is_none() {
        return sanitize(&host);
    }
    let key = format!("{}://{}{host}/{path}", scheme.to_ascii_lowercase(), userinfo.map(|u| format!("{u}@")).unwrap_or_default());
    let readable: String = sanitize(&format!("{host}/{path}")).chars().take(64).collect();
    format!("{readable}-{}", crate::index::short_hash(&key))
}

/// Where the engine keeps `pathname` fetched from `mirror`: its copy in the download
/// cache's namespace for that mirror, or, for a file: mirror (not cached), the mirror's
/// own file. None when the path would leave the cache or the mirror.
pub(crate) fn mirror_archive(cache_dir: &Path, mirror: &str, pathname: &str) -> Option<PathBuf> {
    let mirror = mirror.trim_end_matches('/');
    if let Some(dir) = crate::http::file_url_path(mirror) {
        let root = dir.ok()?.join("authors/id");
        return crate::dist::contained(&root, &root.join(pathname)).ok();
    }
    let root = cache_dir.join("dists");
    crate::dist::contained(&root, &root.join(cache_namespace(&format!("{mirror}/authors/id/{pathname}"))).join(pathname)).ok()
}

/// `Dist::cpan`, or the job fails with what's wrong with `path` (`what` gave it)
fn cpan_dist(job: &mut Job, what: &str, path: &str, url: Option<String>, mirrors: &[String]) -> Option<Dist> {
    match Dist::cpan(path, url, mirrors) {
        Ok(d) => Some(d),
        Err(e) => {
            job.fail(&format!("{what}: {e}"), true);
            None
        }
    }
}

/// A host of the public CPAN mirror network (lowercase, no port)
pub(crate) fn public_cpan_host(host: &str) -> bool {
    const PUBLIC: &[&str] = &["www.cpan.org", "cpan.org", "cpan.metacpan.org", "backpan.perl.org", "cpan.cpantesters.org", "www.cpan.org.", "cpan.perl.org"];
    PUBLIC.contains(&host) || host.ends_with(".metacpan.org")
}

/// Where a dist's archive goes in the work directory, and what keys its lookahead fetch:
/// the author's directory and the file name, so two authors' Foo-1.0.tar.gz don't meet
/// (PER-147): AUTHOR/Foo-1.0.tar.gz, a directory a file name without an author can't be.
pub(super) fn work_name(dist: &Dist, name: &str) -> String {
    if dist.cpanid.is_empty() { name.to_string() } else { format!("{}/{name}", dist.cpanid) }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// "Plack@1.2" -> ("Plack", "== 1.2"); "DBI~>= 1.0" -> ("DBI", ">= 1.0")
pub fn parse_module_args(arg: &str) -> (String, Option<String>) {
    let mut m = arg.to_string();
    if let Some((name, ver)) = arg.split_once('@')
        && !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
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

/// `git://host/x.git`, `https://host/x.git@REF`, `git@host:x.git`, `ssh://...`: the URL and the ref
fn git_target(s: &str) -> Option<(&str, Option<&str>)> {
    let is_url = ["git://", "http://", "https://", "ssh://", "file://"].iter().any(|p| s.starts_with(p));
    if !is_url && !s.starts_with("git@") {
        return None;
    }
    if let Some(i) = s.rfind(".git@") {
        return Some((&s[..i + 4], Some(&s[i + 5..]).filter(|r| !r.is_empty())));
    }
    (s.ends_with(".git") || s.starts_with("git://") || s.starts_with("git@")).then_some((s, None))
}

fn pause_path(s: &str) -> Option<String> {
    // ^(?:[A-Z]/[A-Z]{2}/)?([A-Z]{2}[\-A-Z0-9]*/.*)$
    let rest = {
        let b = s.as_bytes();
        if b.len() > 5 && b[0].is_ascii_uppercase() && b[1] == b'/' && b[2].is_ascii_uppercase() && b[3].is_ascii_uppercase() && b[4] == b'/' {
            &s[5..]
        } else {
            s
        }
    };
    let (id, tail) = rest.split_once('/')?;
    if id.len() >= 2 && id.as_bytes()[0].is_ascii_uppercase() && id.as_bytes()[1].is_ascii_uppercase() && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-') && !tail.is_empty() {
        Some(format!("{id}/{tail}"))
    } else {
        None
    }
}

/// What the perl ceiling (PER-35) makes of a release: go on with it, an older release in its
/// place, or none (no release in the range runs on the ceiling)
enum PerlPick {
    Fits,
    Older(Box<Dist>),
    Refused,
}

/// blib/meta/MYMETA.json: the configure's MYMETA.json, or its MYMETA.yml converted when
/// that's all it wrote (an old Module::Install or MakeMaker), so the artifact's readers
/// (requirements, snapshot, prebuilt reuse, the lib's .meta) see its prereqs either way.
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
fn meta_perl(meta: &Meta) -> Option<String> {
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

pub fn satisfy_version(version: &str, want: &str) -> bool {
    let want = if want.is_empty() { "0" } else { want };
    match Requirement::parse(want) {
        Ok(r) => r.accepts_str(if version.is_empty() { "0" } else { version }),
        Err(_) => false,
    }
}

fn unsatisfy_how(ver: &str, want: &str) -> String {
    if want.chars().all(|c| c.is_ascii_digit() || c == 'v' || c == '.' || c == '_') {
        format!("{ver} < {want}")
    } else {
        format!("{ver} doesn't satisfy {want}")
    }
}

fn with_version_range(v: Option<&str>) -> bool {
    v.map(|v| v.contains('<') || v.contains("!=") || v.contains("==")).unwrap_or(false)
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

/// Whether `dir`'s Makefile was written by ExtUtils::MakeMaker (its header says so).
fn is_makemaker_makefile(dir: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(dir.join("Makefile")).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    String::from_utf8_lossy(&head[..n]).contains("generated automatically by MakeMaker")
}

/// CPAN itself (www.cpan.org, cpan.metacpan.org), whose 02packages is what cpanmetadb serves;
/// any other mirror may be a DarkPAN
fn is_cpan_mirror(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or("").to_ascii_lowercase();
    matches!(host.as_str(), "www.cpan.org" | "cpan.org" | "cpan.metacpan.org")
}


/// cpanm's --auto-cleanup: remove work directories (`<epoch>.<pid>`) older than `days`;
/// 0 keeps them all
/// A new run's work directory: `<epoch>.<pid>`, as cpanm names it, or `<epoch>.<pid>.<n>`
/// when an earlier engine run of this process took that name in the same second
fn new_work_dir(work: &Path, now: u64) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let pid = std::process::id();
    for n in 0u32.. {
        let base = if n == 0 { work.join(format!("{now}.{pid}")) } else { work.join(format!("{now}.{pid}.{n}")) };
        match std::fs::create_dir(&base) {
            Ok(()) => return Ok(base),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn prune_work_dirs(work: &Path, days: u64) {
    if days == 0 {
        return;
    }
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(Duration::from_secs(days * 86400)) else { return };
    let Ok(rd) = std::fs::read_dir(work) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        // <epoch>.<pid>, or <epoch>.<pid>.<n> (new_work_dir)
        let named_like_run = name.to_str().is_some_and(|n| n.contains('.') && n.split('.').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())));
        let old = e.metadata().ok().filter(|m| m.is_dir()).and_then(|m| m.modified().ok()).is_some_and(|t| t < cutoff);
        if named_like_run && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// A file on cpan.metacpan.org is also tried on www.cpan.org, after: one CDN edge has
/// served 404 for a single file it has (Test-Fatal-0.019, to GitHub's runners, on every
/// try) while the other served it
fn with_cpan_fallback(uris: &[String]) -> Vec<String> {
    let mut out = uris.to_vec();
    for u in uris {
        for prefix in ["https://cpan.metacpan.org/authors/id/", "http://cpan.metacpan.org/authors/id/"] {
            if let Some(path) = u.strip_prefix(prefix) {
                let alt = format!("https://www.cpan.org/authors/id/{path}");
                if !out.contains(&alt) {
                    out.push(alt);
                }
            }
        }
    }
    out
}

/// "5.010001" -> "v5.10.1", as version->parse($])->normal
fn normal_version(v: &str) -> String {
    let (major, frac) = v.split_once('.').unwrap_or((v, ""));
    let frac = format!("{frac:0<6}");
    let n = |s: &str| s.parse::<u32>().unwrap_or(0);
    format!("v{}.{}.{}", major, n(&frac[0..3]), n(&frac[3..6]))
}

/// Put the cached archive `c` at `dest`: link (or copy) it to a new name, then rename that over
/// dest. dest may already be a link to `c` (a second fetch of the same archive), and copying
/// onto it would truncate the cached file itself.
fn place_cached(c: &Path, dest: &Path) -> std::io::Result<()> {
    let tmp = crate::atomic::temp_path(dest);
    if std::fs::hard_link(c, &tmp).is_err() {
        std::fs::copy(c, &tmp)?;
    }
    std::fs::rename(&tmp, dest)
}


#[cfg(test)]
mod tests {
    use super::*;

    /// the compiler probe is skipped only for a build that can't compile C
    #[test]
    fn which_builds_may_compile() {
        let d = std::env::temp_dir().join(format!("bead-may-compile-{}", std::process::id()));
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

    /// two engine runs of one process in the same second get a work directory each
    #[test]
    fn work_dirs_in_the_same_second_differ() {
        let w = std::env::temp_dir().join(format!("bead-workdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&w);
        let a = new_work_dir(&w, 1000).unwrap();
        let b = new_work_dir(&w, 1000).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.file_name().unwrap().to_string_lossy(), format!("1000.{}", std::process::id()));
        assert_eq!(b.file_name().unwrap().to_string_lossy(), format!("1000.{}.1", std::process::id()));
        // both are pruned as runs' directories
        let old = std::time::SystemTime::now() - Duration::from_secs(3 * 86400);
        for d in [&a, &b] {
            std::fs::File::open(d).unwrap().set_modified(old).unwrap();
        }
        std::fs::create_dir(w.join("keep")).unwrap();
        prune_work_dirs(&w, 1);
        let left: Vec<String> = std::fs::read_dir(&w).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["keep"]);
        let _ = std::fs::remove_dir_all(&w);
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
    /// artifact without that copy is read from the YAML (PER-152).
    #[test]
    fn yaml_only_mymeta_is_saved_as_json() {
        let d = std::env::temp_dir().join(format!("bead-mymeta-yml-{}", std::process::id()));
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
    fn uninstall_stays_in_the_lib() {
        assert!(path_under("/tmp/l/lib/perl5/Foo.pm", "/tmp/l"));
        assert!(path_under("/tmp/l/lib/perl5/Foo.pm", "/tmp/l/"));
        assert!(path_under("/tmp/l", "/tmp/l"));
        assert!(!path_under("/tmp/lib2/lib/perl5/Foo.pm", "/tmp/l"));
        assert!(!path_under("/tmp/l2", "/tmp/l"));
        assert!(!path_under("/usr/local/bin/foo", "/usr/local/bin2"));
    }

    #[test]
    fn cpan_mirror() {
        assert!(is_cpan_mirror("https://www.cpan.org/"));
        assert!(is_cpan_mirror("http://cpan.metacpan.org"));
        assert!(!is_cpan_mirror("https://darkpan.example.com/"));
        assert!(!is_cpan_mirror("file:///srv/minicpan"));
    }

    #[test]
    fn normal_version() {
        assert_eq!(super::normal_version("5.010001"), "v5.10.1");
        assert_eq!(super::normal_version("5.034001"), "v5.34.1");
        assert_eq!(super::normal_version("5.008"), "v5.8.0");
        assert_eq!(super::normal_version("5.036000"), "v5.36.0");
    }

    #[test]
    fn cpan_fallback() {
        let u = |s: &str| s.to_string();
        assert_eq!(
            with_cpan_fallback(&[u("https://cpan.metacpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz")]),
            vec![u("https://cpan.metacpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz"), u("https://www.cpan.org/authors/id/R/RJ/RJBS/Test-Fatal-0.019.tar.gz")]
        );
        // a DarkPAN, or www.cpan.org already: as given
        assert_eq!(with_cpan_fallback(&[u("https://darkpan.example/authors/id/A/AB/ABC/X-1.tar.gz")]).len(), 1);
        assert_eq!(with_cpan_fallback(&[u("https://cpan.metacpan.org/authors/id/A/AB/ABC/X-1.tar.gz"), u("https://www.cpan.org/authors/id/A/AB/ABC/X-1.tar.gz")]).len(), 2);
    }

    #[test]
    fn module_args() {
        assert_eq!(parse_module_args("Plack@1.2"), ("Plack".into(), Some("== 1.2".into())));
        assert_eq!(parse_module_args("DBI~> 1.0, <= 2.0"), ("DBI".into(), Some("> 1.0, <= 2.0".into())));
        assert_eq!(parse_module_args("Foo"), ("Foo".into(), None));
        assert_eq!(parse_module_args("git://x/y.git@abc").1, None);
        assert_eq!(git_target("git://x/y.git@abc"), Some(("git://x/y.git", Some("abc"))));
        assert_eq!(git_target("https://github.com/a/b.git"), Some(("https://github.com/a/b.git", None)));
        assert_eq!(git_target("git@github.com:a/b.git@v1"), Some(("git@github.com:a/b.git", Some("v1"))));
        assert_eq!(git_target("https://cpan.org/x.tar.gz"), None);
        assert_eq!(git_target("Plack"), None);
        assert_eq!(pause_path("MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("M/MI/MIYAGAWA/Plack-1.0.tar.gz").as_deref(), Some("MIYAGAWA/Plack-1.0.tar.gz"));
        assert_eq!(pause_path("Plack"), None);
        assert_eq!(pause_path("JV/Getopt-Long-2.39.tar.gz").as_deref(), Some("JV/Getopt-Long-2.39.tar.gz"));
    }

    #[test]
    fn cache_namespace_keys_by_mirror() {
        let p = "/authors/id/A/AU/AUTHOR/Priv-1.0.tar.gz";
        // the public mirrors share one namespace, as they always did
        for m in ["https://www.cpan.org", "http://cpan.metacpan.org", "https://fastly.metacpan.org", "http://www.cpan.org/pub/CPAN", "https://backpan.perl.org"] {
            assert_eq!(cache_namespace(&format!("{m}{p}")), "cpan", "{m}");
        }
        // a darkpan at a host's root keeps its host name
        assert_eq!(cache_namespace(&format!("https://DarkPAN.example.com{p}")), "darkpan.example.com");
        assert_eq!(cache_namespace(&format!("http://darkpan.example.com:8080/{p}")), "darkpan.example.com_8080");
        // two paths on one host don't share
        let a = cache_namespace(&format!("https://darkpan.example.com/teamA{p}"));
        let b = cache_namespace(&format!("https://darkpan.example.com/teamB{p}"));
        assert_ne!(a, b);
        assert!(a.starts_with("darkpan.example.com_teamA-"), "{a}");
        assert_eq!(a, cache_namespace(&format!("https://darkpan.example.com/teamA/{p}")), "a trailing slash is the same mirror");
        // sanitizing alone would make these one name
        assert_ne!(cache_namespace(&format!("https://h.example/team_a{p}")), cache_namespace(&format!("https://h.example/team/a{p}")));
        // credentials: hashed, never in the name; different ones don't share
        let c = cache_namespace(&format!("https://alice:s3cret@darkpan.example.com{p}"));
        let d = cache_namespace(&format!("https://bob:other@darkpan.example.com{p}"));
        assert!(!c.contains("s3cret") && !c.contains("alice"), "{c}");
        assert_ne!(c, d);
        assert_ne!(c, "darkpan.example.com");
    }

    #[test]
    fn place_cached_twice_keeps_the_cache() {
        let d = std::env::temp_dir().join(format!("bead-place-cached-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (c, dest) = (d.join("cache.tar.gz"), d.join("Foo-1.0.tar.gz"));
        std::fs::write(&c, b"archive").unwrap();
        place_cached(&c, &dest).unwrap();
        place_cached(&c, &dest).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), b"archive");
        assert_eq!(std::fs::read(&dest).unwrap(), b"archive");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
