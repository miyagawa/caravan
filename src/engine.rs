//! The builder: what cpanm's (Menlo::CLI::Compat) install logic does for one distribution, with its
//! dependencies built in parallel. Nothing is installed here: a build is published to the artifact
//! repository, and the caller installs from there.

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
use sched::{Build, Cont, DepReq, DepWait, Next, ReqState, Work};
use workdir::*;
pub(crate) use checks::{meta_perl, perl_too_new, satisfy_version};
pub(crate) use fetch::{mirror_archive, set_vendor_archives, url_archive_is};
pub(crate) use git::git_ls_remote;
pub(crate) use workdir::new_run_dir;

type TaskId = usize;

thread_local! {
    static CUR_TASK: std::cell::Cell<Option<TaskId>> = const { std::cell::Cell::new(None) };
    static URGENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FETCH_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static FETCH_REFUSED: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Leads a fetch error that is a refusal, not a failed download
pub const REFUSED: &str = "refused: ";

fn fetch_failed(e: String) {
    FETCH_ERROR.with(|f| *f.borrow_mut() = Some(crate::log::redact_uri(&e)));
}

fn refused(why: &str) {
    FETCH_REFUSED.with(|f| *f.borrow_mut() = Some(crate::log::redact_uri(why)));
}

fn take_refusal() -> Option<String> {
    FETCH_REFUSED.with(|f| f.borrow_mut().take())
}

fn take_fetch_error() -> Option<String> {
    FETCH_ERROR.with(|f| f.borrow_mut().take())
}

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

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub spec: String,
    pub version: Option<String>,
    pub source: Option<crate::target::Source>,
}

