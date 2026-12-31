//! A project's operations: what `caravan install`, `add`, `update`, `list`, `tree`, `package`
//! and the rest do. A port of Carmel (CPAN Artifact Repository Manager) at its core.
//!
//! Distributions are built into the artifact repository and never installed; a project's
//! cpanfile + cpanfile.snapshot select artifacts, `.caravan/env.json` records them, and `exec`
//! puts their blib directories into @INC at runtime.
//!
//! [`App`] holds a command's state, and each module below adds the operations of one job to
//! it. [`command`] reads the commands' arguments; [`main_cli`] runs them, words their errors
//! and maps their exit codes.

use crate::context::Ctx;
use crate::cpanfile::CpanFile;
use crate::dirs::{cache_dir, caravan_home};
use crate::http::Http;
use crate::perl::Perl;
use crate::requirements::{Requirement, Requirements};
use crate::resolve::{check_one_release_each, same_pause_path, show_req, split_distvname, too_new_for_perl, Constraint, Pin, TooNew, ResolvedGraph, Resolver};
use crate::snapshot::{Snapshot, SnapshotDist};
use crate::store::{Artifact, Repository};
use crate::version::Version;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

mod build;
mod command;
mod core;
mod diff;
mod edit;
mod exec;
mod explain;
mod features;
mod git;
mod info;
mod install;
mod integrity;
mod main_cli;
mod outdated;
mod package;
mod pins;
mod publish;
mod rollout;
mod test_deps;
mod tree;
mod update;

pub(crate) use command::{local_main_module, parse_add, parse_diff, parse_prune, parse_remove, parse_test_deps, parse_update, take_level, InfoArgs, ParseArgs, ProjectCommand};
pub(crate) use exec::{other_perl, other_perl_given, runtime_lib};
pub(crate) use features::{optional_advice, recorded_features, FeatureChoice};
pub(crate) use main_cli::{check_new_project, run, run_at};

use build::*;
use command::*;
use diff::*;
use exec::*;
use explain::*;
use git::*;
use integrity::*;
use outdated::*;
use pins::*;
use publish::*;
use rollout::*;

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// `caravan install`'s build options, for a project install
#[derive(Clone, Default)]
pub struct ProjectOpts {
    pub jobs: Option<usize>,
    /// Some(true/false): --show-logs / --no-show-logs
    pub show_logs: Option<bool>,
    /// the cpanfile features installed. The snapshot pins every feature; these say which go
    /// on @INC, as uv sync --extra does (`selected_features`)
    pub features: FeatureChoice,
    /// caravan install --local --with-test / --with-develop: also copy the test or develop
    /// requirements into local/, which otherwise gets the runtime ones only (`deploy_set`)
    pub with_test: bool,
    pub with_develop: bool,
    /// --pure-perl / --no-pure-perl; None: what the last install chose on the command line
    /// (unless `choose_pure_perl`), else the shell, CARAVAN_PURE_PERL or caravan.toml (`Ctx::pure_perl`)
    pub pure_perl: Option<bool>,
    /// a plain `caravan install`: the pure-Perl choice follows the shell, CARAVAN_PURE_PERL and
    /// caravan.toml again, not the last install's --pure-perl (as with its features)
    pub choose_pure_perl: bool,
}

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// A dist a rollout copied, and the files it wrote (relative to the lib)
type RolledOutDist = (String, Vec<PathBuf>);

