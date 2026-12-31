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
use crate::resolve::picker::{Ask, Origin, Pick, Picker};
use crate::runner::{self, Argv, Outcome, Spec};
use crate::sync::Semaphore;
use crate::version::Version;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

mod artifacts;
mod build;
mod checks;
mod deps;
mod fetch;
mod git;
mod lookahead;
mod makemaker;
mod named;
mod plan;
mod priority;
mod sched;
mod steps;
mod tasks;
mod workdir;
use artifacts::*;
use build::*;
use deps::*;
use fetch::*;
use named::*;
use priority::*;
use steps::*;
use tasks::*;
use sched::{Build, Cont, DepReq, DepWait, Next, ReqState, Work};
use workdir::*;
pub(crate) use checks::{meta_perl, perl_too_new, satisfy_version};
pub(crate) use fetch::{mirror_archive, set_vendor_archives, url_archive_is};
pub(crate) use git::git_ls_remote;
pub(crate) use workdir::new_run_dir;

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

impl State {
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
    integrity: OnceLock<HashMap<String, String>>,
    /// every CPAN archive must have its hash in `integrity`: one without is refused before
    /// anything in it runs (`caravan install --frozen` from more than one index)
    require_hashes: std::sync::atomic::AtomicBool,
    /// an archive from public CPAN that `integrity` has no hash for is checked against its
    /// author's CHECKSUMS before anything in it runs (`pause`)
    check_sums: std::sync::atomic::AtomicBool,
    /// the project's archives come from public CPAN alone (`pause::check_build`)
    only_public: std::sync::atomic::AtomicBool,
    /// and PAUSE's signature must say it's right, a build made before included
    require_signatures: std::sync::atomic::AtomicBool,
    /// check a build in the artifact repository against the lock before using it (`passes_lock`)
    check_cached: std::sync::atomic::AtomicBool,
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
    /// dists that weren't built because their dependencies failed: name => what failed
    bailed: Mutex<BTreeMap<String, Vec<String>>>,
    /// dists whose requirement on perl the perl in use doesn't meet: name => that requirement
    perl_needed: Mutex<BTreeMap<String, String>>,
    /// modules no source could be asked about (every one failed with a network error):
    /// module => the errors
    unreachable: Mutex<BTreeMap<String, Vec<String>>>,
    /// modules whose archive couldn't be downloaded, or repository cloned: module => why
    fetch_failed: Mutex<BTreeMap<String, String>>,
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

thread_local! {
    /// this thread is running a long build's steps, which don't make way for themselves.
    /// `run_build` runs its steps (make, test) on the thread that called it, and one thread
    /// runs one build at a time, so a flag per thread is enough
    static IN_LONG_BUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What a caught panic said
pub(crate) fn panic_message(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str())).unwrap_or("no message")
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
        let now = crate::clock::now_secs();
        prune_work_dirs(&home.join("work"), 7);
        let base = new_work_dir(&home.join("work"), now)?;
        // CARAVAN_LOG_DIR (CI keeping the logs as artifacts): a directory of the run's own
        // there, named as the work directory is; what's kept there is the caller's to clear
        let log_dir = match crate::dirs::log_dir() {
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
            integrity: OnceLock::new(),
            require_hashes: Default::default(),
            check_sums: Default::default(),
            only_public: Default::default(),
            require_signatures: Default::default(),
            check_cached: Default::default(),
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
            bailed: Mutex::new(BTreeMap::new()),
            perl_needed: Mutex::new(BTreeMap::new()),
            unreachable: Mutex::new(BTreeMap::new()),
            fetch_failed: Mutex::new(BTreeMap::new()),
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
            "caravan ({}) {} on perl {} built for {}\nWork directory is {}\n{}",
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

    /// Archive hashes a download must match (cpanfile.snapshot.sha256): pathname => sha256
    pub fn set_integrity(&self, hashes: HashMap<String, String>) {
        let _ = self.integrity.set(hashes);
    }

    /// The main CLI with package indexes: builds in the artifact repository are checked
    /// against the lock before they're used (`passes_lock`)
    pub fn check_cached_builds(&self) {
        self.check_cached.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Refuse a CPAN archive `set_integrity`'s hashes don't list
    pub fn require_hashes(&self) {
        self.require_hashes.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Check the archives `set_integrity`'s hashes don't list against CHECKSUMS (`pause`): for an
    /// install that records their hashes. `required`: PAUSE's signature must say they're right,
    /// and the archives of builds in the artifact repository are checked too, before they're
    /// used (`passes_lock`); `only_public`: the project has no private index
    pub fn check_sums(&self, only_public: bool, required: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        self.only_public.store(only_public, Relaxed);
        self.require_signatures.store(required, Relaxed);
        self.check_sums.store(true, Relaxed);
    }

    /// the dists that stopped because their dependencies failed, not their own build
    pub fn bailed(&self) -> BTreeMap<String, Vec<String>> {
        self.bailed.lock().unwrap().clone()
    }

    /// the dists that need a newer perl than the one in use: name => their requirement on perl
    pub fn perl_needed(&self) -> BTreeMap<String, String> {
        self.perl_needed.lock().unwrap().clone()
    }

    /// the modules no source could be asked about, with the network errors
    pub fn unreachable(&self) -> BTreeMap<String, Vec<String>> {
        self.unreachable.lock().unwrap().clone()
    }

    /// the modules whose archive couldn't be downloaded, or repository cloned, and why
    pub fn fetch_failures(&self) -> BTreeMap<String, String> {
        self.fetch_failed.lock().unwrap().clone()
    }

    /// the releases that failed, unbuilt, for needing a newer perl than the cpanfile's
    /// requires 'perl': distvname => (the module, its version there, the perl its META needs)
    pub(crate) fn perl_too_new(&self) -> BTreeMap<String, crate::resolve::TooNew> {
        self.picker.perl_too_new()
    }

    /// Distributions built (not reused) in this run
    pub fn built_count(&self) -> usize {
        self.built_dists.load(Ordering::SeqCst)
    }

    /// The project cpanfile's per-module options (dist/url/mirror) for every dependency.
    pub fn set_cpanfile_options(&self, cf: CpanFile) {
        let _ = self.picker.cpanfile.set(cf);
    }

    /// Artifacts built or used in this run.
    pub fn artifacts(&self) -> Vec<PathBuf> {
        self.artifacts.lock().unwrap().clone()
    }

    pub fn perl(&self) -> &Perl {
        &self.perl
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_args() {
        assert_eq!(parse_module_args("Plack@1.2"), ("Plack".into(), Some("== 1.2".into())));
        assert_eq!(parse_module_args("DBI~> 1.0, <= 2.0"), ("DBI".into(), Some("> 1.0, <= 2.0".into())));
        assert_eq!(parse_module_args("Foo"), ("Foo".into(), None));
        assert_eq!(parse_module_args("git://x/y.git@abc").1, None);
    }
}