impl Target {
    pub fn typed(spelled: &str, t: crate::target::Target) -> Target {
        match t {
            crate::target::Target::Module { name, version } => Target { spec: name, version, source: None },
            crate::target::Target::Source(s) => Target { spec: spelled.to_string(), version: None, source: Some(s) },
            crate::target::Target::Named { name, source } => Target { spec: name, version: None, source: Some(source) },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DepOutcome {
    /// already there (core, installed, up to date), or nothing to build (a dry run's plan)
    Satisfied,
    Artifact(PathBuf),
    Failed,
}

impl DepOutcome {
    pub fn ok(&self) -> bool {
        !matches!(self, DepOutcome::Failed)
    }
}

pub struct BuildReport {
    pub roots: Vec<(String, DepOutcome)>,
}

impl BuildReport {
    pub fn ok(&self) -> bool {
        self.roots.iter().all(|(_, o)| o.ok())
    }
}

#[derive(Clone, Default)]
pub struct Failures {
    pub bailed: BTreeMap<String, Vec<String>>,
    pub perl_needed: BTreeMap<String, String>,
    /// modules no source could be asked about: module => the network errors
    pub unreachable: BTreeMap<String, Vec<String>>,
    pub fetch_failed: BTreeMap<String, String>,
    /// distvname => (the module, its version there, the perl its META needs)
    pub(crate) perl_too_new: BTreeMap<String, crate::resolve::TooNew>,
}

#[derive(Default)]
pub struct ArchiveChecks {
    /// pathname => sha256, from cpanfile.snapshot.sha256
    pub locked: HashMap<String, String>,
    /// refuse an archive `locked` doesn't list before anything in it runs
    pub require_hashes: bool,
    /// check an archive `locked` doesn't list against its author's CHECKSUMS before anything in it runs
    pub sums: bool,
    pub only_public: bool,
    /// PAUSE's signature must say the CHECKSUMS are right, for builds in the artifact repository too
    pub signatures: bool,
    pub cached_builds: bool,
}

impl ArchiveChecks {
    fn locked(&self, pathname: &str) -> Option<&String> {
        self.locked.get(&crate::dist::expand_pause_path(pathname))
    }
}

#[derive(Default)]
struct State {
    next_id: TaskId,
    modules: HashMap<String, TaskId>,
    dists: HashMap<String, TaskId>,
    done: HashMap<TaskId, DepOutcome>,
    waits: HashMap<TaskId, HashSet<TaskId>>,
    work: crate::resolve::Worklist,
    builds: HashMap<TaskId, BuildNode>,
    /// this run's step times so far, ms: (sum, count) for configure, pure-Perl build, C build
    step_ms: [(u64, u64); 3],
}

impl State {
    fn new_task(&mut self) -> TaskId {
        self.next_id += 1;
        self.next_id
    }

    /// Whether `target` is reached from `from` along the waits: waiting the other way would close a cycle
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

type GitKey = (String, Option<String>, Option<String>);

type GitClone = Arc<OnceLock<Result<Dist, String>>>;

pub struct Engine {
    /// module -> this perl's core version, for the snapshot pins core is used in place of. It satisfies
    /// a dependency, though the floor's core list has it older.
    core_substitutes: HashMap<String, String>,
    cc_ok: std::sync::Arc<OnceLock<Option<PathBuf>>>,
    cc_quiet: OnceLock<bool>,
    pub opts: Options,
    pub perl: Perl,
    checker: ModuleChecker,
    picker: Arc<Picker>,
    http: Http,
    pub log: Arc<Logger>,
    pub base: PathBuf,
    log_dir: PathBuf,
    dist_logs: Mutex<(HashMap<String, crate::log::DistLogFile>, HashSet<String>)>,
    cache_dir: PathBuf,
    search_inc: Vec<String>,
    perl_lib_dirs: Vec<String>,
    env: Vec<(String, String)>,
    staging_arch: PathBuf,
    repo: PathBuf,
    make: String,
    gnu_makes: Mutex<HashMap<[Option<PathBuf>; 3], Option<&'static str>>>,
    make_perl_config: OnceLock<std::sync::Arc<HashMap<String, String>>>,
    state: Mutex<State>,
    cv: Condvar,
    sched: sched::Sched,
    /// tasks some dist needs before it can configure, and so everything they need
    urgent: Mutex<HashSet<TaskId>>,
    scan: Mutex<plan::Scan>,
    checks: ArchiveChecks,
    /// the builds `passes_lock` turned down, by directory, with their stamp then
    rejected: Mutex<HashMap<PathBuf, String>>,
    task_parents: Mutex<HashMap<TaskId, TaskId>>,
    git_clones: Mutex<HashMap<GitKey, GitClone>>,
    fetch_sem: Arc<Semaphore>,
    /// unpacks at once: ~130 cached tarballs unpacking together contend for the file
    /// system, and the one a build is waiting on comes out last
    unpack_sem: Semaphore,
    ahead: lookahead::AheadQueue,
    ahead_seen: Mutex<HashSet<String>>,
    /// work_name (AUTHOR/Foo-1.0.tar.gz) -> its lookahead fetch
    ahead_cells: Mutex<HashMap<String, lookahead::AheadCell>>,
    built_dists: AtomicUsize,
    long_builds: AtomicUsize,
    failures: Mutex<Failures>,
    named: Mutex<NamedSources>,
    artifacts: Mutex<Vec<PathBuf>>,
    /// artifact -> the artifacts it needs at build/run time, itself first
    closures: Mutex<HashMap<PathBuf, Vec<PathBuf>>>,
    arch_files: Mutex<HashMap<PathBuf, bool>>,
    edges: Mutex<HashMap<PathBuf, Vec<crate::resolve::Resolved>>>,
    cpanfile_requirements: Mutex<Option<Requirements>>,
}

pub struct Paths {
    pub home: PathBuf,
    pub cache_dir: PathBuf,
    pub perl: Perl,
    /// what the builds are configured for (INSTALL_BASE); nothing is installed into it
    pub staging: PathBuf,
}

thread_local! {
    /// `run_build` runs its steps on the thread that called it, so a flag per thread is enough
    static IN_LONG_BUILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn panic_message(p: &(dyn std::any::Any + Send)) -> &str {
    p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str())).unwrap_or("no message")
}

fn path_sep() -> &'static str {
    crate::platform::PATH_SEP
}

fn staging_base(staging: &Path) -> String {
    let base = crate::options::expand_tilde(&staging.to_string_lossy());
    std::path::absolute(&base).map(|p| p.to_string_lossy().into_owned()).unwrap_or(base)
}

/// perl splits PERL5LIB on ':', so a library whose path has one would be two wrong directories to
/// every build step (cpanminus #498)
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

    pub(crate) fn with_picker(mut opts: Options, paths: Paths, picker: Option<Arc<Picker>>) -> Result<Engine> {
        lib_paths_fit(&opts, &paths)?;
        let perl = paths.perl;
        // caravan sets PERL_MM_OPT/PERL_MB_OPT itself, so a pure-Perl request in the user's becomes --pp.
        // A caller that names the artifact repository has chosen pure-Perl or not with it.
        let repo = match &opts.artifact_repo {
            Some(r) => r.clone(),
            None => {
                if crate::context::shell_pure_perl().is_some() {
                    opts.pure_perl = true;
                }
                // pure-Perl builds of XS dists differ from the default ones: a repository of their own
                let pp = if opts.pure_perl { "-pp" } else { "" };
                let r = paths.home.join("builds").join(format!("{}-{}{pp}", perl.cfg("version"), perl.archname));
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
        // the cooldown's MetaCPAN requests go by the process-wide mode, which this makes at least as strict
        let sources = match &opts.indexes {
            Some(set) => crate::sources::Sources::for_indexes(set),
            None => crate::sources::Sources::for_mirrors(if opts.mirror_only { crate::sources::Mode::MirrorOnly } else { crate::sources::Mode::Normal }, &mirrors.iter().map(String::as_str).collect::<Vec<_>>()),
        };
        crate::sources::restrict(&sources);

        // No link to the latest run: runs at once would race for it. Each failure names its log instead.
        let home = paths.home.clone();
        let now = crate::clock::now_secs();
        prune_work_dirs(&home.join("work"), 7);
        let base = new_work_dir(&home.join("work"), now)?;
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
            scan: Default::default(),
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
            failures: Default::default(),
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
        // caravan's own tests share one probe answer, though each has a cache of its own
        let cc_cache_dir = std::env::var_os("CARAVAN_TEST_CC_PROBE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| e.cache_dir.clone());
        e.start_cc_probe(&cc_cache_dir);
        Ok(e)
    }

    /// No credentials: URLs lose their userinfo, and secrets' values are left out (`log::env_for_log`).
    /// For cpanminus #495.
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

    fn setup_staging(&mut self, base: &str) {
        let mut perl_lib = vec![self.perl.cfg("archlibexp").to_string(), self.perl.cfg("privlibexp").to_string()];
        if self.opts.self_contained {
            perl_lib.insert(0, self.perl.cfg("vendorlibexp").to_string());
            perl_lib.insert(0, self.perl.cfg("vendorarch").to_string());
        }
        self.perl_lib_dirs = perl_lib.into_iter().filter(|s| !s.is_empty()).collect();

        let mut lib = format!("{base}/lib/perl5");
        // builds install nothing into the staging lib, so there's nothing of theirs to find in it
        let mut inc = vec![];
        // other installs (cpanm, cpm) put modules in the final lib that no build in the artifact
        // repository stands for, so it's read from disk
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

    /// An engine can be asked again: what it resolved, built or failed before stands
    pub fn build_targets(&self, targets: Vec<Target>) -> BuildReport {
        crate::trace::mark(|| "engine run".into());
        // the scope ends when every task is done, the ones nothing waits for too
        let report = std::thread::scope(|s| self.with_workers(s, || self.with_lookahead(s, || self.execute_roots(targets))));
        self.log.finish();
        report
    }

    fn execute_roots(&self, targets: Vec<Target>) -> BuildReport {
        for t in &targets {
            if let Some(s) = &t.source {
                self.picker.typed.lock().unwrap().insert(t.spec.clone(), s.clone());
            }
        }
        let targets: Vec<(String, Option<String>)> = targets.into_iter().map(|t| (t.spec, t.version)).collect();
        // every target's requirement is known before any lookup (Try::Tiny '< 0.30' in the cpanfile
        // bounds Plack's Try::Tiny too)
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

    pub fn graph(&self, report: &BuildReport) -> crate::resolve::GraphRec {
        let roots = report.roots.iter().filter_map(|(m, o)| match o {
            DepOutcome::Artifact(p) => Some(crate::resolve::Resolved { module: m.clone(), req: String::new(), phases: 0, to: Some(p.clone()) }),
            _ => None,
        });
        crate::resolve::GraphRec::from_builds(&self.artifacts(), &self.edges.lock().unwrap(), roots)
    }

    pub fn set_core_floor(&mut self, core: crate::perl::CoreList) {
        self.picker.set_core(core);
    }

    pub fn set_core_substitutes(&mut self, modules: HashMap<String, String>) {
        self.core_substitutes = modules;
    }

    /// Every requirement the project's walk merged, so each lookup sees them from the start, and the
    /// build it picked for each module, which is used while it fits what's wanted
    pub fn seed(&self, wanted: &Requirements, picks: HashMap<String, (PathBuf, String)>) {
        let mut st = self.state.lock().unwrap();
        for (m, r) in &wanted.map {
            st.work.want(m, Some(r));
        }
        self.picker.seed(picks);
    }

    pub fn set_local_index(&mut self, name: &str, index: PackagesIndex) {
        self.opts.mirror_index = Some(name.to_string());
        self.picker.set_local_index(name, index);
    }

    pub fn set_checks(&mut self, checks: ArchiveChecks) {
        self.checks = checks;
    }

    pub fn failures(&self) -> Failures {
        Failures { perl_too_new: self.picker.perl_too_new(), ..self.failures.lock().unwrap().clone() }
    }

    pub fn built_count(&self) -> usize {
        self.built_dists.load(Ordering::SeqCst)
    }

    pub fn set_cpanfile_options(&self, cf: CpanFile) {
        let _ = self.picker.cpanfile.set(cf);
    }

    pub fn artifacts(&self) -> Vec<PathBuf> {
        self.artifacts.lock().unwrap().clone()
    }

    pub fn perl(&self) -> &Perl {
        &self.perl
    }
}

/// A local url becomes its real path, so two urls naming one file (through a symlinked directory)
/// are one source, and pin the same artifact
pub(crate) fn source_url(url: &str) -> String {
    match crate::http::file_url_path(url).and_then(Result::ok) {
        Some(p) => std::fs::canonicalize(&p).unwrap_or(p).display().to_string(),
        None => url.to_string(),
    }
}

/// The author's directory, or where the archive is from (`source_owner`), keeps two archives of one
/// name apart. This also keys the lookahead fetch.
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