struct App {
    /// install --frozen: everything must come from cpanfile.snapshot
    frozen: std::cell::Cell<bool>,
    /// `install`: a requirement new to the snapshot resolves to CPAN's latest (Carmel #65);
    /// `update` pins and reuses builds
    prefer_latest: std::cell::Cell<bool>,
    /// the logs of the last build that failed
    build_failure: std::cell::RefCell<Option<BuildFailure>>,
    /// the main CLI's "Copied N dists into local/", said after the install's summary
    copied: std::cell::RefCell<Option<(PathBuf, Vec<RolledOutDist>)>>,
    /// the last build's dists that stopped because a dependency failed (Engine::bailed)
    bailed: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules whose archive or repository couldn't be fetched, and why;
    /// and those no source could be asked about, with the network errors
    fetch_failed: std::cell::RefCell<BTreeMap<String, String>>,
    unreachable: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules no release of which, in the range asked, runs on the
    /// cpanfile's requires 'perl': module => (range, the lowest perl one needs)
    perl_too_new: std::cell::RefCell<BTreeMap<String, TooNew>>,
    /// the builds the last walk took that need a newer perl than the cpanfile's, by name:
    /// listed with the engine's (`perl_too_new`) when the run stops
    walk_too_new: std::cell::RefCell<BTreeMap<String, TooNew>>,
    /// dists that weren't built because they need a newer perl than the one in use: name =>
    /// their requirement on perl
    perl_needed: std::cell::RefCell<BTreeMap<String, String>>,
    /// the Picker asked what's latest (`App::lookups`), and the mirrors' indexes it shares
    /// with each resolve's Picker
    lookups: OnceLock<std::sync::Arc<crate::resolve::Picker>>,
    indexes: crate::resolve::picker::Indexes,
    /// the main CLI's package indexes (`index_set`), worked out once
    index_set: OnceLock<std::result::Result<Option<crate::indexes::IndexSet>, String>>,
    /// the working snapshot's archives whose dist has a package pinned to an index: that
    /// index (`archive_mirrors_for`), read once
    archive_pins: OnceLock<HashMap<String, String>>,
    /// `caravan update`: a package of a pinned module's release, required so the release
    /// moves on (the pinned module has no version), and pinned to the same index for the run
    update_pins: std::cell::RefCell<BTreeMap<String, crate::indexes::Index>>,
    /// `caravan prune`: the snapshot keeps none of what other machines recorded, only what this
    /// run resolved, the pins left to core and the cpanfile's other-OS requirements
    prune: std::cell::Cell<bool>,
    /// caravan add and caravan remove, with lock-test-deps: the modules the cpanfile required on
    /// any OS before the command's edit, for what they reached in the old snapshot
    /// (`keep_test_orphans`)
    cpanfile_before: std::cell::RefCell<Vec<String>>,
    /// What the cpanfile requires on each OS (`requirements_by_os`), evaluated once for
    /// the passes that keep another OS's pins
    by_os: std::cell::OnceCell<Vec<OsRequirements>>,
    /// caravan test-deps --frozen: the test requirements are walked though the run is frozen,
    /// and what the snapshot pins for them is built
    frozen_tests: std::cell::Cell<bool>,
    /// lock-test-deps: module -> the dists whose tests ask for it, in the last walk
    test_asked: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// `caravan test-deps`: the project's snapshot, whose versions the test requirements it
    /// resolves for the run must keep (as `Ctx::locked` holds `caravan run --with`)
    test_lock: OnceLock<crate::context::Locked>,
    /// this perl's own core modules (`running_core`)
    running_core: OnceLock<HashMap<String, String>>,
    /// the snapshot's dists the last walk left to this perl's core (`Resolver::on_core`)
    on_core: std::cell::RefCell<BTreeSet<String>>,
    /// the builds the last install put on @INC (`runtime_set`), for `note_optional`
    on_inc: std::cell::RefCell<Vec<PathBuf>>,
    /// caravan update NAME...: the modules it re-picks, whose pins aren't left to core while it
    /// resolves, so it takes the release the floor perl would; the install then leaves the
    /// new pin to core if core is newer (`core_regraph`). Only the ones whose lookup asks for
    /// another release than the pinned one: an unchanged pin stays with core.
    repick: std::cell::RefCell<Option<Vec<String>>>,
    /// of `repick`, the pinned modules named without a version: the walk takes a release for
    /// them though core satisfies the update's new minimum (`Resolver::repin`), so the pin
    /// moves forward instead of going to core
    repin: std::cell::RefCell<HashSet<String>>,
    perl: OnceLock<Perl>,
    repo: std::cell::RefCell<Option<std::rc::Rc<Repository>>>,
    core: OnceLock<HashMap<String, String>>,
    /// the cpanfile, parsed once per run
    cpanfile: OnceLock<std::result::Result<CpanFile, String>>,
    http: Http,
    /// the project, and how it installs
    ctx: Ctx,
    /// when the command started, and how many dists it built: the summary's
    started: std::time::Instant,
    built: std::rc::Rc<std::cell::Cell<usize>>,
    /// the commit each cpanfile git source builds, shared with the Pickers: the
    /// snapshot's, a full commit ID the ref is, what `git ls-remote` said the ref names
    /// (`resolve_git_pins`), or what a clone found
    git_revs: crate::resolve::picker::GitRevs,
    /// `caravan update`: which git sources ask their repository again rather than keep the
    /// snapshot's commit
    git_refresh: std::cell::RefCell<GitRefresh>,
    /// the git sources whose repository was asked this run (`git_key`)
    git_asked: std::cell::RefCell<HashSet<String>>,
    /// the snapshot's dists with no PAUSE path, read once (`snapshot_git`)
    snapshot_git: OnceLock<Vec<SnapshotDist>>,
}

impl App {
    /// Another App for the same command: its project, its clock and its count of builds
    fn again(&self) -> App {
        App { started: self.started, built: self.built.clone(), ..App::new(self.ctx.clone()) }
    }

    fn new(ctx: Ctx) -> App {
        // a project's downloads retry as its caravan.toml says
        let http = Http::with_retries(ctx.settings.retries());
        App { ctx, started: std::time::Instant::now(), built: Default::default(), frozen: Default::default(), prefer_latest: Default::default(), build_failure: Default::default(), copied: Default::default(), bailed: Default::default(), fetch_failed: Default::default(), unreachable: Default::default(), perl_too_new: Default::default(), walk_too_new: Default::default(), perl_needed: Default::default(), lookups: OnceLock::new(), indexes: Default::default(), index_set: OnceLock::new(), archive_pins: OnceLock::new(), update_pins: Default::default(), prune: Default::default(), frozen_tests: Default::default(), cpanfile_before: Default::default(), by_os: Default::default(), test_asked: Default::default(), test_lock: OnceLock::new(), perl: OnceLock::new(), repo: Default::default(), core: OnceLock::new(), running_core: OnceLock::new(), on_core: Default::default(), on_inc: Default::default(), repick: Default::default(), repin: Default::default(), cpanfile: OnceLock::new(), http, git_revs: Default::default(), git_refresh: Default::default(), git_asked: Default::default(), snapshot_git: OnceLock::new() }
    }

    fn perl(&self) -> &Perl {
        self.perl.get_or_init(|| match Perl::find_in(None, Some(&self.ctx)) {
            Ok(p) => p,
            Err(e) => {
                crate::errors::print_error(format!("{e:#}"));
                std::process::exit(1);
            }
        })
    }

    fn perl_arch(&self) -> String {
        format!("{}-{}", self.perl().cfg("version"), self.perl().archname)
    }

    /// <CARAVAN_HOME>/builds/<perl version>-<archname>, with `-pp` for pure-Perl builds: an XS
    /// dist's pure-Perl build and its compiled one never stand in for each other
    fn builds_dir(&self) -> PathBuf {
        let pp = if self.ctx.pure_perl().on { "-pp" } else { "" };
        caravan_home().join("builds").join(format!("{}{pp}", self.perl_arch()))
    }

    fn repo(&self) -> std::rc::Rc<Repository> {
        let mut r = self.repo.borrow_mut();
        if r.is_none() {
            crate::trace::mark(|| "loading the artifact repository".into());
            *r = Some(std::rc::Rc::new(Repository::load(&self.builds_dir(), &self.ctx.settings)));
            crate::trace::mark(|| "artifact repository loaded".into());
        }
        r.as_ref().unwrap().clone()
    }

    fn reload_repo(&self) {
        *self.repo.borrow_mut() = None;
    }

    fn cpanfile_path(&self) -> PathBuf {
        self.ctx.project().cpanfile
    }

    fn cpanfile(&self) -> Result<CpanFile> {
        self.cpanfile
            .get_or_init(|| {
                let path = self.cpanfile_path();
                if !path.exists() {
                    return Err("Can't locate 'cpanfile' to load module list.\n".into());
                }
                if !path.is_file() {
                    return Err(format!("{}: {}\n", path.display(), crate::cpanfile::NOT_A_FILE));
                }
                let mut cf = CpanFile::load(&path, Some(&self.perl().path)).map_err(|e| e.to_string())?;
                // a relative file: mirror is relative to the cpanfile's real path (Carmel #91)
                cf.absolute_mirrors(&path).map_err(|e| e.to_string())?;
                Ok(cf)
            })
            .clone()
            .map_err(|e| anyhow!(e))
    }

    /// The project whose `vendor/prefs` its builds follow: the cpanfile's directory, found
    /// as the cpanfile is (walking up from a subdirectory, as Carton and Carmel do)
    fn prefs_root(&self) -> Option<PathBuf> {
        if let Some(r) = &self.ctx.prefs_root {
            return Some(r.clone());
        }
        let p = std::path::absolute(self.cpanfile_path()).unwrap_or_else(|_| self.cpanfile_path());
        p.parent().map(Path::to_path_buf)
    }

    fn snapshot_path(&self) -> PathBuf {
        let p = std::path::absolute(self.cpanfile_path()).unwrap_or_else(|_| self.cpanfile_path());
        PathBuf::from(format!("{}.snapshot", p.display()))
    }

    /// cpanfile.snapshot, or FILE.snapshot for another cpanfile
    pub(super) fn snapshot_name(&self) -> String {
        self.snapshot_path().file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn snapshot(&self) -> Result<Option<Snapshot>> {
        let p = self.snapshot_path();
        if p.exists() {
            Ok(Some(Snapshot::load(&p).map_err(|e| {
                let name = crate::paths::file_name(&p);
                anyhow!("{}: {e}\nResolve any merge conflict in it, or restore it from Git (git checkout -- {name}). Without it, caravan install picks every version again.\n", p.display())
            })?))
        } else {
            Ok(None)
        }
    }

    /// cpanfile requires for runtime, test and develop, merged, with every feature's: the
    /// snapshot pins all of them.
    fn requirements(&self) -> Result<Requirements> {
        self.requirements_without(&[], &[])
    }

    /// `requirements`, leaving out the given phases and features. Kept apart, so a cpanfile
    /// `feature 'test'` is not the test phase.
    fn requirements_without(&self, phases: &[&str], features: &[String]) -> Result<Requirements> {
        let cf = self.cpanfile()?;
        let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).filter(|n| !features.contains(n)).collect();
        let prereqs = cf.prereqs_with(&feats)?;
        // the build phase is left to the dists' own builds
        let phases: Vec<&str> = ["runtime", "test", "develop"].into_iter().filter(|p| !phases.contains(p)).collect();
        prereqs.merged_requirements(&phases, "requires", Some("the cpanfile")).map_err(|e| anyhow!("{e}\n"))
    }

    fn resolver<'a>(&'a self, repo: &'a Repository, snapshot: Option<&'a Snapshot>) -> Resolver<'a> {
        // cpanfile `dist`, `url` and `git` options pin a module to builds from there, whatever
        // else satisfies it
        let pins = self
            .cpanfile()
            .ok()
            .map(|cf| {
                cf.options
                    .iter()
                    .filter_map(|(m, o)| {
                        let pin = if let Some(g) = &o.git {
                            Pin::Git(g.clone(), o.git_ref.clone(), self.git_rev_known(m, g, o.git_ref.as_deref()))
                        } else if let Some(u) = &o.url {
                            Pin::Url(crate::engine::local_url(u))
                        } else {
                            Pin::dist(o.dist.as_ref()?)
                        };
                        Some((m.clone(), pin))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let build_opts = self.cpanfile().ok().map(|cf| cf.options.iter().filter(|(_, o)| o.build_key().is_some()).map(|(m, o)| (m.clone(), o.clone())).collect()).unwrap_or_default();
        let prefs = crate::distroprefs::for_project(self.prefs_root().as_deref(), Some(self.ctx.distroprefs()), &self.ctx.settings);
        Resolver { repo, snapshot, core: self.core(), perl: self.perl(), prefs, latest: false, pins, build_opts, frozen: self.frozen.get(), picked: None, deferred: HashSet::new(), unbuilt_pins: Default::default(), constraints: vec![], picker: crate::resolve::Picker::builds(), graph: Default::default(), root_why: self.ctx.locked.as_ref().map(|l| l.extras.iter().map(|m| (m.clone(), "--with".to_string())).collect()).unwrap_or_default(), held: self.locked().map(|l| &l.held), keep_pins: self.core_floor().is_none(), subst: snapshot.map(|s| self.repickable(self.core_substitutes(s), s)).unwrap_or_default().into(), on_core: Default::default(), repin: self.repin.borrow().clone(), test_edges: false, own_roots: None, test_asked: Default::default(), test_from: Default::default() }
    }

    /// What to do about `package`'s artifact: the lock at `lock` is what to check
    fn reinstall_hint(&self, lock: &Path) -> String {
        format!("if {} changed by mistake, restore it from version control", lock.display())
    }

    /// Resolve the cpanfile against the artifact repository. A missing artifact is an error (you need to
    /// run install first).
    fn graph(&self) -> Result<ResolvedGraph> {
        let repo = self.repo();
        let snapshot = self.snapshot()?;
        if let Some(s) = &snapshot {
            repo.preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        let mut root = self.requirements()?;
        let mut missing_err = None;
        let resolver = self.resolver(&repo, snapshot.as_ref());
        resolver.resolve(&mut root, &mut |_, _| {}, &mut |m, v, _| {
            if missing_err.is_none() {
                let hint = crate::module_name::source_as_name_hint(m).unwrap_or_default();
                missing_err = Some(format!("Can't find an artifact for {m} => {v}\nYou need to run `caravan install` first to get the modules installed and artifacts built.\n{hint}"));
            }
        })?;
        if let Some(e) = missing_err {
            bail!(e);
        }
        *self.on_core.borrow_mut() = resolver.on_core.take();
        let rec = resolver.graph.into_inner();
        Ok(ResolvedGraph { repo: repo.clone(), rec })
    }

    /// The runtime closure of the cpanfile's requirements in the resolved graph: what goes on
    /// @INC and into local/ (`ResolvedGraph::runtime_closure`), in the resolver's order.
    fn runtime_set(&self, g: &ResolvedGraph) -> Result<Vec<PathBuf>> {
        // the features caravan install didn't choose stay in the artifact repository and the snapshot
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        let reqs = self.requirements_without(&[], &left_out)?;
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    /// caravan install --local: what goes into local/. The runtime requirements of the selected
    /// features and their runtime closure; the test and develop requirements only with
    /// --with-test and --with-develop (`carmel rollout` copies all three: `runtime_set`). The install still builds every
    /// phase, and @INC (`runtime_set`) still has them for caravan exec.
    fn deploy_set(&self, g: &ResolvedGraph) -> Result<Vec<PathBuf>> {
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        let o = &self.ctx.opts;
        let phases: Vec<&str> = [("test", o.with_test), ("develop", o.with_develop)].into_iter().filter(|(_, with)| !with).map(|(p, _)| p).collect();
        let reqs = self.requirements_without(&phases, &left_out)?;
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    /// The snapshot whose versions the run keeps: the project's, for the environment `caravan
    /// run --with` adds to it, and for the test requirements `caravan test-deps` resolves
    fn locked(&self) -> Option<&crate::context::Locked> {
        self.ctx.locked.as_deref().or_else(|| self.test_lock.get())
    }

    /// Whether this run resolves the dependencies' test requirements and pins them:
    /// lock-test-deps, unless --frozen, which installs what the project needs to run
    fn test_edges(&self) -> bool {
        self.ctx.lock_test_deps() && (!self.frozen.get() || self.frozen_tests.get())
    }

    /// lock-test-deps on `resolver`: the dependencies' test requirements are walked, from
    /// the cpanfile's own requirements
    fn walk_test_edges(&self, resolver: &mut Resolver) -> Result<()> {
        resolver.test_edges = true;
        resolver.own_roots = Some(self.requirements()?.map.into_keys().collect());
        Ok(())
    }

    /// A recipe file (distroprefs) that doesn't parse is an error
    fn check_prefs(&self) -> Result<()> {
        crate::distroprefs::for_project(self.prefs_root().as_deref(), Some(self.ctx.distroprefs()), &self.ctx.settings).check().map_err(|e| anyhow!("{e}\n"))
    }

}

fn strip_pause_prefix(p: &str) -> String {
    let b = p.as_bytes();
    if b.len() > 5 && b[0].is_ascii_uppercase() && b[1] == b'/' && b[2].is_ascii_uppercase() && b[3].is_ascii_uppercase() && b[4] == b'/' {
        p[5..].to_string()
    } else {
        p.to_string()
    }
}

/// `path` relative to `base`, as "./x" or "../x" (git's <rev>:<path> resolves those against cwd).
fn relative_to(path: &Path, base: &Path) -> String {
    let r = crate::store::relative_path(base, path).to_string_lossy().into_owned();
    match r.as_str() {
        "" => ".".into(),
        r if r.starts_with("..") => r.to_string(),
        r => format!("./{r}"),
    }
}

fn parse_snapshot_bytes(b: &[u8]) -> Result<Snapshot> {
    crate::snapshot::parse(&String::from_utf8_lossy(b))
}

/// Where a project keeps what `caravan exec` needs (`env.json`)
pub(crate) const PROJECT_STATE_DIR: &str = ".caravan";

/// `caravan debug find-build MODULE REQ`: the artifact repository path of the best matching artifact.
pub fn find_build(module: &str, req: &str) -> Option<PathBuf> {
    // no project, no caravan.toml
    let app = App::new(Ctx::default());

    let repo = app.repo();
    repo.find(module, req).map(|a| a.path.clone())
}
