//! A project's operations: what `caravan install`, `add`, `update`, `list`, `tree`, `package`
//! and the rest do. A port of Carmel (CPAN Artifact Repository Manager) at its core.
//!
//! Distributions are built into the artifact repository and never installed; a project's
//! cpanfile + cpanfile.snapshot select artifacts, `.caravan/env.json` records them, and `exec`
//! puts their blib directories into @INC at runtime.
//!
//! [`App`] holds a command's state. [`main_cli`] parses the command lines, words their errors and maps
//! their exit codes.

use crate::cpanfile::CpanFile;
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

mod diff;
mod exec;
mod explain;
mod info;
mod integrity;
mod main_cli;
mod outdated;
mod package;
mod rollout;
mod test_deps;

pub use main_cli::{check_add_args, run_from_main_cli, set_main_cli_verbosity};

use diff::*;
use exec::*;
use integrity::*;
use explain::*;
use outdated::*;
use rollout::*;
pub(crate) use exec::{other_perl, other_perl_given, runtime_lib};

/// An OS name (`$^O`), and the (module, requirement) pairs the cpanfile has there
type OsRequirements = (String, Vec<(String, String)>);

const DEFAULT_MIRROR: &str = "https://cpan.metacpan.org/";

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Add to `snap` the `candidates` (an older snapshot's dists it doesn't have) that `wants`
/// reach: one that provides a wanted module at a version that satisfies it, where `snap`
/// has none for the module, and then what that dist requires in turn. The walk over the old
/// snapshot's recorded edges that keeps its test and other-platform pins: this run's graph
/// has no node for them (nothing here was resolved to them). Returns the kept pathnames.
fn keep_reached(mut candidates: Vec<&SnapshotDist>, mut wants: Vec<(String, String)>, snap: &mut Snapshot) -> Vec<String> {
    let mut kept = vec![];
    loop {
        let before = candidates.len();
        candidates.retain(|d| {
            let wanted = wants.iter().any(|(m, r)| d.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)) && snap.find_module(m).is_none());
            if wanted {
                wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
                snap.add((*d).clone());
                kept.push(d.pathname.clone());
            }
            !wanted
        });
        if candidates.len() == before {
            break;
        }
    }
    kept
}

/// The old snapshot's dists that `snap` has no release of, by distribution name: those the
/// passes that keep old pins may add
fn old_candidates<'a>(old: &'a Snapshot, snap: &Snapshot) -> Vec<&'a SnapshotDist> {
    let have: HashSet<String> = snap.dists.iter().map(|n| crate::context::dist_name(&n.name)).collect();
    old.dists.iter().filter(|d| !have.contains(&crate::context::dist_name(&d.name))).collect()
}

/// After the old pins are kept: one release of each dist in the snapshot. The passes never add
/// another release of a dist it has, so two are a bug.
fn check_kept_one_release_each(snap: &Snapshot) -> Result<()> {
    let mut by_name: HashMap<String, &str> = HashMap::new();
    for d in &snap.dists {
        if let Some(other) = by_name.insert(crate::context::dist_name(&d.name), &d.name) {
            bail!("cpanfile.snapshot isn't written: it would pin two releases of {}, {other} and {}. This is a bug in caravan\n", crate::context::dist_name(&d.name), d.name);
        }
    }
    Ok(())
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

/// Which cpanfile features a main CLI command installs
#[derive(Clone, Default)]
pub enum FeatureChoice {
    /// caravan update, add, run...: what the last install chose, when it was chosen explicitly;
    /// otherwise what it inherited, as it reads now (`Default`)
    #[default]
    Keep,
    /// a plain caravan install: caravan.toml's `features`, else none
    Default,
    /// caravan install --feature NAME (repeated) / --no-features
    Explicit(Vec<String>),
    /// caravan install --all-features
    All,
}

/// Where a feature selection came from, as env.json's `features_from` records it: chosen on
/// the command line ("explicit"), or inherited ("CARAVAN_FEATURES", "caravan.toml", or "default":
/// none). An inherited one follows them when they change; an explicit one stays until the
/// next caravan install chooses again.
pub(crate) const FEATURES_EXPLICIT: &str = "explicit";

/// The features a project inherits (`Ctx::inherited_features`), each one the cpanfile's
fn default_features(ctx: &Ctx, names: &[String]) -> Result<(Vec<String>, &'static str, String)> {
    let (want, Some(at)) = ctx.inherited_features() else {
        return Ok((vec![], "default", "default".into()));
    };
    if let Some(bad) = want.iter().find(|w| !names.contains(w)) {
        bail!("{at}: the cpanfile has no feature '{bad}'{}\n", if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) });
    }
    Ok((want, if at == "CARAVAN_FEATURES" { "CARAVAN_FEATURES" } else { "caravan.toml" }, at))
}

/// The features env.json records and whether they were chosen explicitly; an env.json from
/// before `features_from` counts a selection as explicit, unless it's empty (the default)
pub(crate) fn recorded_features(env: &serde_json::Value) -> (Vec<String>, bool) {
    let list: Vec<String> = env["features"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let explicit = match env["features_from"].as_str() {
        Some(f) => f == FEATURES_EXPLICIT,
        None => !list.is_empty(),
    };
    (list, explicit)
}

/// caravan tree's lines: a dist per line, indented under the one that requires it, with the
/// phase of a requirement that isn't needed at run time (`[build]`, `[configure]`, `[test]`)
fn print_tree(g: &crate::resolve::ResolvedGraph, starts: &[usize]) {
    use crate::store::phase;
    for (i, depth, phases) in g.tree_lines(starts) {
        let a = g.artifact(i);
        let mark = if phases == 0 || phases & phase::RUNTIME != 0 {
            String::new()
        } else {
            let names: Vec<&str> = [(phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().filter(|(b, _)| phases & b != 0).map(|(_, n)| n).collect();
            format!(" [{}]", names.join(", "))
        };
        println!("{}{} ({}){mark}", " ".repeat(depth), a.package(), a.version_str());
    }
}

/// `caravan add`, `remove` or `update`'s error for an option it doesn't take, with the option
/// it most likely meant
fn unknown_option(cmd: &str, opt: &str) -> anyhow::Error {
    anyhow::Error::new(crate::help::unexpected(opt, &[cmd]))
}

/// A requirement as `caravan add` says it changed: `any` for none (0), `>= 1.0` for a bare
/// version, which means at least that one; a range as it is
fn requirement_shown(req: &str) -> String {
    let req = req.trim();
    if req.is_empty() || req == "0" {
        "any".into()
    } else if req.chars().next().is_some_and(|c| c.is_ascii_digit() || c == 'v') {
        format!(">= {req}")
    } else {
        req.to_string()
    }
}



/// `caravan add`'s arguments, read: the phase, and the requirements to write
pub(super) struct AddArgs {
    pub(super) phase: String,
    pub(super) specs: Vec<crate::cpanfile_edit::Spec>,
}

/// Read `caravan add`'s arguments (`cpanfile`: where relative SOURCE paths are written from).
/// Everything that can be wrong with them is found here, before anything is written.
fn parse_add(args: &[String], cpanfile: &Path) -> Result<AddArgs> {
    // the section, and the option that named it: two that disagree are an error
    let mut phase: Option<(String, String)> = None;
    let mut raw = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let named = match a.as_str() {
            "--test" => "test".to_string(),
            "--develop" | "--dev" => "develop".into(),
            "--build" => "build".into(),
            "--configure" => "configure".into(),
            "--phase" => it.next().ok_or_else(|| crate::errors::UsageError::missing_value("--phase <NAME>"))?.clone(),
            s if s.starts_with("--phase=") => s["--phase=".len()..].to_string(),
            s if s.starts_with('-') => return Err(unknown_option("add", s)),
            s => {
                raw.push(s.to_string());
                continue;
            }
        };
        match &phase {
            Some((p, by)) if *p != named => bail!("{by} and {a} name two sections: give one\n"),
            _ => phase = Some((named, a.split('=').next().unwrap_or(a).to_string())),
        }
    }
    let phase = phase.map(|(p, _)| p).unwrap_or_else(|| "runtime".into());
    if raw.is_empty() {
        return Err(crate::help::missing("<MODULE>...", &["add"]).into());
    }
    if !matches!(phase.as_str(), "runtime" | "test" | "develop" | "build" | "configure") {
        return Err(crate::errors::UsageError::invalid_value(&phase, "--phase <NAME>", "it's runtime, test, develop, build or configure").into());
    }
    let mut specs = vec![];
    for a in &raw {
        // what a local source given without a name most likely provides, for the error
        let hint = |s: &crate::target::Source| match s {
            crate::target::Source::File(p) | crate::target::Source::Dir(p) => local_main_module(p),
            _ => None,
        };
        let (target, source) = crate::target::parse_add(a, hint).map_err(|e| anyhow!("{e}\n"))?;
        let crate::target::Target::Module { name, version } = target else { unreachable!("caravan add's target is a module") };
        specs.push(match source {
            Some(source) => App::source_spec(cpanfile, name, source)?,
            None => crate::cpanfile_edit::Spec { module: name, version: version.filter(|v| !v.is_empty() && v != "0"), opts: vec![], keep_source: false },
        });
    }
    // one requirement per module: two would leave only the last
    for (i, s) in specs.iter().enumerate() {
        if specs[..i].iter().any(|o| o.module == s.module) {
            bail!("{} is given more than once: give one requirement for it, as in caravan add '{}>=1.0,<2'\n", s.module, s.module);
        }
    }
    Ok(AddArgs { phase, specs })
}

/// A local dist's main module, from its META (a directory, or an archive unpacked into a
/// temporary directory): the package named after the dist, if META's name is a dist name.
pub(crate) fn local_main_module(path: &Path) -> Option<String> {
    let meta = if path.is_dir() {
        crate::meta::Meta::load_first(path, &["META.json", "META.yml", "MYMETA.json"]).map(|(_, m)| m)
    } else {
        let tmp = std::env::temp_dir().join(format!("caravan-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).ok()?;
        let m = crate::unpack::unpack(path, &tmp, &crate::settings::Settings::env()).ok().and_then(|d| crate::meta::Meta::load_first(&d, &["META.json", "META.yml"]).map(|(_, m)| m));
        let _ = std::fs::remove_dir_all(&tmp);
        m
    }?;
    let m = meta.name.replace('-', "::");
    (crate::module_name::is_package(&m) && (meta.provides.is_empty() || meta.provides.contains_key(&m))).then_some(m)
}

/// `.caravan/Caravan/Setup.pm`: `perl -I.caravan -MCaravan::Setup script.pl`, or `use Caravan::Setup;`
/// with `-I.caravan`, gives a perl the project's modules as `caravan exec` does, with no caravan and no
/// JSON parser at run time: the artifact repository's directories first on @INC, site_perl taken off.
fn setup_pm_text(inc: &[String], hide: &[&str], version: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let list = |v: &mut dyn Iterator<Item = &str>| v.map(|s| format!("    {},\n", q(s))).collect::<String>();
    // $] for the perl it was built with: 5.34.1 -> 5.034001
    let numeric = {
        let p: Vec<u32> = version.split('.').filter_map(|x| x.parse().ok()).collect();
        match p.as_slice() {
            [a, b, c, ..] => format!("{a}.{b:03}{c:03}"),
            _ => String::new(),
        }
    };
    let check = if numeric.is_empty() {
        String::new()
    } else {
        format!(
            "warn \"! This project was installed for perl {version}, but this is perl \", sprintf('%vd', $^V), \" ($^X); run `caravan install` to build its modules for this perl.\\n\"\n    if $] != {numeric};\n"
        )
    };
    format!(
        "package Caravan::Setup;\n\
# Written by `caravan install`. `perl -I.caravan -MCaravan::Setup script.pl` (or `use Caravan::Setup;` with\n\
# -I.caravan) gives this perl the project's modules as `caravan exec` does: the artifacts' directories\n\
# first on @INC, and site_perl, where global installs live, taken off. The project's scripts\n\
# (PATH) are still `caravan exec`'s job. Machine-specific: .caravan/ isn't committed.\n\
use strict;\n\
my @inc = (\n{}\
);\n\
my %hide = map {{ $_ => 1 }} (\n{}\
);\n\
my %seen;\n\
@INC = grep {{ ref || (!$hide{{$_}} && !$seen{{$_}}++) }} @inc, @INC;\n\
{check}\
1;\n",
        list(&mut inc.iter().map(|s| s.as_str())),
        list(&mut hide.iter().copied()),
    )
}

/// What an install writes into the project, staged until nothing else can fail:
/// a failed install leaves cpanfile.snapshot, its .sha256 and env.json as they were, and
/// `publish` writes every file before it renames any. The order is the rename order:
/// cpanfile.snapshot.sha256, cpanfile.snapshot, then Caravan/Setup.pm and env.json, which
/// records the snapshot's hash. A publish cut short between two renames shows: a .sha256
/// that hashes an archive the snapshot doesn't list, or an env.json whose snapshot hash
/// isn't the snapshot's (`caravan run` installs again).
#[derive(Default)]
struct Publication {
    files: Vec<(PathBuf, Vec<u8>)>,
    /// the files written through a symbolic link: the snapshot, which a project may keep in
    /// a shared directory
    through_links: Vec<PathBuf>,
}

impl Publication {
    fn add(&mut self, path: PathBuf, bytes: impl Into<Vec<u8>>) {
        self.files.retain(|(p, _)| *p != path);
        self.files.push((path, bytes.into()));
    }

    fn get(&self, path: &Path) -> Option<&[u8]> {
        self.files.iter().find(|(p, _)| p == path).map(|(_, b)| b.as_slice())
    }

    fn publish(&self) -> Result<()> {
        for d in self.files.iter().filter_map(|(p, _)| p.parent()).filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d)?;
        }
        let files: Vec<(&Path, &[u8])> = self.files.iter().map(|(p, b)| (p.as_path(), b.as_slice())).collect();
        let through: Vec<&Path> = self.through_links.iter().map(PathBuf::as_path).collect();
        crate::atomic::publish(&files, &through, true)?;
        Ok(())
    }
}

/// A snapshot's dists for [`dist_changes`]: each one's name (Foo-1.0), and the commit a
/// dist from git was built from
fn snapshot_dist_keys(s: Option<&Snapshot>) -> Vec<(String, Option<String>)> {
    s.map(|s| s.dists.iter().map(|d| (d.name.clone(), d.git.as_ref().map(|g| g.rev.clone()))).collect()).unwrap_or_default()
}

/// What changed in the snapshot, by dist name: added, removed, another version, or for a
/// dist from git, another commit. `direct`: the dists (Foo-1.0) of the cpanfile's own
/// requirements.
fn dist_changes(old: &[(String, Option<String>)], new: &[(String, Option<String>)], direct: &HashSet<String>) -> Vec<crate::event::Change> {
    let split = split_distvname;
    let olds: HashSet<&(String, Option<String>)> = old.iter().collect();
    let news: HashSet<&(String, Option<String>)> = new.iter().collect();
    let mut by_name: BTreeMap<String, crate::event::Change> = BTreeMap::new();
    for (d, is_old) in old.iter().filter(|d| !news.contains(d)).map(|d| (d, true)).chain(new.iter().filter(|d| !olds.contains(d)).map(|d| (d, false))) {
        let (dist, commit) = d;
        let (name, v) = split(dist);
        let c = by_name.entry(name.clone()).or_insert_with(|| crate::event::Change { name, old: None, new: None, direct: false, old_commit: None, new_commit: None, feature: None });
        let v = v.unwrap_or_default();
        if is_old {
            c.old = Some(v);
            c.old_commit = commit.clone();
        } else {
            c.new = Some(v);
            c.new_commit = commit.clone();
        }
        c.direct |= direct.contains(dist);
    }
    by_name.into_values().collect()
}

/// `run [OPTIONS] [--] COMMAND ARGS...`: what follows the command is its own (`run perl
/// --version`), as with exec, so the options are only read before it or before `--` (`run
/// --help` and `run -v perl x` are still caravan's). Takes the command and what
/// follows it off `args`.
fn split_run_args(args: &mut Vec<String>) -> Option<Vec<String>> {
    args.iter().position(|a| !a.starts_with('-')).filter(|&i| args[i] == "run").and_then(|i| {
        let start = i + 1 + args[i + 1..].iter().position(|a| a == "--" || !a.starts_with('-'))?;
        Some(args.split_off(start))
    })
}

/// A project command's own options, taken out of `args` from anywhere: whether --verbose is
/// on, and the command -h stands for. `levels`: -q and -vv are taken too.
fn take_options(args: &mut Vec<String>, levels: bool) -> (bool, Option<&'static str>) {
    let (mut verbose, mut cmd_override) = (false, None);
    args.retain(|a| match a.as_str() {
        "-q" | "--quiet" if levels => false,
        "-vv" if levels => {
            verbose = true;
            false
        }
        "-h" | "--help" => {
            cmd_override = Some("help");
            false
        }
        "-v" | "--verbose" => {
            verbose = true;
            false
        }
        "--no-verbose" | "--noverbose" => {
            verbose = false;
            false
        }
        _ => true,
    });
    (verbose, cmd_override)
}

/// The main CLI's project commands that take their arguments as they come; None: no such
/// command
fn command(app: &App, cmd: &str, args: &[String]) -> Option<Result<()>> {
    Some(match cmd {
        "install" => app.cmd_install(args).and_then(|()| app.note_optional()),
        "update" => app.cmd_update(args),
        "prune" => app.cmd_prune(args),
        "list" => app.cmd_list(),
        "look" => app.cmd_look(args.first().map(|s| s.as_str())),
        "package" => app.cmd_package(),
        _ => return None,
    })
}

use crate::dirs::{cache_dir, caravan_home};
use crate::context::Ctx;

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// The engine a project's resolve builds with, and its staging lib: made when a walk first
/// finds something to build, and asked again for what later walks find
struct Builder {
    engine: crate::engine::Engine,
    tmp: PathBuf,
    /// how many of its builds `BUILT` has counted
    counted: usize,
}

impl Drop for Builder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

/// A dist a rollout copied, and the files it wrote (relative to the lib)
type RolledOutDist = (String, Vec<PathBuf>);

/// The logs of a build that failed: the run's build.log, and the failed dists' own
struct BuildFailure {
    run: PathBuf,
    dists: Vec<(String, PathBuf)>,
}

impl BuildFailure {
    /// The log to point at for one of `names` (a dist, `Foo-1.0`): its own, else the run's
    /// (it failed before it had one). For no name (what failed is the run's to say), the
    /// one dist's that failed, if one did.
    fn log(&self, names: &[&str]) -> &Path {
        let found = match names {
            [] => if let [one] = &self.dists[..] { Some(one) } else { None },
            _ => names.iter().find_map(|n| self.dists.iter().find(|(d, _)| d == n)),
        };
        found.map_or(&self.run, |(_, p)| p)
    }
}

struct App {
    verbose: bool,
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

/// A caravan.toml `caravan add -i` writes: its path, the bytes it had (None: no file), its new text
type SavedToml = (PathBuf, Option<Vec<u8>>, String);

/// Which of the cpanfile's git sources `caravan update` asks for their ref's commit again
#[derive(Default)]
enum GitRefresh {
    #[default]
    None,
    All,
    /// modules named, and the snapshot dists that provide them
    Named(HashSet<String>),
}

impl App {
    /// Another App for the same command: its project, its clock and its count of builds
    fn again(&self) -> App {
        App { started: self.started, built: self.built.clone(), ..App::new(self.verbose, self.ctx.clone()) }
    }

    fn new(verbose: bool, ctx: Ctx) -> App {
        // a project's downloads retry as its caravan.toml says
        let http = Http::with_retries(ctx.settings.retries());
        App { ctx, started: std::time::Instant::now(), built: Default::default(), verbose, frozen: Default::default(), prefer_latest: Default::default(), build_failure: Default::default(), copied: Default::default(), bailed: Default::default(), fetch_failed: Default::default(), unreachable: Default::default(), perl_too_new: Default::default(), walk_too_new: Default::default(), perl_needed: Default::default(), lookups: OnceLock::new(), indexes: Default::default(), index_set: OnceLock::new(), archive_pins: OnceLock::new(), update_pins: Default::default(), prune: Default::default(), frozen_tests: Default::default(), cpanfile_before: Default::default(), by_os: Default::default(), test_asked: Default::default(), test_lock: OnceLock::new(), perl: OnceLock::new(), repo: Default::default(), core: OnceLock::new(), running_core: OnceLock::new(), on_core: Default::default(), on_inc: Default::default(), repick: Default::default(), repin: Default::default(), cpanfile: OnceLock::new(), http, git_revs: Default::default(), git_refresh: Default::default(), git_asked: Default::default(), snapshot_git: OnceLock::new() }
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
    fn snapshot_name(&self) -> String {
        self.snapshot_path().file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn snapshot(&self) -> Result<Option<Snapshot>> {
        let p = self.snapshot_path();
        if p.exists() {
            Ok(Some(Snapshot::load(&p).map_err(|e| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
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

    /// the main CLI: the cpanfile features installed (on @INC, in local/), as uv
    /// installs extras: caravan.toml's `features`, else none, unless asked for. `caravan install
    /// --feature NAME` / `--all-features` / `--no-features` choose them; the other commands
    /// keep what the last install chose explicitly (.caravan/env.json), and follow caravan.toml
    /// when the last install inherited them (`FeatureChoice`).
    fn selected_features(&self) -> Result<Vec<String>> {
        Ok(self.selected_features_from()?.0)
    }

    /// `selected_features`, and env.json's `features_from` for them
    fn selected_features_from(&self) -> Result<(Vec<String>, &'static str)> {
        if let Some(f) = self.ctx.features.get() {
            return Ok(f.clone());
        }
        let names: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).collect();
        let (chosen, from, why) = match &self.ctx.opts.features {
            FeatureChoice::All => (names, FEATURES_EXPLICIT, "--all-features".to_string()),
            FeatureChoice::Explicit(want) => {
                if let Some(bad) = want.iter().find(|w| !names.contains(w)) {
                    bail!(
                        "The cpanfile has no feature '{bad}'{}\n",
                        if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) }
                    );
                }
                (want.clone(), FEATURES_EXPLICIT, if want.is_empty() { "--no-features" } else { "--feature" }.to_string())
            }
            FeatureChoice::Default => default_features(&self.ctx, &names)?,
            FeatureChoice::Keep => {
                let env = std::fs::read_to_string(self.ctx.project().env_json()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
                match env.as_ref().map(recorded_features) {
                    Some((last, true)) => (last.into_iter().filter(|n| names.contains(n)).collect(), FEATURES_EXPLICIT, "chosen by an earlier caravan install, in env.json".to_string()),
                    _ => default_features(&self.ctx, &names)?,
                }
            }
        };
        crate::trace::mark(|| format!("setting install.features = [{}] ({why})", chosen.join(", ")));
        Ok(self.ctx.features.get_or_init(|| (chosen, from)).clone())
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

    /// The lowest perl the cpanfile's `requires 'perl'` allows, read as CPAN::Meta and the
    /// perl selection (perls::for_cpanfile) read it: 5.036 or v5.36.0; 5.36 is 5.360. None
    /// without one.
    fn min_perl(&self) -> Option<Version> {
        let cf = self.cpanfile().ok()?;
        let want = cf.prereqs.get("runtime", "requires")?.get("perl")?.clone();
        Requirement::parse(&crate::store::decimal_perl_version(&want)).ok()?.minimum.filter(|v| !v.is_zero())
    }

    /// With `requires 'perl'`, the modules core in every perl from that one up, each at its
    /// lowest version among them; None without one.
    fn core_floor(&self) -> Option<crate::perl::CoreList> {
        let m = self.min_perl()?;
        Some(crate::perl::CoreList::load_for(self.perl(), Some(&format!("{}+", m.canonical())))).filter(|c| c.known)
    }

    /// The core modules and their versions ("" for undef) the snapshot can leave out: this
    /// perl's, or when the cpanfile has `requires 'perl'`, those core in every perl from that
    /// version up, each at its lowest version among them, so the snapshot installs on all of
    /// them (the main CLI only). Not a deprecated one: it leaves core in a later
    /// perl, so the snapshot pins it. The engine counts core by the same rule
    /// (`perl::core_count`, with the same list as its floor, or self-contained on this perl's).
    /// Cached per perl.
    fn core(&self) -> &HashMap<String, String> {
        self.core.get_or_init(|| self.core_floor().unwrap_or_else(|| crate::perl::CoreList::load(self.perl())).satisfying())
    }

    /// This perl's own core modules and their versions (`core` without the floor), cached
    fn running_core(&self) -> &HashMap<String, String> {
        self.running_core.get_or_init(|| crate::perl::CoreList::load(self.perl()).satisfying())
    }

    /// The module names whose files keep a vendor directory on a project's @INC
    /// (`Perl::hidden_inc`): core's by the floor and by this perl, which a pin can be left to
    fn core_names(&self) -> Vec<&String> {
        let mut names: Vec<&String> = self.core().keys().chain(self.running_core().keys()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// The main CLI: the snapshot's dists this perl's core is used in place of, each package
    /// with core's version. Every package the dist provides is in this perl's core at its
    /// pinned version or newer, and its file is on the project's @INC (perl's core lib, or a
    /// vendor directory the project keeps): a minimal OS perl can lack a module its
    /// Module::CoreList names. A build from git has no version to compare. Whether core's
    /// versions meet the requirements is the walk's to check (`Resolver::subst`).
    fn core_substitutes(&self, snap: &Snapshot) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        let run = self.running_core();
        let v = |s: Option<&str>| Version::parse(s.filter(|s| !s.is_empty()).unwrap_or("0")).unwrap_or_else(Version::zero);
        let perl = self.perl();
        let mut dirs: Option<Vec<String>> = None;
        for d in snap.dists.iter().filter(|d| d.git.is_none() && !d.provides.is_empty()) {
            let newer = d.provides.iter().all(|(pkg, pv)| run.get(pkg).is_some_and(|c| v(Some(c)) >= v(pv.as_deref())));
            if !newer {
                continue;
            }
            let dirs = dirs.get_or_insert_with(|| {
                let hide = perl.hidden_inc(self.core_names());
                perl.inc.iter().filter(|d| !d.is_empty() && !hide.contains(d)).cloned().collect()
            });
            let loads = |pkg: &str| {
                let rel = format!("{}.pm", pkg.replace("::", "/"));
                dirs.iter().any(|d| Path::new(d).join(&rel).is_file())
            };
            if d.provides.keys().all(|pkg| loads(pkg)) {
                out.insert(d.name.clone(), d.provides.keys().map(|pkg| (pkg.clone(), run[pkg].clone())).collect());
            }
        }
        out
    }

    /// `subst` without the dists caravan update re-picks (`repick`)
    fn repickable(&self, mut subst: BTreeMap<String, BTreeMap<String, String>>, snap: &Snapshot) -> BTreeMap<String, BTreeMap<String, String>> {
        match self.repick.borrow().as_deref() {
            None => subst,
            Some(names) => {
                for m in names {
                    if let Some(d) = snap.find_module(m) {
                        subst.remove(&d.name);
                    }
                }
                subst
            }
        }
    }

    // ---- resolution -----------------------------------------------------------------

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

    /// The snapshot's dist built from git that provides `module`
    fn snapshot_git(&self, module: &str) -> Option<&SnapshotDist> {
        self.snapshot_unindexed(module).filter(|d| d.git.is_some())
    }

    /// The snapshot's dist with no PAUSE path (from git or a url) that provides `module`
    fn snapshot_unindexed(&self, module: &str) -> Option<&SnapshotDist> {
        let dists = self.snapshot_git.get_or_init(|| self.snapshot().ok().flatten().map(|s| s.dists.into_iter().filter(|d| d.pathname.is_empty()).collect()).unwrap_or_default());
        dists.iter().find(|d| d.provides.contains_key(module))
    }

    /// Does `caravan update` ask the repository of `module`'s git source again
    fn git_refreshes(&self, module: &str) -> bool {
        match &*self.git_refresh.borrow() {
            GitRefresh::None => false,
            GitRefresh::All => true,
            GitRefresh::Named(names) => names.contains(module) || self.snapshot_git(module).is_some_and(|d| names.contains(&d.name)),
        }
    }

    /// The commit a cpanfile git source builds, as far as it's known without asking its
    /// repository: already worked out this run, the ref when it's a full commit
    /// ID, or the snapshot's commit when it was recorded for this URL and ref (not when
    /// `caravan update` asks again)
    fn git_rev_known(&self, module: &str, url: &str, git_ref: Option<&str>) -> Option<String> {
        let key = crate::resolve::picker::git_key(url, git_ref);
        if let Some(c) = self.git_revs.lock().unwrap().get(&key) {
            return Some(c.clone());
        }
        let c = match git_ref.filter(|r| crate::snapshot::is_commit_id(r)) {
            Some(r) => r.to_ascii_lowercase(),
            None if self.git_refreshes(module) => return None,
            None => {
                let g = self.snapshot_git(module)?.git.as_ref()?;
                if g.url != crate::log::mask_uri_passwords(url) || g.git_ref.as_deref() != git_ref {
                    return None;
                }
                g.rev.clone()
            }
        };
        self.git_revs.lock().unwrap().insert(key, c.clone());
        Some(c)
    }

    /// Before a resolve builds anything: the commit of each cpanfile git source the snapshot
    /// doesn't record (a new one, a changed URL or ref, an older caravan's snapshot) or that
    /// `caravan update` asks for again, from `git ls-remote`, which clones nothing, so a commit
    /// that's built already is used as it is. A ref ls-remote can't name (an abbreviated
    /// commit ID) or a repository it can't reach is left to the clone, which finds the
    /// commit. `--frozen` takes the snapshot's commit; one recorded for another URL or ref
    /// than the cpanfile's is an error, and a snapshot with none (an older caravan's) builds
    /// what the ref names now, with a warning.
    fn resolve_git_pins(&self) -> Result<()> {
        let Ok(cf) = self.cpanfile() else { return Ok(()) };
        for (m, o) in &cf.options {
            let Some(url) = &o.git else { continue };
            let git_ref = o.git_ref.as_deref();
            let key = crate::resolve::picker::git_key(url, git_ref);
            let refresh = self.git_refreshes(m);
            if git_ref.is_some_and(crate::snapshot::is_commit_id) || self.git_asked.borrow().contains(&key) || (!refresh && self.git_rev_known(m, url, git_ref).is_some()) {
                continue;
            }
            self.git_asked.borrow_mut().insert(key.clone());
            let shown = crate::log::redact_uri(url);
            let what = git_ref.map(|r| format!("'{r}'")).unwrap_or_else(|| "the default branch".into());
            let recorded = self.snapshot_git(m).and_then(|d| d.git.clone());
            let same_source = recorded.as_ref().is_some_and(|g| g.url == shown && g.git_ref.as_deref() == git_ref);
            if self.frozen.get() {
                match &recorded {
                    Some(g) if !same_source => bail!(
                        "cpanfile.snapshot has {m} from {}{} at {}, and the cpanfile asks for {shown}{}. --frozen builds only what the snapshot records: run `caravan install` to update it\n",
                        g.url,
                        g.git_ref.as_deref().map(|r| format!(" '{r}'")).unwrap_or_default(),
                        crate::event::short_commit(&g.rev),
                        git_ref.map(|r| format!(" '{r}'")).unwrap_or_default(),
                    ),
                    None if self.snapshot_unindexed(m).is_some() => eprintln!("! cpanfile.snapshot records no commit for {m} ({shown}), as an older caravan wrote it: building the commit {what} names now. Run `caravan install` to record it."),
                    _ => {}
                }
            }
            match crate::engine::git_ls_remote(url, git_ref) {
                Ok(Some(c)) => {
                    if refresh && same_source {
                        let was = recorded.as_ref().map(|g| g.rev.as_str()).unwrap_or_default();
                        if was == c {
                            crate::event::say(&format!("{m} is up to date: {what} of {shown} is still at {}", crate::event::short_commit(&c)));
                        } else {
                            crate::event::say(&format!("{m}: {what} of {shown} is at {} now (was {})", crate::event::short_commit(&c), crate::event::short_commit(was)));
                        }
                    }
                    self.git_revs.lock().unwrap().insert(key, c);
                }
                // the clone checks the ref out and finds its commit
                Ok(None) => {}
                Err(e) => {
                    if refresh {
                        eprintln!("! Couldn't ask {shown} which commit {what} names: {e}");
                    }
                }
            }
        }
        Ok(())
    }

    /// The Picker a project asks what's latest, and what the newest release that fits
    /// is (`caravan update`'s floor, `caravan outdated`, why a module is missing): the project's
    /// mirrors, no snapshot. A resolve's own Picker (`picker`) shares
    /// its indexes.
    fn lookups(&self) -> &crate::resolve::Picker {
        self.lookups.get_or_init(|| self.picker(None, self.mirror().as_deref(), false, true))
    }

    /// What to do about `package`'s artifact: the lock at `lock` is what to check
    fn reinstall_hint(&self, lock: &Path) -> String {
        format!("if {} changed by mistake, restore it from version control", lock.display())
    }


    /// What the run may contact: `caravan install --cached` is offline; the main
    /// CLI's default index, when it isn't public CPAN, replaces public CPAN's services.
    /// Made the process-wide mode,
    /// which the cooldown's lookups go by.
    fn sources(&self) -> crate::sources::Sources {
        use crate::sources::{Mode, Sources};
        let s = if self.ctx.cached || self.ctx.package_cached {
            crate::engine::set_vendor_archives(self.vendor_cache());
            Sources::new(Mode::Offline, None)
        } else if let Some(set) = self.index_set() {
            Sources::for_indexes(set)
        } else if self.mirror_only() {
            // the mirrors say whether it keeps to public CPAN or a DarkPAN
            let mirrors = self.plain_mirrors(self.mirror().as_deref());
            Sources::for_mirrors(Mode::MirrorOnly, &mirrors.iter().map(String::as_str).collect::<Vec<_>>())
        } else {
            Sources::new(Mode::Normal, None)
        };
        crate::sources::restrict(&s);
        s
    }

    /// The main CLI's package indexes (`crate::indexes`): the command line's, the
    /// environment's, then the project's (its cpanfile's `mirror` lines, its caravan.toml's
    /// `[[index]]`, and the modules pinned to one). None with no index configured, or with
    /// --cached (vendor/cache, offline): those take the mirrors' path. One that's
    /// wrong (a module pinned to two indexes) ends the command, as a bad cooldown does.
    pub(super) fn index_set(&self) -> Option<&crate::indexes::IndexSet> {
        let r = self.index_set.get_or_init(|| {
            let set = crate::indexes::for_run(self.cpanfile().ok().as_ref(), self.ctx.toml())?;
            if self.ctx.cached || !set.is_custom() {
                return Ok(None);
            }
            set.trace();
            Ok(Some(set))
        });
        match r {
            Ok(set) => set.as_ref(),
            Err(e) => {
                crate::errors::print_error(e);
                std::process::exit(2)
            }
        }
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

    // ---- building -------------------------------------------------------------------

    fn mirror(&self) -> Option<String> {
        if self.ctx.cached {
            return Some(crate::http::file_url(&self.vendor_cache()));
        }
        // made absolute when the cpanfile is read: see App::cpanfile
        self.cpanfile().ok().and_then(|c| c.mirrors.first().cloned())
    }

    /// The mirror alone: --cached's vendor/cache
    fn mirror_only(&self) -> bool {
        self.ctx.cached
    }

    /// The mirrors a build fetches from without the indexes (`index_set`): --cached's
    /// vendor/cache alone; else `mirror`, then CPAN; else CPAN. With indexes, they're the
    /// indexes' (`IndexSet::download_mirrors`).
    fn plain_mirrors(&self, mirror: Option<&str>) -> Vec<String> {
        match mirror {
            Some(m) if self.mirror_only() => vec![m.to_string()],
            Some(m) => vec![m.to_string(), DEFAULT_MIRROR.to_string()],
            None => vec![DEFAULT_MIRROR.to_string()],
        }
    }

    /// The options of the engine that builds for this project, its home, and the directory
    /// its staging lib goes in (a lib of its own, which a build never installs into:
    /// dependencies come from the artifact repository). `has_snapshot`: the snapshot's pins are searched first.
    fn engine_options(&self, has_snapshot: bool, mirror: Option<&str>, rebuild: bool) -> (crate::options::Options, PathBuf, PathBuf) {
        let home = caravan_home();
        let tmp = home.join("tmp").join(format!("carmel-{}", std::process::id()));

        let po = &self.ctx.opts;
        // the indexes, or the mirrors without them
        let indexes = self.index_set().cloned().map(|mut set| {
            for (m, i) in self.update_pins.borrow().iter() {
                set.pins.entry(m.clone()).or_insert_with(|| i.clone());
            }
            set
        });
        let (mirrors, mirror_only, mirror_first) = match &indexes {
            Some(set) => (set.download_mirrors(), false, false),
            None => (self.plain_mirrors(mirror), mirror.is_some() && self.mirror_only(), mirror.is_some() && !self.mirror_only()),
        };
        let defaults = crate::options::Options::default();
        let opts = crate::options::Options {
            jobs: po.jobs.map(|j| j.max(1)).unwrap_or(defaults.jobs),
            skip_installed: true,
            // a project's builder: a requirement core already satisfies isn't built (the
            // lib is self-contained, so only core counts) and isn't announced; configure
            // requirements are pinned; the command's error explains what failed
            // (`App::explain_missing`)
            project: true,
            mirror_only,
            mirrors,
            indexes,
            // a project install runs no dependency tests: caravan test-deps runs their suites
            notest: true,
            self_contained: true,
            // the snapshot's pins are searched first (handed over in memory by `builder`);
            // past them, the mirrors, unless frozen
            mirror_index: has_snapshot.then(|| "cpanfile.snapshot".to_string()),
            offline: self.ctx.cached || self.ctx.package_cached,
            // a mirror's release that doesn't fit lets CPAN's be asked, outside --frozen
            cascade_search: has_snapshot && !self.frozen.get(),
            artifact_repo: Some(self.builds_dir()),
            // with the artifact repository it goes with (the engine doesn't read the shell's
            // PUREPERL_ONLY over it)
            pure_perl: self.ctx.pure_perl().on,
            rebuild,
            // the main CLI: its output levels; -vv streams the builds' output
            // a project command's error says why (`App::explain_missing`)
            verbose: crate::event::verbosity() == Some(crate::event::Verbosity::Raw),
            mirror_first,
            // the project's own recipes (vendor/prefs); a script's or a tool's environment
            // has none
            prefs_project: self.prefs_root(),
            prefs_dirs: Some(self.ctx.distroprefs().to_vec()),
            settings: self.ctx.settings.clone(),
            ..defaults
        };
        (opts, home, tmp)
    }

    /// The Picker of a resolve: the walk asks it for builds, and the engine that builds
    /// what's missing, for releases (`builder`). `perl_ceiling`: a release whose META needs a
    /// newer perl than the cpanfile's `requires 'perl'` fails before it's configured. Not
    /// with --cached (offline, vendor/cache has what it has) or --frozen (the snapshot
    /// decides): the check before the snapshot is written still stands
    fn picker(&self, snapshot: Option<&Snapshot>, mirror: Option<&str>, rebuild: bool, perl_ceiling: bool) -> std::sync::Arc<crate::resolve::Picker> {
        // the source policy holds before any lookup the Picker makes, the first walk's too
        let _ = self.sources();
        let (opts, _, _) = self.engine_options(snapshot.is_some(), mirror, rebuild);
        let mut picker = crate::resolve::Picker::from_options(&opts, cache_dir());
        picker.share_indexes(&self.indexes);
        picker.share_git_revs(&self.git_revs);
        if perl_ceiling && let Some(v) = self.perl_ceiling() {
            // the cpanfile's `requires 'perl'`, not the perl in use
            picker.set_perl_ceiling(v);
        }
        std::sync::Arc::new(picker)
    }

    /// The engine that builds what a resolve finds missing into the artifact repository
    /// (Carmel::Builder), asking `picker` for the releases
    fn builder(&self, snapshot: Option<&Snapshot>, mirror: Option<String>, rebuild: bool, picker: std::sync::Arc<crate::resolve::Picker>) -> Result<Builder> {
        let (opts, home, tmp) = self.engine_options(snapshot.is_some(), mirror.as_deref(), rebuild);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let cf = self.cpanfile().ok();
        let mut engine = crate::engine::Engine::with_picker(opts, crate::engine::Paths { home, cache_dir: cache_dir(), perl: self.perl().clone(), staging: std::path::absolute(tmp.join("perl5")).unwrap_or_else(|_| tmp.join("perl5")) }, Some(picker))?;
        if let Some(s) = snapshot {
            engine.set_local_index("cpanfile.snapshot", crate::index::PackagesIndex::from_entries(snapshot_packages(s).into_iter().map(|(p, (v, path))| (p, v.filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into()), path))));
        }
        if let Some(cf) = cf {
            engine.set_cpanfile_options(cf);
        }
        // the engine counts core as the resolver does, so it builds what the snapshot pins
        if let Some(c) = self.core_floor() {
            engine.set_core_floor(c);
        } else if !self.repin.borrow().is_empty() {
            // caravan update's re-picks with no floor: core doesn't count for them, so the
            // release the walk took is built though this perl's core satisfies it
            let mut c = crate::perl::CoreList::load(self.perl());
            for m in self.repin.borrow().iter() {
                c.versions.remove(m);
            }
            engine.set_core_floor(c);
        }
        // a dependency on a pin this perl's core is used in place of isn't built
        if let Some(s) = snapshot {
            engine.set_core_substitutes(self.core_substitutes(s).into_values().flatten().collect());
        }
        if integrity_enabled() {
            // --frozen from more than one index: an archive is checked before its
            // Makefile.PL runs, so one without its hash never gets that far
            if self.frozen.get() && self.index_set().is_some_and(|s| s.has_others()) {
                if !self.integrity_path().exists() {
                    bail!(
                        "There's no {}, and with --frozen an install from more than one package index needs it: an archive could come from either index, and its hash says which. Run `caravan install` without --frozen to write it, and commit it\n",
                        self.integrity_path().display()
                    );
                }
                engine.require_hashes();
                // and a cached build is checked before a build uses it, so its code doesn't
                // run unless it's from the locked archive. Otherwise the project's check
                // after the resolve compares the builds with the lock.
                engine.check_cached_builds();
            }
            engine.set_integrity(read_integrity(&self.integrity_path())?);
            if integrity_enabled() && !self.frozen.get() {
                engine.check_sums(self.only_public(), self.requires_signatures());
            }
        }
        Ok(Builder { engine, tmp, counted: 0 })
    }

    /// What to build for `reqs`, the requirements a walk found no build for: each by its
    /// module's name. The engine takes a cpanfile `url` (Carmel #72, #96), `dist` or `git`
    /// from the module's options, with the `mirror` and build options, and the
    /// release of a module the snapshot pins from the Picker (`Picker::pin_releases`).
    fn targets(&self, reqs: &Requirements) -> Vec<crate::engine::Target> {
        let mut targets = vec![];
        for (module, req) in &reqs.map {
            if module == "perl" {
                continue;
            }
            targets.push(crate::engine::Target { spec: module.clone(), version: Some(req.clone()).filter(|r| r != "0" && !r.is_empty()), source: None });
        }
        targets
    }

    /// Have `b` build `targets`; what it built or reused so far. A failure is reported
    /// here and remembered (`build_failure`, `bailed`, `perl_too_new`), not returned: the
    /// walk that follows says what's still missing, and why.
    fn run_builder(&self, b: &mut Builder, targets: Vec<crate::engine::Target>) -> Vec<PathBuf> {
        let ok = b.engine.build_targets(targets).ok();
        let built = b.engine.built_count();
        self.built.set(self.built.get() + built - b.counted);
        b.counted = built;
        if !ok {
            crate::log::print_failures(self.ctx.show_logs(), &self.ctx.settings);
        }
        *self.bailed.borrow_mut() = b.engine.bailed();
        *self.perl_needed.borrow_mut() = b.engine.perl_needed();
        *self.fetch_failed.borrow_mut() = b.engine.fetch_failures();
        *self.unreachable.borrow_mut() = b.engine.unreachable();
        *self.perl_too_new.borrow_mut() = b.engine.perl_too_new();
        self.reload_repo();
        // remembered so that a resulting "Can't find an artifact" points at the real failure
        if !ok {
            *self.build_failure.borrow_mut() = Some(BuildFailure { run: b.engine.log_path(), dists: b.engine.failed_logs() });
        }
        b.engine.artifacts()
    }

    /// The perl releases that need a newer one are passed over for, as they're picked:
    /// the main CLI, the cpanfile's `requires 'perl'`; `caravan carmel` and
    /// `caravan carton`, the perl in use, where Carmel and Carton would build the
    /// newest and fail. Not with --frozen (the snapshot decides) or --cached (offline:
    /// vendor/cache has what it has)
    fn perl_ceiling(&self) -> Option<Version> {
        self.min_perl().filter(|_| !self.frozen.get() && !self.ctx.cached)
    }

    // ---- install / update -----------------------------------------------------------

    fn cmd_install(&self, args: &[String]) -> Result<()> {
        for a in args {
            match a.as_str() {
                // Carmel #57
                "--frozen" => self.frozen.set(true),
                _ => bail!("Usage: caravan install [--frozen]\n"),
            }
        }
        self.prefer_latest.set(true);
        // read once: the resolver, the --frozen check and the integrity check share it
        let snapshot = self.snapshot()?;
        if self.frozen.get() && snapshot.is_none() {
            bail!("caravan install --frozen installs cpanfile.snapshot, and there's none here. Run `caravan install` first, and commit the snapshot\n");
        }

        match snapshot {
            Some(s) => self.update_dependencies(self.requirements()?, Some(&s)),
            None => {
                self.update_or_install(None, &[])
            }
        }
    }

    /// `caravan install`'s note after its summary: the modules the cpanfile's `recommends` and
    /// `suggests` lines name, which an install skips, for its phases and the features
    /// selected. Not one the cpanfile requires too, or that a dependency brought in or this
    /// perl's core has at the version asked. What the dependencies recommend isn't said.
    fn note_optional(&self) -> Result<()> {
        if crate::event::errors_only() {
            return Ok(());
        }
        let prereqs = self.cpanfile()?.prereqs_with(&self.selected_features()?)?;
        const PHASES: [&str; 3] = ["runtime", "test", "develop"];
        let required = |m: &str| PHASES.iter().any(|p| prereqs.get(p, "requires").is_some_and(|r| r.contains_key(m)));
        let repo = self.repo();
        let on_inc = self.on_inc.borrow();
        let installed: Vec<&Artifact> = on_inc.iter().filter_map(|p| repo.by_path(p)).collect();
        let there = |m: &str, want: &str| {
            let fits = |v: &str| Requirement::parse(want).is_ok_and(|r| r.accepts_str(if v.is_empty() { "0" } else { v }));
            // a dist on @INC hides core's
            match installed.iter().find(|a| a.provides_pkg(m)) {
                Some(a) => fits(&a.version_str_for(m)),
                None => self.running_core().get(m).is_some_and(|v| fits(v)),
            }
        };
        let skipped = |rel: &str| -> BTreeSet<&str> {
            let named = PHASES.iter().filter_map(|p| prereqs.get(p, rel)).flatten();
            named.filter(|(m, want)| *m != "perl" && !required(m) && !there(m, want)).map(|(m, _)| m.as_str()).collect()
        };
        if let Some(note) = optional_note(&skipped("recommends"), &skipped("suggests")) {
            crate::event::say(&note);
        }
        Ok(())
    }

    /// `add [--phase P | --test | --develop] SPEC...`: write requires lines into the cpanfile
    /// (made if there's none), then install; the cpanfile is restored if that fails.
    fn cmd_add(&self, args: &[String]) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        // its names were looked up before the lock (`check_add`)
        let a = parse_add(args, &path)?;
        // the command line's -i / --default-index go into caravan.toml: `caravan add`'s alone
        self.add_specs(a, true)
    }

    /// The main CLI's `caravan add`: its arguments parsed and each module's name looked up, by
    /// an App of its own (this one reads the cpanfile after the edit)
    fn check_add(&self, args: &[String]) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        let a = parse_add(args, &path)?;
        App::new(false, self.ctx.clone()).check_add_names(&a.specs)
    }

    /// `caravan add`'s edit and install, for the specs given (`caravan audit fix` widens ranges
    /// with it). `save_indexes`: the command line's indexes are saved to caravan.toml.
    pub(super) fn add_specs(&self, a: AddArgs, save_indexes: bool) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        let AddArgs { phase, specs } = a;
        let old = read_cpanfile(&path)?;
        let old_text = old.as_ref().map_or("", |o| o.text.as_str());
        let adds: Vec<(String, crate::cpanfile_edit::Spec)> = specs.iter().map(|s| (phase.clone(), s.clone())).collect();
        let text = crate::cpanfile_edit::edit(&path, old_text, &self.edit_perl()?.path, &adds, &[]).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = specs.iter().map(|s| crate::cpanfile_edit::Change::Add { phase: phase.clone(), spec: s.clone() }).collect();
        self.verify_edit(&path, old.as_ref().map_or("", |o| o.text.as_str()), &text, &changes, "add")?;
        // the main CLI: a module the section requires already is a change of its requirement
        let before = if old.is_some() { CpanFile::load(&path, Some(&self.edit_perl()?.path)).ok() } else { None };
        for s in &specs {
            let v = s.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
            let from = s.opts.first().map(|(_, v)| format!(" from {}", crate::log::redact_uri(v))).unwrap_or_default();
            let had = before.as_ref().and_then(|cf| cf.prereqs.get(&phase, "requires")?.get(&s.module).cloned());
            if let Some(had) = had {
                crate::event::say(&format!("Changing {}'s requirement: {} -> {}{from}", s.module, requirement_shown(&had), requirement_shown(s.version.as_deref().unwrap_or("0"))));
            } else {
                crate::event::say(&format!("Adding {}{v}{from} to {}", s.module, path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
            }
        }
        if matches!(phase.as_str(), "build" | "configure") {
            let them = if specs.len() == 1 { "it" } else { "them" };
            crate::event::say(&format!("A project install uses only runtime, test and develop requirements, so it doesn't install {them}: {phase} requirements are for a dist's own build"));
        }
        let toml = if save_indexes { self.saved_indexes()? } else { None };
        self.edit_and_install_with(&path, old, &text, toml)
    }

    /// The main CLI's `caravan add`: each module named without a source is looked up before the
    /// cpanfile is touched (by an App that's thrown away after: what it reads is from before
    /// the edit), and one no index has fails the add with nothing written. An index that
    /// couldn't be read isn't a miss: the install says so.
    pub(super) fn check_add_names(&self, specs: &[crate::cpanfile_edit::Spec]) -> Result<()> {
        let mut errors = String::new();
        for s in specs.iter().filter(|s| s.opts.is_empty()) {
            let m = s.module.as_str();
            if m == "perl" || self.core().contains_key(m) || self.lookup_failure(m).is_some() || self.lookups().has_release(m, s.version.as_deref()) {
                continue;
            }
            errors.push_str(&self.explain_missing(m, "0", self.mirror().as_deref()));
        }
        if errors.is_empty() { Ok(()) } else { Err(anyhow!("{errors}")) }
    }

    /// The cpanfile line for `caravan add MODULE@SOURCE`. A local archive or directory is written as a
    /// `file:` URL relative to the cpanfile, so the project can move.
    fn source_spec(cpanfile: &Path, module: String, source: crate::target::Source) -> Result<crate::cpanfile_edit::Spec> {
        use crate::target::Source;
        let opts: Vec<(String, String)> = match source {
            Source::Url(u) => vec![("url".into(), u)],
            Source::Dist(d) => vec![("dist".into(), d)],
            Source::Git { url, git_ref } => {
                let mut opts = vec![("git".to_string(), url)];
                opts.extend(git_ref.map(|r| ("ref".to_string(), r)));
                opts
            }
            Source::File(abs) | Source::Dir(abs) => {
                // relative to the directory of the cpanfile's real path, which is where
                // `file:rel` is read from. The source's own directory is resolved too, so the
                // two compare (a symlinked file stays the link)
                let real = std::fs::canonicalize(cpanfile).or_else(|_| std::path::absolute(cpanfile))?;
                let base = real.parent().map(Path::to_path_buf).unwrap_or_else(cwd);
                let abs = match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
                    (Some(d), Some(f)) => d.join(f),
                    _ => abs,
                };
                // `file:patches/x.tar.gz`, relative, as URI::file reads it (`file://patches/x`
                // would name a host); outside the project, `file:///abs/path`; %-encoded
                let rel = match abs.strip_prefix(&base) {
                    Ok(r) => format!("file:{}", crate::http::encode_path(r)),
                    Err(_) => crate::http::file_url(&abs),
                };
                vec![("url".into(), rel)]
            }
        };
        Ok(crate::cpanfile_edit::Spec { module, version: None, opts, keep_source: false })
    }

    /// `remove MODULE...`: drop their requires lines from the cpanfile, then install.
    fn cmd_remove(&self, args: &[String]) -> Result<()> {
        if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
            return Err(unknown_option("remove", o));
        }
        if args.is_empty() {
            return Err(crate::help::missing("<MODULE>...", &["remove"]).into());
        }
        let path = self.cpanfile_path();
        let old = read_cpanfile(&path)?.ok_or_else(|| anyhow!("Can't read {}: no such file\n", path.display()))?;
        let text = crate::cpanfile_edit::edit(&path, &old.text, &self.edit_perl()?.path, &[], args).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = args.iter().map(|m| crate::cpanfile_edit::Change::Remove(m.clone())).collect();
        self.verify_edit(&path, &old.text, &text, &changes, "remove")?;
        for m in args {
            crate::event::say(&format!("Removing {m} from {}", path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        }
        self.edit_and_install(&path, Some(old), &text)
    }

    /// `caravan add`/`remove`'s edit checked before it's written (cpanfile_edit::verify): the
    /// cpanfile is left as it is when the edit wouldn't do what was asked
    fn verify_edit(&self, path: &Path, old: &str, new: &str, changes: &[crate::cpanfile_edit::Change], cmd: &str) -> Result<()> {
        let name = path.display().to_string();
        crate::cpanfile_edit::verify(old, new, &self.edit_perl()?.path, &name, changes)
            .map_err(|e| anyhow!("{}\ncaravan {cmd} left {name} as it is; edit it by hand, then run caravan install.\n", e.trim_end_matches('.')))
    }

    /// The perl that reads the cpanfile for an edit: the project's, found without exiting
    fn edit_perl(&self) -> Result<&Perl> {
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        Ok(self.perl())
    }

    /// `caravan add -i URL`: the caravan.toml that saves the command line's indexes as `[[index]]`
    /// entries, as uv's `add --index` does: its path, the bytes it had (None: no
    /// file) and its new text. None when it has them all.
    fn saved_indexes(&self) -> Result<Option<SavedToml>> {
        let urls = crate::indexes::cli_list();
        let Some(config) = self.ctx.toml().filter(|_| !urls.is_empty()) else { return Ok(None) };
        let path = config.path.clone();
        let old = match std::fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => bail!("{}: {e}\n", path.display()),
        };
        let text = old.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
        // the cpanfile as it is before the add (not kept: the install reads the edited one)
        let cpanfile = self.cpanfile_path();
        let cf = match cpanfile.is_file() {
            true => {
                let mut cf = CpanFile::load(&cpanfile, Some(&self.edit_perl()?.path))?;
                cf.absolute_mirrors(&cpanfile)?;
                Some(cf)
            }
            false => None,
        };
        let mirrors = cf.as_ref().map(|c| c.mirrors.clone()).unwrap_or_default();
        let Some(new) = crate::indexes::toml_with_indexes(&text, &urls, config, &mirrors).map_err(|e| anyhow!("{e}\n"))? else { return Ok(None) };
        crate::caravan_toml::parse(&path, &new).map_err(|e| anyhow!("caravan add -i would leave {} broken, so it's left as it is: {e}\n", path.display()))?;
        // caravan.toml's indexes are asked after the cpanfile's mirror lines
        if crate::indexes::for_run(cf.as_ref(), None).is_ok_and(|s| s.searched().any(|i| i.from == "cpanfile")) {
            eprintln!("! {} lists its indexes after the cpanfile's mirror lines: where both have a module, the cpanfile's wins on the next run", path.display());
        }
        crate::event::say(&format!("Adding the index{} {} to {}", if urls.len() == 1 { "" } else { "es" }, urls.iter().map(|u| crate::log::redact_uri(u)).collect::<Vec<_>>().join(", "), path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        Ok(Some((path, old, new)))
    }

    fn edit_and_install(&self, path: &Path, old: Option<CpanfileText>, new: &str) -> Result<()> {
        self.edit_and_install_with(path, old, new, None)
    }

    /// Write the cpanfile (and `toml`: caravan.toml's path, old bytes, new text), then
    /// install; both are put back as they were if either write or the install fails
    fn edit_and_install_with(&self, path: &Path, old: Option<CpanfileText>, new: &str, toml: Option<SavedToml>) -> Result<()> {
        let bytes = match &old {
            Some(o) => o.encode(new).ok_or_else(|| anyhow!("{} isn't UTF-8, and the edit adds characters Latin-1 can't hold; not changing it\n", path.display()))?,
            None => new.as_bytes().to_vec(),
        };
        // what can exit or fail outside the install's Result is settled before the edit, so
        // a failure never leaves the edited cpanfile behind
        let _ = self.ctx.settings.cooldown().secs();
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        // lock-test-deps: what the cpanfile requires before the edit, read where it is
        if old.is_some() && self.ctx.lock_test_deps() {
            *self.cpanfile_before.borrow_mut() = self.requirements_by_os(path).into_iter().flat_map(|(_, r)| r).map(|(m, _)| m).collect();
        }
        // an interrupt is a failure too (the signal handler ends caravan, so it restores)
        let mut files: Vec<(&Path, Option<&[u8]>)> = vec![(path, old.as_ref().map(|o| o.bytes.as_slice()))];
        if let Some((p, b, _)) = &toml {
            files.push((p.as_path(), b.as_deref()));
        }
        let guard = crate::runner::restore_on_signal(&files);
        let restore = |toml_written: bool| -> Result<()> {
            match &old {
                Some(o) => std::fs::write(path, &o.bytes)?,
                None => std::fs::remove_file(path)?,
            }
            CpanFile::forget(path);
            eprintln!("! Restored {}", path.display());
            if toml_written && let Some((p, b, _)) = &toml {
                match b {
                    Some(b) => std::fs::write(p, b)?,
                    None => std::fs::remove_file(p)?,
                }
                eprintln!("! Restored {}", p.display());
            }
            Ok(())
        };
        std::fs::write(path, &bytes)?;
        CpanFile::forget(path);
        if let Some((p, _, text)) = &toml
            && let Err(e) = crate::atomic::write_atomic(p, text, false)
        {
            drop(guard);
            restore(false)?;
            bail!("{}: {e}\n", p.display());
        }
        // the edited files' indexes are checked before the install reads them, which would
        // exit on a bad one without restoring them
        if !self.ctx.cached {
            let check = || -> Result<(), String> {
                let mut cf = CpanFile::load(path, Some(&self.perl().path)).map_err(|e| e.to_string())?;
                cf.absolute_mirrors(path).map_err(|e| e.to_string())?;
                let edited = match &toml {
                    Some((p, _, text)) => Some(crate::caravan_toml::parse(p, text)?),
                    None => None,
                };
                crate::indexes::for_run(Some(&cf), edited.as_ref().or(self.ctx.toml())).map(|_| ())
            };
            if let Err(e) = check() {
                drop(guard);
                restore(toml.is_some())?;
                bail!("{}\n", e.trim_end());
            }
        }
        let res = self.cmd_install(&[]);
        drop(guard);
        if res.is_err() {
            restore(true)?;
        }
        res
    }

    fn cmd_update(&self, args: &[String]) -> Result<()> {
        if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
            return Err(unknown_option("update", o));
        }
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to update yet: run `caravan install` first\n", self.snapshot_name()))?;
        // a module whose lookup asks for another release than its pin is re-picked against
        // the floor, though this perl's core satisfies it (`repick`, set as update_or_install
        // looks it up): an update gives the same snapshot on every perl
        self.update_or_install(Some(&snapshot), args)?;
        if crate::audit::passive_enabled() {
            match self.advisory_data(crate::audit::Fetch::Refresh) {
                Ok(data) => self.report_advisories(&data, &snapshot),
                Err(e) => eprintln!("! Can't check advisories: {e:#}"),
            }
        }
        Ok(())
    }

    /// `caravan prune`: install at the snapshot's versions, as `caravan install` does, and write
    /// the snapshot without the old pins that only other machines' records and test-only
    /// leftovers kept (`prune`)
    fn cmd_prune(&self, args: &[String]) -> Result<()> {
        if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
            return Err(unknown_option("prune", o));
        }
        if !args.is_empty() {
            // a usage error, exit 2, as `caravan install Foo` is
            let usage = crate::help::usage(&["prune"]);
            return Err(crate::errors::UsageError(format!("error: caravan prune takes no modules: it rewrites the whole cpanfile.snapshot. Run `caravan prune` alone\n\n{}\n\nFor more information, try '--help'.\n", usage.lines().next().unwrap_or(&usage))).into());
        }
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to prune: run `caravan install` first\n", self.snapshot_name()))?;
        self.prune.set(true);
        self.prefer_latest.set(true);
        self.update_dependencies(self.requirements()?, Some(&snapshot))
    }

    fn update_or_install(&self, snapshot: Option<&Snapshot>, args: &[String]) -> Result<()> {
        // an update asks the git sources it updates for their ref's commit again
        if snapshot.is_some() {
            *self.git_refresh.borrow_mut() = if args.is_empty() {
                GitRefresh::All
            } else {
                let mut names: HashSet<String> = HashSet::new();
                for a in args {
                    let m = a.split_once('@').map_or(a.as_str(), |(m, _)| m);
                    names.insert(m.to_string());
                    if let Some(d) = snapshot.and_then(|s| s.find_module(m)) {
                        names.insert(d.name.clone());
                    }
                }
                GitRefresh::Named(names)
            };
        }
        // the mode in effect before any lookup, the cooldown's prefetch included
        let _ = self.sources();
        let mut requirements = self.requirements()?;

        // caravan update: a module whose lookup asks for another release than its pin
        let repick = |module: &str, exact: bool| {
            self.repick.borrow_mut().get_or_insert_with(Vec::new).push(module.to_string());
            if !exact && snapshot.and_then(|s| s.find_module(module)).is_some() {
                self.repin.borrow_mut().insert(module.to_string());
            }
        };
        // what the walk over the builds ended up asking of each module: the cpanfile's
        // requirement merged with the dependencies' (and their tests', with lock-test-deps)
        let walked = std::cell::RefCell::new(Requirements::default());
        let check = |requirements: &mut Requirements, module: &str, in_args: bool, version: Option<String>| -> Result<()> {
            if module == "perl" {
                return Ok(());
            }
            // the cpanfile's `dist`, `url` or `git` decides the release: CPAN's latest isn't a
            // floor on it (one the pinned build doesn't meet would fail the resolve)
            if version.is_none() {
                let repo = self.repo();
                if self.resolver(&repo, None).pin_for(module).is_some() {
                    return Ok(());
                }
            }
            // an update stays within the cpanfile's range rather than conflicting with it
            // and within what the dependencies ask of the module: the newest release isn't a
            // minimum where one of them rules it out (A needs Foo < 2, and CPAN has Foo 2)
            let range = match &version {
                None => {
                    let mut both = Requirements::default();
                    both.add(module, requirements.get(module).unwrap_or("0"));
                    if let Some(w) = walked.borrow().get(module) {
                        both.add(module, w);
                    }
                    both.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from)
                }
                _ => None,
            };
            // the newest release on CPAN (or the project's mirror) that fits, and that the
            // cooldown allows: which perl it needs is its META's to say, once it's fetched
            let found = self.lookups().newest(module, version.as_deref().or(range.as_deref()), &mut |line| crate::event::say(line));
            let Ok(found) = found else {
                // mirror-only or --cached: CPAN wasn't asked, so it's not "on CPAN"
                let sources = self.sources();
                let place = match (self.index_set().is_some(), self.mirror().filter(|_| sources.mode != crate::sources::Mode::Normal)) {
                    (true, _) => match self.owning_index(module) {
                        Some(name) => format!("on the index {name}, which lists {module}, so no later index or CPAN is asked for it"),
                        None => format!("on {}", self.looked_in(module)),
                    },
                    (false, Some(m)) => format!("on the mirror {}, and {}: CPAN wasn't asked", crate::log::redact_uri(&m), sources.why()),
                    (false, None) => "on CPAN".to_string(),
                };
                if let Err(crate::resolve::picker::Unfit::Unreachable(e)) = &found {
                    bail!("Can't look {module} up: {e}\n");
                }
                if let Some(v) = version {
                    bail!("Can't find {module} ({v}) {place}\n");
                }
                return Ok(());
            };
            let distvname = |distfile: &str| crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(distfile)).distvname;
            let found_dist = distvname(&found.distfile);
            if is_perl_dist(&found_dist) {
                return Ok(());
            }
            let pinned = snapshot.and_then(|s| s.find_module(module));
            // the index the module is pinned to: it owns the module's release, so a
            // package of that release is looked up there too, in a full update as well
            let pin = self.index_set().and_then(|set| set.pin(module)).cloned();
            let pin_url = pin.as_ref().map(|i| i.url.clone());
            if version.is_none() && (in_args || pin_url.is_some()) {
                // a named module the snapshot has at the newest release it can take: say so,
                // rather than finishing with no change listed (Carton #218)
                if pinned.is_some_and(|d| d.name == found_dist) {
                    if in_args {
                        let within = range.as_deref().map(|r| format!(" the cpanfile's {r} allows")).unwrap_or_default();
                        crate::event::say(&format!("{module} is up to date: {found_dist} is the newest release{within}"));
                    }
                    return Ok(());
                }
                // a module with no version of its own (Data::Printer::Common): no requirement
                // on it rules the snapshot's release out, so require a package of the newer
                // release that has one, the dist's main package first (Carton #218)
                if found.version.as_deref().is_none_or(|v| v == "undef")
                    && let Some(d) = pinned
                {
                    let main = d.name.rsplit_once('-').map(|(n, _)| n.replace('-', "::")).unwrap_or_default();
                    let mut packages: Vec<&String> = d.provides.keys().filter(|p| **p != module).collect();
                    packages.sort_by_key(|p| **p != main);
                    let newer = packages.into_iter().find_map(|p| {
                        let f = match &pin_url {
                            // the release the pinned index lists, on that index
                            Some(u) => self.lookups().index(u).ok()?.lookup(p)?,
                            None => self.lookups().newest(p, None, &mut |_| {}).ok()?,
                        };
                        let v = f.version.filter(|v| v != "undef" && distvname(&f.distfile) == found_dist)?;
                        Some((p.clone(), v))
                    });
                    match newer {
                        Some((p, v)) => {
                            requirements.try_add(&p, &v).map_err(|e| anyhow!("The update for {module} ({found_dist}) conflicts with version required in cpanfile for {p}: {}\n", strip_illegal(&e)))?;
                            repick(module, false);
                            // the pinned index owns the release: the package comes from it too
                            if let Some(i) = pin {
                                self.update_pins.borrow_mut().entry(p).or_insert(i);
                            }
                        }
                        None => crate::event::say(&format!("{module} stays at {}: it has no version, and no package of {found_dist} has one to update to", d.name)),

                    }
                    return Ok(());
                }
            }
            // another package of the newest release that a requirement rules out (URI ==
            // 1.76, with URI::Escape reached through Plack: URI-5.40 is URI::Escape's newest):
            // no floor, which would ask for that release; the walk and the engine take the
            // release of the dist that fits
            if version.is_none()
                && requirements.map.iter().any(|(p, want)| {
                    p != module
                        && !want.is_empty()
                        && want != "0"
                        && self.lookups().latest(p).is_some_and(|(f, _)| f.distfile == found.distfile && f.version.as_deref().is_some_and(|v| v != "undef" && !requirements.accepts_module(p, v)))
                })
            {
                return Ok(());
            }
            let dist_version = found.version.unwrap_or_else(|| "0".into());
            let old = requirements.get(module).unwrap_or("0").to_string();
            let exact = version.is_some();
            match version {
                Some(v) => requirements.try_add(module, &v).map_err(|e| {
                    anyhow!("Requested version for {} '{}' conflicts with version required in cpanfile '{}': {}\n", module, v, old, strip_illegal(&e))
                })?,
                None => match requirements.try_add(module, &dist_version) {
                    Err(e) if in_args => bail!("The update for {} '{}' conflicts with version required in cpanfile '{}' {}\n", module, dist_version, old, strip_illegal(&e)),
                    Err(_) => return Ok(()),
                    Ok(()) => {}
                },
            }
            // another release than the pin: re-picked against the floor, though core
            // satisfies it; the pinned one stays with core and isn't fetched
            if pinned.is_none_or(|d| d.name != found_dist) {
                repick(module, exact);
            }
            Ok(())
        };

        if !args.is_empty() {
            for arg in args {
                let (module, version) = match arg.split_once('@') {
                    Some((m, v)) => (m.to_string(), Some(format!("== {v}"))),
                    None => (arg.clone(), None),
                };
                let in_snapshot = snapshot.and_then(|s| s.find_module(&module)).is_some();
                if in_snapshot || requirements.get(&module).is_some() {
                    check(&mut requirements, &module, true, version)?;
                } else {
                    bail!("{module} is not found in cpanfile or cpanfile.snapshot\n");
                }
            }
        } else {
            // every dist the tree reaches through the artifact repository's builds, and the requirements
            // nothing built provides yet
            let walk = |requirements: &Requirements| -> Result<(Vec<String>, Requirements)> {
                let missing = std::cell::RefCell::new(requirements.clone());
                let mut checks: Vec<String> = vec![];
                let repo = self.repo();
                let mut root = requirements.clone();
                let mut resolver = self.resolver(&repo, snapshot);
                // the test-only pins are updated like the others
                if self.test_edges() {
                    self.walk_test_edges(&mut resolver)?;
                }
                resolver.resolve(
                    &mut root,
                    &mut |a, _| {
                        for pkg in a.provides().keys() {
                            missing.borrow_mut().map.remove(pkg);
                        }
                        // a package the dist provides that's pinned to an index: that index has
                        // its releases, whichever package names them
                        let pinned = self.index_set().and_then(|set| a.provides().keys().find(|p| set.pin(p).is_some()).cloned());
                        checks.push(pinned.unwrap_or_else(|| a.package().to_string()));
                    },
                    &mut |m, v, _| missing.borrow_mut().add(m, v),
                )?;
                // a pin left to core on this perl is updated like any other: checked, and
                // re-picked against the floor when there's another release (`repick`)
                if let Some(s) = snapshot {
                    for d in s.dists.iter().filter(|d| resolver.on_core.borrow().contains(&d.name)) {
                        for pkg in d.provides.keys() {
                            missing.borrow_mut().map.remove(pkg);
                        }
                        let main = d.name.rsplit_once('-').map(|(n, _)| n.replace('-', "::")).filter(|m| d.provides.contains_key(m));
                        if let Some(m) = main.or_else(|| d.provides.keys().next().cloned()) {
                            checks.push(m);
                        }
                    }
                }
                *walked.borrow_mut() = root;
                Ok((checks, missing.into_inner()))
            };
            let (mut checks, mut missing) = walk(&requirements)?;
            // an artifact repository without the snapshot's builds (a fresh machine, another perl) stops the walk
            // at the cpanfile's own requirements, and the update would leave every other dist where the
            // snapshot has it: build the snapshot first, then walk the whole tree
            if let Some(s) = snapshot
                && missing.map.keys().any(|m| s.find_module(m).is_some())
            {
                self.install(requirements.clone(), snapshot)?;
                (checks, missing) = walk(&requirements)?;
            }
            // caravan and carton: on the first install, a requirement core satisfies stays with core,
            // as it does on an install with a snapshot (Carton #125), rather than going to CPAN's
            // latest when that's newer than this perl's core; Carmel takes the latest. caravan's
            // update keeps on core what was on core before it: a requirement the
            // snapshot doesn't pin. One pinned from CPAN keeps updating, and naming it
            // (`caravan update Time::Local`) takes CPAN's release.
            {
                let core = self.core();
                missing.map.retain(|m, want| {
                    if snapshot.is_some_and(|s| s.find_module(m).is_some()) {
                        return true;
                    }
                    let Some(v) = core.get(m) else { return true };
                    !Requirement::parse(want).is_ok_and(|r| r.accepts_str(if v.is_empty() { "0" } else { v }))
                });
            }
            checks.extend(missing.map.keys().cloned());
            // under a cooldown, when each release was released, asked all at once
            if self.ctx.settings.cooldown().active() {
                let lookups = self.lookups();
                let wanted = |m: &str, f: &crate::index::Found| self.ctx.settings.cooldown().applies(m, Some(&crate::cooldown::dist_name(&f.distfile)));
                let paths: std::collections::BTreeSet<String> = match self.index_set() {
                    // the main CLI's indexes: each module's latest, from the index that has it
                    Some(_) => checks.iter().filter_map(|m| lookups.latest(m).map(|(f, _)| f).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect(),
                    // the mirrors: the first index that loads, for them all
                    None => {
                        let index = lookups.mirrors.iter().find_map(|m| lookups.mirror_index(m).ok());
                        checks.iter().filter_map(|m| index.as_ref()?.lookup(m).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect()
                    }
                };
                let paths: Vec<String> = paths.into_iter().collect();
                crate::cooldown::prefetch_dates(&self.http, &cache_dir(), &paths);
            }
            for m in checks {
                check(&mut requirements, &m, false, None)?;
            }
        }

        self.update_dependencies(requirements, snapshot)
    }

    fn update_dependencies(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<()> {
        // a lib the rollout would refuse to replace stops it before the build and before the
        // snapshot, checksums and env.json are written
        let local = std::path::absolute("local")?;
        if let Some(dir) = self.ctx.rollout_local.then_some(&local) {
            self.check_rollout_owner(dir)?;
            check_rollout_target(dir)?;
        }
        let graph = self.install(root.clone(), snapshot)?;
        crate::trace::mark(|| "resolved".into());
        let repo = self.repo();
        let arts: Vec<&Artifact> = graph.paths().iter().filter_map(|p| repo.by_path(p)).collect();
        // the main CLI's pure-Perl install: a build of it that compiled XS anyway, built now
        // or reused, is said, and installs as it is
        if self.ctx.pure_perl().on {
            crate::store::warn_compiled(&arts, self.perl().cfg("dlext"));
        }
        // the snapshot, its .sha256 and env.json are written once local/ is
        let mut publication = Publication::default();
        // --frozen lists no changes: the snapshot before is only needed without it
        let before_snapshot = if self.frozen.get() { None } else { self.snapshot().ok().flatten() };
        let before = snapshot_dist_keys(before_snapshot.as_ref());
        let after_snapshot = if self.frozen.get() {
            // the lock is the input; check it, don't rewrite it
            self.check_integrity_only(&arts, snapshot)?;
            None
        } else {
            Some(self.stage_snapshot(&arts, &mut publication)?)
        };
        // what goes on @INC and into local/: the walk over the snapshot as written, which
        // leaves to this perl's core the pins it has newer (the snapshot keeps them)
        let graph = match after_snapshot.as_ref().or(snapshot) {
            Some(s) => self.core_regraph(&graph, s, root)?.unwrap_or(graph),
            _ => graph,
        };
        {
            let perl = crate::perl::dotted(&self.perl().version);
            if let Some(s) = after_snapshot.as_ref().or(snapshot) {
                for d in s.dists.iter().filter(|d| self.on_core.borrow().contains(&d.name)) {
                    let (module, core_v) = self.core_in_place(d);
                    // core's the same version: nothing worth saying
                    let v = |s: &str| Version::parse(if s.is_empty() { "0" } else { s }).unwrap_or_else(Version::zero);
                    let pinned = d.provides.get(&module).cloned().flatten().unwrap_or_default();
                    if v(&core_v) > v(&pinned) {
                        crate::event::say(&format!("Using core {module} {core_v} (perl {perl}) in place of the pinned {}", d.name));
                    }
                }
            }
        }
        // @INC gets only what's needed at run time; the snapshot pins everything
        let on_inc = self.runtime_set(&graph)?;
        let runtime: Vec<&Artifact> = on_inc.iter().filter_map(|p| repo.by_path(p)).collect();
        if !self.frozen.get() {
            // what this run adds to the snapshot, or moves to another release: a pin from
            // before stays quiet, so a no-op install doesn't repeat it
            let had: HashSet<&str> = before.iter().map(|(d, _)| d.as_str()).collect();
            note_dev_releases(&graph, |name| !had.contains(name));
        }
        // the main CLI's summary, said once the rollout into local/ and the snapshot
        // are done, so a failed rollout doesn't follow "Installed N dists"
        let summary = {
            // after the snapshot: env.json records its hash
            self.stage_env(&runtime, &mut publication)?;
            // what the snapshot now holds (test pins kept); --frozen leaves it as it
            // was, so there's no change to list (a dist the cpanfile dropped just isn't installed)
            let changes = if self.frozen.get() {
                vec![]
            } else {
                let mut after = snapshot_dist_keys(after_snapshot.as_ref());
                after.sort();
                // the dists of the cpanfile's own requirements, before and after
                let direct: HashSet<String> = self
                    .requirements()?
                    .map
                    .keys()
                    .flat_map(|m| [&before_snapshot, &after_snapshot].into_iter().flatten().filter_map(move |s| s.find_module(m).map(|d| d.name.clone())))
                    .collect();
                let mut changes = dist_changes(&before, &after, &direct);
                self.mark_unselected_features(&graph, &mut changes)?;
                changes
            };
            let built = self.built.get();
            Some((arts.len(), runtime.len(), built, changes))
        };
        *self.on_inc.borrow_mut() = on_inc;
        drop(repo);
        // the main CLI copies the runtime phase only, unless --with-test / --with-develop
        let runtime = self.deploy_set(&graph)?;
        // local/ was rolled out before, from this cpanfile (another cpanfile's stays as it is)
        let sync_local = {
            let p = self.ctx.project();
            p.default && Path::new("local/.carmel").exists() || rolled_out_for(&p, &local)
        };
        if self.ctx.rollout_local {
            self.rollout_into(local, &runtime, false)?;
        } else if sync_local {
            // local/ was rolled out before: keep it in sync (Carmel #93)
            self.rollout_into(local, &runtime, false)?;
        }
        publication.publish()?;
        crate::trace::mark(|| "snapshot and env.json written".into());
        if let Some((dists, runtime, built, changes)) = summary {
            // the rollout's time counts
            let secs = self.started.elapsed().as_secs_f64();
            let file = self.snapshot_path().file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let prune = self.prune.get().then_some(file.as_str());
            self.report(&crate::event::Event::Summary { dists, runtime, built, secs, changes: &changes, pure_perl: self.ctx.pure_perl().on, prune });
        }
        self.report_copied();
        Ok(())
    }

    /// The main CLI's install summary: a dist added or changed in the snapshot only for a
    /// cpanfile feature the install didn't select (so not on @INC) says which, as
    /// `+ Cpanel-JSON-XS 4.86 (feature json, not selected)`
    fn mark_unselected_features(&self, graph: &ResolvedGraph, changes: &mut [crate::event::Change]) -> Result<()> {
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        if left_out.is_empty() || changes.is_empty() {
            return Ok(());
        }
        let on_inc: HashSet<PathBuf> = self.runtime_set(graph)?.into_iter().collect();
        for f in &left_out {
            let others: Vec<String> = left_out.iter().filter(|n| *n != f).cloned().collect();
            let reqs = self.requirements_without(&[], &others)?;
            for p in graph.runtime_closure(|m| reqs.map.contains_key(m)).into_iter().filter(|p| !on_inc.contains(p)) {
                let Some(file) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                let (name, _) = split_distvname(&file);
                if let Some(c) = changes.iter_mut().find(|c| c.name == name && c.new.is_some() && c.feature.is_none()) {
                    c.feature = Some(f.clone());
                }
            }
        }
        Ok(())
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

    fn install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        let graph = self.resolve_and_build(root, snapshot, None)?;
        {
            // before anything is written (MySetup, snapshot, local/)
            let arts: Vec<&Artifact> = graph.artifacts().map(|(a, _)| a).collect();
            self.locked_hashes(&arts)?;
            self.check_signatures(&arts)?;
        }
        Ok(graph)
    }

    /// Resolve `root` to a graph of builds: one run of the resolver, which walks the
    /// requirements over its sources (the engine's picks so far, the snapshot, the cpanfile's
    /// pins, the artifact repository) and hands what no build satisfies to the engine, which
    /// picks releases from the rest (the snapshot's pins, the mirrors, MetaDB, MetaCPAN) and
    /// builds them, seeing every requirement and pick of the walk. The walk then goes on
    /// through the new builds, and asks again for what they need that isn't built, until
    /// nothing is missing or the engine couldn't build what it was asked for.
    /// `test_deps`: `root` is the extra requirements `caravan test-deps` puts on @INC, with
    /// whose tests ask for each module (no "latest" floor, no Using lines).
    fn resolve_and_build(&self, root: Requirements, snapshot: Option<&Snapshot>, test_deps: Option<&HashMap<String, String>>) -> Result<ResolvedGraph> {
        let root_why = test_deps;
        let test_deps = test_deps.is_some();
        self.resolve_git_pins()?;
        if !test_deps {
            self.check_vendor_cache(snapshot, &root)?;
        }
        let mirror = self.mirror();
        // `caravan run --with` in a project, and caravan test-deps: the project's versions, which
        // they keep
        let constraints: Vec<Constraint> = self.locked().map(|l| l.constraints()).unwrap_or_default();
        let mut builder: Option<Builder> = None;
        // what the engine built or reused so far: its picks
        let mut picked: Option<HashSet<PathBuf>> = None;
        // what the engine was already asked for: (module, requirement)
        let mut asked: HashSet<(String, String)> = HashSet::new();
        if let Some(s) = snapshot {
            self.repo().preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        // one list of sources for the run: the walk asks it for builds, the engine's tasks
        // for the releases of what's missing
        let picker = self.picker(snapshot, mirror.as_deref(), false, !test_deps);
        loop {
            let (artifacts, missing, graph, merged, pins) = {
                let mut merged = root.clone();
                let mut missing = Requirements::default();
                let mut artifacts = vec![];
                let repo = self.repo();
                // new requirements (all of them, without a snapshot) resolve to the latest (Carmel #65)
                let mut resolver = self.resolver(&repo, snapshot);
                resolver.picked = picked.as_ref();
                resolver.constraints = constraints.clone();
                if let Some(why) = root_why {
                    resolver.root_why = why.clone();
                } else if self.test_edges() {
                    self.walk_test_edges(&mut resolver)?;
                }
                resolver.picker = &picker;
                resolver.latest = self.prefer_latest.get() && !self.frozen.get() && !test_deps;
                resolver.resolve(
                    &mut merged,
                    &mut |a, _| artifacts.push(a.path.clone()),
                    &mut |m, v, _| missing.add(m, v),
                )?;
                let pins = resolver.unbuilt_pins.take();
                *self.test_asked.borrow_mut() = resolver.test_asked.take();
                *self.on_core.borrow_mut() = resolver.on_core.take();
                let rec = resolver.graph.into_inner();
                (artifacts, missing, ResolvedGraph { repo: repo.clone(), rec }, merged, pins)
            };
            // a build the walk took that needs a newer perl than the cpanfile's: listed with
            // the engine's, should the run stop; else the snapshot check says so
            if let Some(min) = self.perl_ceiling().filter(|_| !test_deps) {
                let repo = self.repo();
                let arts: Vec<&Artifact> = artifacts.iter().filter_map(|p| repo.by_path(p)).collect();
                *self.walk_too_new.borrow_mut() = too_new_for_perl(&arts, &min).into_iter().map(|(a, want)| (a.distname(), self.artifact_too_new(a, want))).collect();
            }
            if missing.map.is_empty() {
                return Ok(graph);
            }
            let keys: Vec<String> = missing.map.keys().cloned().collect();
            // what the engine hasn't been asked for yet; when there's none, it couldn't build
            // what's missing
            let new: Requirements = Requirements { map: missing.map.iter().filter(|(m, v)| !asked.contains(&((*m).clone(), (*v).clone()))).map(|(m, v)| (m.clone(), v.clone())).collect() };
            let stalled = new.map.is_empty();
            if test_deps {
                if stalled {
                    bail!("! Couldn't build test dependencies: {}\n{}", keys.join(", "), self.unexplained_fetch_failures(&Requirements::default()).concat());
                }
                println!("Building test dependencies: {}", keys.join(", "));
            } else if self.frozen.get()
                && let Some(s) = snapshot
            {
                let new: Vec<&str> = keys.iter().map(String::as_str).filter(|m| s.find_module(m).is_none()).collect();
                if !new.is_empty() {
                    bail!("{} not in cpanfile.snapshot, and --frozen installs only what it pins. Run `caravan install` without --frozen to update the snapshot\n", new.join(", "));
                }
            }
            if !test_deps && stalled {
                // the causes first: a module nothing can satisfy, before the dists that didn't
                // build (one waiting on it shows up as "failed to build" too)
                let mut lines: Vec<String> = missing
                    .map
                    .iter()
                    .map(|(m, v)| {
                        // and why it wants an older release than the latest
                        let why: String = constraints.iter().filter(|c| &c.module == m).map(|c| format!("  {}: {}\n", show_req(&c.req), c.why)).collect();
                        // lock-test-deps: whose tests it's for
                        let tests: String = self.test_asked.borrow().get(m).map(|dists| format!("  {m} is needed by the tests of {} (lock-test-deps = true pins what the dependencies' tests need)\n", dists.join(", "))).unwrap_or_default();
                        let said = self.explain_missing(m, v, mirror.as_deref());
                        if said.is_empty() { said } else { said + &why + &tests }
                    })
                    .collect();
                // caravan run --with: a module the project's versions narrow, which says what to do
                let hint = self.locked().map(|l| &l.held).filter(|h| constraints.iter().any(|c| missing.map.contains_key(&c.module) && h.is_snapshot(&c.why))).map(|h| format!("{}\n", h.hint));
                // the releases that need a newer perl than the cpanfile's, all at once: what
                // a dependency of them is for shows as "wasn't built" below
                lines.retain(|l| !l.is_empty());
                lines.extend(self.explain_perl_too_new_releases());
                // a dependency the engine found whose archive didn't download (the walk's
                // missing modules say only that what they need failed): its cause, once
                lines.extend(self.unexplained_fetch_failures(&missing));
                lines.sort_by_key(|l| {
                    if l.contains(" wasn't built: ") {
                        2
                    } else if l.contains(" failed to build\n") || l.contains(" didn't install\n") || l.contains(": its tests failed") {
                        1
                    } else {
                        0
                    }
                });
                lines.extend(hint);
                // --frozen and a dist that asks, when it's configured, for a module the
                // snapshot doesn't pin (Carton #252), where no error above says so
                for (dist, deps) in self.bailed.borrow().iter() {
                    let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                    if let Some(e) = self.explain_frozen_unpinned(dist, &deps).filter(|e| !lines.contains(e)) {
                        lines.push(e);
                    }
                }
                let said = lines.concat();
                bail!("{said}{}", crate::pause::install_note(&said));
            }
            asked.extend(new.map.iter().map(|(m, v)| (m.clone(), v.clone())));
            let b = match &mut builder {
                Some(b) => b,
                None => builder.insert(self.builder(snapshot, mirror.clone(), false, picker.clone())?),
            };
            // the snapshot's release for each module the walk found pinned and unbuilt
            picker.pin_releases(pins);
            // the engine sees what the walk merged and picked: one version of a module for
            // every requirer, and the walk's builds reused as they are
            b.engine.seed(&merged, graph.picks());
            picked = Some(self.run_builder(b, self.targets(&new)).into_iter().collect());
        }
    }

    // ---- outputs --------------------------------------------------------------------

    /// The snapshot of `artifacts` (with the other platforms' pins it keeps) and
    /// its .sha256, staged in `publication`; the snapshot, for what changed
    fn stage_snapshot(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<Snapshot> {
        check_one_release_each(artifacts, self.core())?;
        let mut snap = Snapshot::new();
        for a in artifacts {
            snap.add(SnapshotDist {
                name: a.distname(),
                pathname: a.pathname().to_string(),
                provides: a.provides().clone(),
                requirements: a.requirements().map,
                git: self.snapshot_git_source(a),
            });
        }
        let mut kept = self.keep_core_pins(&mut snap);
        kept.extend(self.keep_other_platform_pins(&mut snap));
        kept.extend(self.keep_test_orphans(&mut snap));
        check_kept_one_release_each(&snap)?;
        // a release that needs a newer perl than the cpanfile allows breaks the snapshot
        // there: the snapshot as it's written, the pins it keeps from the old one included
        if let Some(min) = self.min_perl() {
            let too_new: Vec<TooNew> = snap.dists.iter().filter_map(|d| self.snapshot_dist_too_new(d, &min)).collect();
            if !too_new.is_empty() {
                bail!("cpanfile.snapshot isn't written: {}", perl_too_new_error(&min, &too_new));
            }
        }
        self.stage_integrity(artifacts, &kept, publication)?;
        publication.add(self.snapshot_path(), snap.emit());
        publication.through_links.push(self.snapshot_path());
        Ok(snap)
    }

    /// What the snapshot records for a build from git: its repository (credentials
    /// masked), the ref the cpanfile asks for it at, and the commit. None for a build an
    /// older caravan made, which didn't record its commit.
    fn snapshot_git_source(&self, a: &Artifact) -> Option<crate::snapshot::GitSource> {
        let (url, built_ref) = a.git()?;
        let rev = a.git_rev()?.to_string();
        // the ref of the cpanfile's source for it: one build serves every ref naming its commit
        let cf = self.cpanfile().ok();
        let git_ref = match cf.as_ref().and_then(|cf| cf.options.iter().find(|(m, o)| o.git.as_deref() == Some(url) && a.provides_pkg(m))) {
            Some((_, o)) => o.git_ref.clone(),
            None => built_ref.map(str::to_string),
        };
        Some(crate::snapshot::GitSource { url: crate::log::mask_uri_passwords(url), git_ref, rev })
    }

    /// The old snapshot's dists the walk reached and left to this perl's core (`on_core`),
    /// and what they require from it in turn: the snapshot is for the perls that need them
    /// too. Returns the kept pathnames.
    fn keep_core_pins(&self, snap: &mut Snapshot) -> Vec<String> {
        let on_core = self.on_core.borrow();
        if on_core.is_empty() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let mut kept = vec![];
        let mut wants = vec![];
        let left: Vec<&SnapshotDist> = old.dists.iter().filter(|d| on_core.contains(&d.name) && !snap.dists.iter().any(|n| n.name == d.name)).collect();
        for d in left {
            wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
            snap.add(d.clone());
            kept.push(d.pathname.clone());
        }
        let candidates = old_candidates(&old, snap);
        kept.extend(keep_reached(candidates, wants, snap));
        kept
    }

    /// A dist left to core: its module (the one named after it, else its first) and core's
    /// version of it
    fn core_in_place(&self, d: &SnapshotDist) -> (String, String) {
        let main = crate::context::dist_name(&d.name).replace('-', "::");
        let module = if d.provides.contains_key(&main) { main } else { d.provides.keys().next().cloned().unwrap_or_default() };
        let core_v = self.running_core().get(&module).cloned().unwrap_or_default();
        (module, core_v)
    }

    /// The walk again over `snap` as it's written, when a dist the install's walk built is
    /// one this perl's core is used in place of (a pin this run added): the graph for @INC
    /// and local/, which leaves those to core. None when there's none.
    fn core_regraph(&self, graph: &ResolvedGraph, snap: &Snapshot, mut root: Requirements) -> Result<Option<ResolvedGraph>> {
        // the update's picks are made: what goes on @INC leaves them to core like any pin
        *self.repick.borrow_mut() = None;
        self.repin.borrow_mut().clear();
        let subst = self.core_substitutes(snap);
        let repo = self.repo();
        if !graph.paths().iter().filter_map(|p| repo.by_path(p)).any(|a| subst.contains_key(&a.distname())) {
            return Ok(None);
        }
        let resolver = self.resolver(&repo, Some(snap));
        let mut missing = false;
        resolver.resolve(&mut root, &mut |_, _| {}, &mut |_, _, _| missing = true)?;
        if missing {
            return Ok(None);
        }
        *self.on_core.borrow_mut() = resolver.on_core.take();
        let rec = resolver.graph.into_inner();
        Ok(Some(ResolvedGraph { repo: repo.clone(), rec }))
    }

    /// The old snapshot's entries that another OS or perl needs: a dist's prereqs can
    /// depend on them (dynamic_config: File::HomeDir needs Mac::SystemDirectory on macOS only),
    /// so this machine doesn't reach them, and writing only what it resolved would drop them.
    /// Kept are the old entries reached through the requirements the old snapshot recorded for
    /// the dists this snapshot still has, and through theirs in turn. Old and new are matched by
    /// distribution name. At the same release, the dist keeps the union of both machines'
    /// requirements, so the edges outlast the next run. At another release, it keeps the old
    /// release's requirements on modules the new build doesn't require at all
    /// (IO-Socket-SSL-2.100 keeps 2.099's on Mozilla::CA), never one on perl. A requirement
    /// the cpanfile dropped lets them go.
    /// What the cpanfile requires when evaluated as another OS (`$^O` branches) reaches them too.
    /// Install plans from each build's own MYMETA, so the union adds nothing there. An edge
    /// this machine has too (the same requirement, from the same dist or the cpanfile) keeps
    /// nothing: this run resolved it, and an old entry it left out is one that's now on core
    /// (`caravan update Time::Local@1.30` drops the 1.31 pin). Neither does an edge another
    /// release carries over on a module this machine requires and doesn't pin. With
    /// `caravan prune`, only the cpanfile's other-OS requirements keep anything.
    /// Returns the kept pathnames.
    fn keep_other_platform_pins(&self, snap: &mut Snapshot) -> Vec<String> {
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let mut wants: Vec<(String, String)> = vec![];
        if !self.prune.get() {
            // what this machine's builds require, before the union below
            let here: HashMap<String, BTreeMap<String, String>> = snap.dists.iter().map(|n| (n.name.clone(), n.requirements.clone())).collect();
            // a module this machine requires and doesn't pin is left to core: a carried edge
            // doesn't bring its pin back. The cpanfile is evaluated only for such a module.
            // (with lock-test-deps, what their tests require too)
            let test_asked = self.test_asked.borrow();
            let required: HashSet<&String> = here.values().flat_map(|r| r.keys()).chain(test_asked.keys()).collect();
            let cpanfile: std::cell::OnceCell<HashSet<String>> = std::cell::OnceCell::new();
            let on_core = |m: &String| {
                snap.find_module(m).is_none()
                    && (required.contains(m)
                        || cpanfile
                            .get_or_init(|| {
                                let osname = self.perl().cfg("osname");
                                self.current_by_os().iter().filter(|(o, _)| o == osname).flat_map(|(_, r)| r).map(|(m, _)| m.clone()).collect()
                            })
                            .contains(m))
            };
            // nor one the new snapshot's pin doesn't satisfy, which would contradict it
            let fits = |m: &String, r: &str| snap.find_module(m).is_none_or(|p| p.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)));
            let old_by_name: HashMap<String, &SnapshotDist> = old.dists.iter().map(|d| (crate::context::dist_name(&d.name), d)).collect();
            let mut carried: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
            for n in snap.dists.iter() {
                let Some(d) = old_by_name.get(&crate::context::dist_name(&n.name)).filter(|d| d.name != n.name) else { continue };
                let edges: Vec<(String, String)> = d.requirements.iter().filter(|(m, r)| *m != "perl" && !n.requirements.contains_key(*m) && fits(m, r) && !on_core(m)).map(|(m, r)| (m.clone(), r.clone())).collect();
                if !edges.is_empty() {
                    carried.insert(n.name.clone(), edges);
                }
            }
            // a dist both have keeps what either machine recorded, so the edges last
            for n in snap.dists.iter_mut() {
                if let Some(edges) = carried.remove(&n.name) {
                    wants.extend(edges.iter().cloned());
                    n.requirements.extend(edges);
                } else if let Some(d) = old.dists.iter().find(|d| d.name == n.name) {
                    for (m, r) in &d.requirements {
                        let merged = match n.requirements.get(m) {
                            Some(cur) => crate::requirements::merge_strings(cur, r),
                            None => r.clone(),
                        };
                        n.requirements.insert(m.clone(), merged);
                    }
                }
            }
            // the edges another machine recorded for the dists both snapshots have at the same release
            wants.extend(old.dists.iter().filter_map(|d| Some((d, here.get(&d.name)?))).flat_map(|(d, own)| d.requirements.iter().filter(|(m, r)| own.get(*m) != Some(*r)).map(|(m, r)| (m.clone(), r.clone()))));
        }
        let candidates = old_candidates(&old, snap);
        if candidates.is_empty() {
            return vec![];
        }
        // and what the cpanfile requires on another OS: `if ($^O eq 'MSWin32') { requires ... }`
        wants.extend(self.other_os_requirements());
        keep_reached(candidates, wants, snap)
    }

    /// The cpanfile's requires (runtime, test and develop, every feature's, as `requirements`)
    /// when perl runs it on the OSes other than this one (darwin, linux, MSWin32): what a
    /// cpanfile that branches on `$^O` asks for elsewhere. One perl evaluates them all. Not
    /// what it requires here as well: this machine resolved those.
    fn other_os_requirements(&self) -> Vec<(String, String)> {
        let here = self.perl().cfg("osname");
        let evals = self.current_by_os();
        let own: HashSet<&(String, String)> = evals.iter().filter(|(o, _)| o == here).flat_map(|(_, r)| r).collect();
        evals.iter().filter(|(o, _)| o != here).flat_map(|(_, r)| r).filter(|w| !own.contains(w)).cloned().collect()
    }

    /// `requirements_by_os` of the cpanfile as it is now, evaluated once
    fn current_by_os(&self) -> &[OsRequirements] {
        self.by_os.get_or_init(|| self.requirements_by_os(&self.cpanfile_path()))
    }

    /// What the cpanfile at `path` requires (runtime, test and develop, every feature's) on
    /// each OS: this one first, then the others of darwin, linux and MSWin32. One perl
    /// evaluates them all; an OS whose evaluation fails is left out.
    fn requirements_by_os(&self, path: &Path) -> Vec<OsRequirements> {
        let perl = self.perl();
        let here = perl.cfg("osname");
        let os: Vec<&str> = std::iter::once(here).chain(["darwin", "linux", "MSWin32"].into_iter().filter(|o| *o != here)).collect();
        let Ok(evals) = CpanFile::load_for_os(path, &perl.path, &os) else { return vec![] };
        let requires = |cf: &CpanFile| -> Vec<(String, String)> {
            let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).collect();
            // a conflict here is this OS's too, and reported where it's resolved
            let Ok(prereqs) = cf.prereqs_with(&feats) else { return vec![] };
            ["runtime", "test", "develop"].into_iter().filter_map(|phase| prereqs.get(phase, "requires")).flat_map(|m| m.iter().map(|(m, r)| (m.clone(), r.clone()))).collect()
        };
        evals.iter().map(|(o, cf)| (o.clone(), requires(cf))).collect()
    }

    /// lock-test-deps: the old snapshot's test-only entries that another OS needs. A
    /// dist's test requirements can depend on the OS, no entry records a test edge, and this
    /// machine's walk doesn't reach them, so nothing else would keep them.
    ///
    /// They're among the old snapshot's orphans: the entries nothing reaches, starting from
    /// what the cpanfile requires on any OS and following the requirements the old snapshot
    /// records. Those are the test-only entries: this OS's, another's, and ones nothing needs
    /// any more, which can't be told apart. An orphan this run didn't pin is kept, with
    /// what it requires, unless the new snapshot has another release of one of its modules.
    /// A requirement `caravan add` or `caravan remove` just took out of the cpanfile still counts
    /// as reaching what it reached, so the dists it leaves behind go; after a cpanfile
    /// edited by hand they stay. A removed dependency's test-only pins are orphans either way.
    /// They all stay until `caravan prune`, which keeps no orphan: the other OS pins
    /// its own again on its next install. Returns the kept pathnames.
    fn keep_test_orphans(&self, snap: &mut Snapshot) -> Vec<String> {
        if !self.ctx.lock_test_deps() || self.prune.get() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let candidates = old_candidates(&old, snap);
        if candidates.is_empty() {
            return vec![];
        }
        // what the cpanfile reaches in the old snapshot, on any OS
        let mut todo: Vec<String> = self.current_by_os().iter().flat_map(|(_, r)| r).map(|(m, _)| m.clone()).collect();
        todo.extend(self.cpanfile_before.borrow().iter().cloned());
        let mut reached: HashSet<&str> = HashSet::new();
        while let Some(m) = todo.pop() {
            if let Some(d) = old.find_module(&m)
                && reached.insert(d.name.as_str())
            {
                todo.extend(d.requirements.keys().cloned());
            }
        }
        let mut kept = vec![];
        let mut wants = vec![];
        let mut rest = vec![];
        for d in candidates {
            if reached.contains(d.name.as_str()) || d.provides.keys().any(|p| snap.find_module(p).is_some()) {
                rest.push(d);
                continue;
            }
            wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
            snap.add(d.clone());
            kept.push(d.pathname.clone());
        }
        kept.extend(keep_reached(rest, wants, snap));
        kept
    }

    /// The main CLI: `.caravan/env.json` and Caravan/Setup.pm for these runtime artifacts,
    /// staged in `publication` after the snapshot, whose hash env.json records
    fn stage_env(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<()> {
        let inc: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_libs()).map(|p| p.display().to_string()).collect();
        let path: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_paths()).map(|p| p.display().to_string()).collect();
        // two dists on @INC with the same file: the first one's is loaded (Carton #293); said
        // when @INC changes, not at every install
        let last_inc = crate::project_state::read_env(&self.ctx).map(|e| e["inc"].clone());
        if last_inc.as_ref().and_then(|v| v.as_array()).is_none_or(|v| v.iter().filter_map(|s| s.as_str()).ne(inc.iter().map(String::as_str))) {
            let dirs: Vec<&Path> = artifacts.iter().map(|a| a.path.as_path()).collect();
            let manifests: Vec<crate::store::Manifest> = dirs.iter().map(|d| crate::store::Manifest::load(d).unwrap_or_default()).collect();
            crate::store::warn_clashes(&dirs, &manifests, false);
        }
        // caravan exec/run: PERL5LIB, PATH, and the site dirs Caravan::Isolate hides
        let perl = self.perl();
        let hide = perl.hidden_inc(self.core_names());
        let hide: Vec<&str> = hide.iter().map(String::as_str).collect();
        // the perl it was built for (exec warns when it would run another), and the cpanfile's
        // `requires 'perl'` (null: none), so exec and run pick the same perl without
        // evaluating the cpanfile while env.json's inputs match
        let built_with = serde_json::json!({"path": perl.path.display().to_string(), "version": perl.cfg("version"), "archname": perl.archname, "requires": self.cpanfile()?.requires_perl()});
        let (features, features_from) = self.selected_features_from()?;
        // what it was installed from, so `caravan run` knows when to install again:
        // the snapshot this install publishes, or the one there (--frozen)
        let inputs = crate::project_state::inputs_with(&self.ctx, publication.get(&self.snapshot_path()));
        // pure-Perl builds or not: `caravan run` installs again when what's inherited changes,
        // and a choice made on the command line is kept by the next add, update or run
        let pp = self.ctx.pure_perl();
        let json = serde_json::json!({"version": crate::project_state::ENV_VERSION, "inc": inc, "path": path, "base": cwd().display().to_string(), "hide_inc": hide, "perl": built_with, "features": features, "features_from": features_from, "pure_perl": pp.on, "pure_perl_from": pp.from, "lock_test_deps": self.ctx.lock_test_deps(), "inputs": inputs});
        // this cpanfile's own: another's install leaves it alone
        let state = self.ctx.project().state;
        // env.json last: what `caravan exec` reads, so the install is visible only when complete
        publication.add(state.join("Caravan/Setup.pm"), setup_pm_text(&inc, &hide, perl.cfg("version")));
        publication.add(state.join("env.json"), json.to_string());
        Ok(())
    }

    /// A recipe file (distroprefs) that doesn't parse is an error
    fn check_prefs(&self) -> Result<()> {
        crate::distroprefs::for_project(self.prefs_root().as_deref(), Some(self.ctx.distroprefs()), &self.ctx.settings).check().map_err(|e| anyhow!("{e}\n"))
    }

    fn cmd_list(&self) -> Result<()> {
        let g = self.graph()?;
        let mut list: Vec<&Artifact> = g.artifacts().map(|(a, _)| a).collect();
        list.sort_by(|a, b| a.package().cmp(b.package()));
        for a in list {
            println!("{} ({})", a.package(), a.version_str());
        }
        // a pin this perl's core is used in place of
        if let Some(s) = self.snapshot()? {
            for d in s.dists.iter().filter(|d| self.on_core.borrow().contains(&d.name)) {
                let (module, core_v) = self.core_in_place(d);
                println!("{module} ({core_v}, core; cpanfile.snapshot pins {})", d.name);
            }
        }
        Ok(())
    }

    fn cmd_tree(&self) -> Result<()> {
        let g = self.graph()?;
        print_tree(&g, &g.root_nodes());
        Ok(())
    }

    /// `caravan tree [Module]`, `caravan tree --invert Module`
    fn cmd_tree_args(&self, args: &[String]) -> Result<()> {
        let invert = args.iter().any(|a| a == "-i" || a == "--invert");
        let module = args.iter().find(|a| !a.starts_with('-')).cloned();
        match (module, invert) {
            (None, true) => bail!("Usage: caravan tree --invert Module\n"),
            (None, false) => self.cmd_tree(),
            (Some(m), false) => self.cmd_subtree(&m),
            (Some(m), true) => self.cmd_tree_invert(&m),
        }
    }

    /// The part of the tree under the first dist that provides `module`.
    fn cmd_subtree(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(i) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies\n");
        };
        print_tree(&g, &[i]);
        Ok(())
    }

    /// Who requires `module`: the dists whose requirements (any phase) name one of its
    /// dist's packages, up to the cpanfile. Every path, not only the first the tree takes.
    fn cmd_tree_invert(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(target) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies\n");
        };
        // requirers of node i: (node or None for the cpanfile, the module asked for, its
        // requirement); a dist once, by the first of its requirements that i satisfied
        let requirers = |i: usize| -> Vec<(Option<usize>, &str, &str)> {
            let mut v: Vec<(Option<usize>, &str, &str)> = g.rec.roots.iter().filter(|e| e.to == Some(i)).map(|e| (None, e.module.as_str(), e.req.as_str())).collect();
            for (j, edges) in g.rec.edges.iter().enumerate() {
                if let Some(e) = edges.iter().find(|e| e.to == Some(i) && j != i) {
                    v.push((Some(j), &e.module, &e.req));
                }
            }
            v
        };
        // as cargo tree -i: a dist's requirers are shown the first time it appears; later
        // appearances end in (*)
        fn walk<'g>(i: usize, depth: usize, g: &'g ResolvedGraph, requirers: &dyn Fn(usize) -> Vec<(Option<usize>, &'g str, &'g str)>, shown: &mut HashSet<usize>) {
            shown.insert(i);
            for (who, m, r) in requirers(i) {
                let pad = " ".repeat(depth);
                let req = if matches!(r.trim(), "" | "0") { String::new() } else { format!(" {}", show_req(r)) };
                match who {
                    None => println!("{pad}the cpanfile (requires {m}{req})"),
                    Some(j) => {
                        let a = g.artifact(j);
                        if shown.contains(&j) {
                            println!("{pad}{} ({}) (requires {m}{req}) (*)", a.package(), a.version_str());
                        } else {
                            println!("{pad}{} ({}) (requires {m}{req})", a.package(), a.version_str());
                            walk(j, depth + 1, g, requirers, shown);
                        }
                    }
                }
            }
        }
        let a = g.artifact(target);
        println!("{} ({})", a.package(), a.version_str());
        walk(target, 1, &g, &requirers, &mut HashSet::new());
        Ok(())
    }

    fn artifact_for(&self, module: &str) -> Result<PathBuf> {
        let g = self.graph()?;
        g.find(module)
            .map(|i| g.rec.nodes[i].0.clone())
            .ok_or_else(|| anyhow!("Can't find a module named '{module}' in the cpanfile dependencies\n"))
    }

    /// `look`: a shell in the build directory of the pinned build that provides `module`.
    /// The main CLI says where first.
    fn cmd_look(&self, module: Option<&str>) -> Result<()> {
        let module = module.ok_or_else(|| anyhow!("Usage: caravan look Module\n"))?;
        let shell = crate::platform::user_shell().ok_or_else(|| anyhow!("SHELL isn't set: caravan look opens a shell in the build directory"))?;
        let dir = self.artifact_for(module)?;
        eprintln!("Entering {} with {shell}", dir.display());
        crate::platform::run_interactive(std::process::Command::new(&shell).current_dir(&dir)).map_err(|e| anyhow!("can't run {shell}: {e}"))?;
        Ok(())
    }

    /// An event after the engine's run, rendered as the run's are (the main CLI: the
    /// status line's summary)
    fn report(&self, ev: &crate::event::Event) {
        crate::event::report(ev);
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

fn is_perl_dist(distvname: &str) -> bool {
    let Some(rest) = distvname.strip_prefix("perl-5.") else { return false };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A developer release, as CPAN::DistnameInfo's maturity reads the name: `-TRIAL`, or an
/// underscore in the version (Foo-1.23_01)
fn is_dev_release(distvname: &str) -> bool {
    distvname.contains("-TRIAL") || distvname.rsplit_once('-').is_some_and(|(_, v)| v.contains('_'))
}

/// The main CLI: a note for each exact `== V` requirement (the cpanfile's, `caravan add
/// Foo@V`'s and `caravan update Foo@V`'s, or a dist's) that resolved to a developer release
/// `new` says this run brought into the snapshot, once per module. MetaCPAN, as cpanm asks
/// it, counts them for `== V` (Time::Local 1.31 to 1.34 are TRIALs only); cpanm and Carmel
/// take one silently.
fn note_dev_releases(graph: &ResolvedGraph, new: impl Fn(&str) -> bool) {
    let mut seen = HashSet::new();
    for e in graph.rec.roots.iter().chain(graph.rec.edges.iter().flatten()) {
        let Some(i) = e.to else { continue };
        if !is_exact(&e.req) || !seen.insert(e.module.as_str()) {
            continue;
        }
        let a = graph.artifact(i);
        let name = a.distname();
        if is_dev_release(&name) && new(&name) {
            crate::event::say(&format!("{} {} is a developer release: using {name}", e.module, a.version_str_for(&e.module)));
        }
    }
}

/// The line naming the modules of the cpanfile's `recommends` and `suggests` an install skipped
fn optional_note(recommends: &BTreeSet<&str>, suggests: &BTreeSet<&str>) -> Option<String> {
    let rels: Vec<(&str, &BTreeSet<&str>)> = [("recommends", recommends), ("suggests", suggests)].into_iter().filter(|(_, m)| !m.is_empty()).collect();
    if rels.is_empty() {
        return None;
    }
    let named: Vec<String> = rels.iter().map(|(rel, m)| format!("{rel} {}", m.iter().copied().collect::<Vec<_>>().join(", "))).collect();
    let lines: Vec<String> = rels.iter().map(|(rel, _)| format!("`{rel}`")).collect();
    Some(format!("Skipped the cpanfile's {}. {}", named.join("; "), optional_advice(&lines.join(" and "))))
}

/// How to have caravan install take what a cpanfile's `recommends` or `suggests` lines name
pub(crate) fn optional_advice(lines: &str) -> String {
    format!("To install them, change the {lines} lines to `requires`, inside a cpanfile `feature` if they're optional")
}

/// `== V` alone, not part of a range
fn is_exact(req: &str) -> bool {
    req.trim().strip_prefix("==").is_some_and(|v| !v.contains(','))
}

pub(crate) fn strip_illegal(e: &str) -> String {
    e.split_once(": ").map(|(_, r)| r.to_string()).unwrap_or_else(|| e.to_string())
}

/// package -> (version, pathname). The last dist with a package wins, as Carton::Index
/// (Carton's and Carmel's --mirror-index) has it
fn snapshot_packages(s: &Snapshot) -> BTreeMap<String, (Option<String>, String)> {
    let mut m = BTreeMap::new();
    for d in &s.dists {
        for (p, v) in &d.provides {
            m.insert(p.clone(), (v.clone(), d.pathname.clone()));
        }
    }
    m
}

/// Where a project keeps what `caravan exec` needs (`env.json`)
pub(crate) const PROJECT_STATE_DIR: &str = ".caravan";


/// `caravan debug find-build MODULE REQ`: the artifact repository path of the best matching artifact.
pub fn find_build(module: &str, req: &str) -> Option<PathBuf> {
    // no project, no caravan.toml
    let app = App::new(false, Ctx::default());

    let repo = app.repo();
    repo.find(module, req).map(|a| a.path.clone())
}

/// A cpanfile as `caravan add`/`remove` edit it: its bytes, and their text. A cpanfile is Perl
/// source, so it needn't be UTF-8; one that isn't is read as Latin-1, which gives every byte
/// back unchanged.
struct CpanfileText {
    bytes: Vec<u8>,
    text: String,
    latin1: bool,
}

impl CpanfileText {
    fn encode(&self, text: &str) -> Option<Vec<u8>> {
        if !self.latin1 {
            return Some(text.as_bytes().to_vec());
        }
        text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
    }
}

fn read_cpanfile(path: &Path) -> Result<Option<CpanfileText>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => bail!("Can't read {}: {e}\n", path.display()),
    };
    Ok(Some(match String::from_utf8(bytes.clone()) {
        Ok(text) => CpanfileText { bytes, text, latin1: false },
        Err(_) => CpanfileText { text: bytes.iter().map(|&b| char::from(b)).collect(), bytes, latin1: true },
    }))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// a named dist's failure points at its own log, else the run's; only an error that
    /// names none takes the one dist log there is
    #[test]
    fn build_failure_names_the_right_log() {
        let f = BuildFailure { run: "/w/build.log".into(), dists: vec![("Bar-1.0".into(), "/w/Bar-1.0.log".into())] };
        assert_eq!(f.log(&["Bar-1.0"]), Path::new("/w/Bar-1.0.log"));
        assert_eq!(f.log(&["Foo-1.0"]), Path::new("/w/build.log"), "Foo failed before it had a log: not Bar's");
        assert_eq!(f.log(&[]), Path::new("/w/Bar-1.0.log"));
        let two = BuildFailure { dists: vec![("A".into(), "/w/A.log".into()), ("B".into(), "/w/B.log".into())], ..f };
        assert_eq!(two.log(&[]), Path::new("/w/build.log"));
    }

    #[test]
    fn requirement_shown_as_caravan_add_says_it() {
        assert_eq!(requirement_shown("0"), "any");
        assert_eq!(requirement_shown("1.0"), ">= 1.0");
        assert_eq!(requirement_shown("v1.2.3"), ">= v1.2.3");
        assert_eq!(requirement_shown(">= 1.0, < 2"), ">= 1.0, < 2");
        assert_eq!(requirement_shown("== 0.30"), "== 0.30");
    }

    #[test]
    fn optional_notes() {
        let set = |m: &[&'static str]| m.iter().copied().collect::<BTreeSet<&str>>();
        assert_eq!(super::optional_note(&set(&[]), &set(&[])), None);
        assert_eq!(
            super::optional_note(&set(&["B", "A"]), &set(&[])).unwrap(),
            "Skipped the cpanfile's recommends A, B. To install them, change the `recommends` lines to `requires`, inside a cpanfile `feature` if they're optional"
        );
        assert_eq!(
            super::optional_note(&set(&["A"]), &set(&["C"])).unwrap(),
            "Skipped the cpanfile's recommends A; suggests C. To install them, change the `recommends` and `suggests` lines to `requires`, inside a cpanfile `feature` if they're optional"
        );
    }

    #[test]
    fn dev_releases() {
        assert!(is_dev_release("Time-Local-1.33-TRIAL"));
        assert!(is_dev_release("Foo-Bar-1.23_01"));
        assert!(!is_dev_release("Time-Local-1.35"));
        assert!(!is_dev_release("Foo_Bar-1.0"));
        assert!(is_exact("== 1.33"));
        assert!(is_exact("==1.33"));
        assert!(!is_exact(">= 1.33"));
        assert!(!is_exact("== 1.33, != 2"));
    }

    #[test]
    fn perl_commands() {
        for p in ["perl", "/usr/bin/perl", "perl5", "perl5.34.1", "/opt/perl/bin/perl5.40"] {
            assert!(is_perl(p), "{p}");
        }
        for p in ["perldoc", "perlbrew", "prove", "/usr/bin/perl-x", "sh"] {
            assert!(!is_perl(p), "{p}");
        }
    }

    #[test]
    fn perl_cmdlines() {
        let parse = |a: &[&str]| {
            let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            let l = PerlCmdline::parse(&v);
            (l.taint, l.x, l.script.map(String::from))
        };
        assert_eq!(parse(&["-MFoo", "-e", "1"]), (None, false, None));
        assert_eq!(parse(&["-wT", "app.pl", "-T"]), (Some('T'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-t", "-Ilib", "app.pl"]), (Some('t'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-I", "-T", "app.pl"]), (None, false, Some("app.pl".into())), "-I's dir");
        assert_eq!(parse(&["-Mstrict", "-d", "app.pl"]), (None, false, Some("app.pl".into())), "-Mstrict isn't -t");
        assert_eq!(parse(&["-eprint 1", "x.pl"]), (None, false, None), "after -e, arguments");
        assert_eq!(parse(&["-x", "--", "app"]), (None, true, Some("app".into())));
        assert_eq!(parse(&["-", "app.pl"]), (None, false, None), "stdin");
    }

    #[test]
    fn shebang_taints() {
        let dir = std::env::temp_dir().join(format!("caravan-shebang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let check = |text: &str| {
            let f = dir.join("s");
            std::fs::write(&f, text).unwrap();
            shebang_taint(&f)
        };
        assert_eq!(check("#!/usr/bin/perl -wT\n1;\n"), Some('T'));
        assert_eq!(check("#!/usr/bin/env perl -t\n"), Some('t'));
        assert_eq!(check("#!/usr/bin/perl -Mstrict\n"), None);
        assert_eq!(check("#!/usr/bin/perl\n# -T\n"), None);
        assert_eq!(check("#!/bin/sh -T\n"), None);
        assert_eq!(check("print 1;\n"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn outdated_hints() {
        let row = |cpanfile: bool, cooldown: bool| Outdated {
            dist: "Plack".into(),
            current: "1.0030".into(),
            latest: "1.0057".into(),
            pkg: "Plack".into(),
            blockers: [cpanfile.then(|| "the cpanfile's Plack < 1.0050".to_string()), cooldown.then(|| "the cooldown (2d old; cooldown 7d)".to_string())].into_iter().flatten().collect(),
            by_cpanfile: cpanfile,
            by_cooldown: cooldown,
        };
        assert_eq!(row(false, false).hint(), "`caravan update Plack` takes it");
        assert_eq!(row(false, true).hint(), "held back by the cooldown (2d old; cooldown 7d); `caravan update --cooldown-exempt Plack Plack` to take it");
        assert_eq!(
            row(true, true).hint(),
            "held back by the cpanfile's Plack < 1.0050, the cooldown (2d old; cooldown 7d); `caravan add 'Plack>=1.0057'` and `caravan update --cooldown-exempt Plack Plack` to take it"
        );
        let adv = |id: &str, affected: &str, severity: Option<&str>| crate::audit::Advisory {
            id: id.into(),
            dist: "Plack".into(),
            cves: vec![],
            severity: severity.map(String::from),
            description: String::new(),
            reported: None,
            affected: vec![affected.into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let data = crate::audit::Data {
            advisories: [("Plack".to_string(), vec![adv("A", "<1.0034", None), adv("B", "<=1.0053", Some("critical")), adv("C", ">0", Some("high"))])].into_iter().collect(),
            release_date: None,
            ..Default::default()
        };
        let now = data.affecting("Plack", "1.0030");
        assert_eq!(advisories_then(&data, "Plack", "1.0030", &now, "1.0057"), "3 advisories (1 critical, 1 high, 1 unrated) affect 1.0030; 1.0057 fixes 2 of them");
        let now = data.affecting("Plack", "1.0055");
        assert_eq!(advisories_then(&data, "Plack", "1.0055", &now, "1.0057"), "1 advisory (1 high) affects 1.0055; 1.0057 is affected too");

        // after an update: a line for a dist whose newer release fixes some, or is affected
        // too while a fix is known; one line for the rest
        let mut data = data;
        data.advisories.insert("Baz".into(), vec![adv("D", "<2.0", None)]);
        data.advisories.insert("Bar".into(), vec![adv("E", "<2.0", None)]);
        let hit = |dist: &str, version: &str| crate::audit::Hit { dist: dist.into(), version: version.into(), pathname: String::new(), advisories: data.affecting(dist, version) };
        let baz = Outdated { dist: "Baz".into(), current: "1.0".into(), latest: "1.5".into(), pkg: "Baz".into(), blockers: vec![], by_cpanfile: false, by_cooldown: false };
        let rows = [row(false, false), baz];
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0030"), hit("Baz", "1.0"), hit("Bar", "1.0")], &rows);
        assert_eq!(
            lines,
            ["  Plack 1.0030: 3 advisories (1 critical, 1 high, 1 unrated); 1.0057 fixes 2 of them: `caravan update Plack` takes it", "  Baz 1.0: 1 advisory (1 unrated); 1.5 is affected too"]
        );
        assert_eq!(stuck, ["Bar 1.0"], "Bar has no newer release");
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0055"), hit("Bar", "1.0")], &rows);
        assert!(lines.is_empty(), "C has no fixed release, Bar no newer one: {lines:?}");
        assert_eq!(stuck, ["Plack 1.0055", "Bar 1.0"]);
        let s = |v: &[&str]| v.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        assert_eq!(no_fix_line(&s(&["Net-Server 2.018"])), "! Net-Server 2.018 has advisories with no fixed release yet (see `caravan audit`)");
        assert_eq!(no_fix_line(&s(&["Bar 1.0", "Foo 2.1"])), "! 2 dists have advisories with no fixed release yet: Bar 1.0, Foo 2.1 (see `caravan audit`)");
        assert_eq!(no_fix_line(&s(&["A 1", "B 1", "C 1", "D 1", "E 1"])), "! 5 dists have advisories with no fixed release yet: A 1, B 1, C 1 and 2 more (see `caravan audit`)");
    }

    #[test]
    fn integrity_lines() {
        let h = "a".repeat(64);
        let ok = parse_integrity(&format!("{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n\n{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(ok.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        assert!(parse_integrity("not a hash line\n").unwrap_err().contains("line 1"));
        assert!(parse_integrity(&format!("{}  X/Foo-1.tar.gz\n", "z".repeat(64))).is_err());
        let two = format!("{h}  X/Foo-1.tar.gz\n{}  X/Foo-1.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&two).unwrap_err().contains("listed twice"));
        // a short PAUSE path is the same archive: keyed by the full one, and a second
        // spelling with another hash is a conflict
        let short = parse_integrity(&format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(short.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        let both = format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n{}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&both).unwrap_err().contains("listed twice"));
    }

    #[test]
    fn diff_names_a_new_uploader() {
        assert_eq!(diff::pause_author("E/ET/ETHER/Try-Tiny-0.32.tar.gz").as_deref(), Some("ETHER"));
        assert_eq!(diff::pause_author("E/ET/ETHER/sub/Try-Tiny-0.32.tar.gz").as_deref(), Some("ETHER"));
        assert_eq!(diff::pause_author("ETHER/Try-Tiny-0.32.tar.gz").as_deref(), Some("ETHER"));
        assert_eq!(diff::pause_author(""), None);
        let side = |v: &str, p: &str| diff::ChangeSide { version: v.into(), pathname: p.into(), commit: None, provides: vec![] };
        let change = |o: &str, n: &str| diff::SnapshotChange { kind: 'M', dist: "Net-Server".into(), old: Some(side("2.014", o)), new: Some(side("2.015", n)) };
        let moved = change("R/RH/RHANDOM/Net-Server-2.014.tar.gz", "B/BB/BBB/Net-Server-2.015.tar.gz");
        assert!(moved.summary().ends_with(", uploader RHANDOM -> BBB)"), "{}", moved.summary());
        let short = change("RHANDOM/Net-Server-2.014.tar.gz", "B/BB/BBB/Net-Server-2.015.tar.gz");
        assert!(short.summary().ends_with(", uploader RHANDOM -> BBB)"), "{}", short.summary());
        let same = change("R/RH/RHANDOM/Net-Server-2.014.tar.gz", "R/RH/RHANDOM/Net-Server-2.015.tar.gz");
        assert!(!same.summary().contains("uploader"));
        let local = change("", "B/BB/BBB/Net-Server-2.015.tar.gz");
        assert!(!local.summary().contains("uploader"));
    }

    #[test]
    fn changelog_newest_first() {
        let old = "Revision history for Foo\n\n0.30  2017-01-01\n  - old thing\n";
        let new = "Revision history for Foo\n\n0.32  2024-08-16\n  - newest\n\n0.31  2021-11-23\n  - newer\n\n0.30  2017-01-01\n  - old thing\n";
        assert_eq!(changelog_added(old, new, "0.30", "0.32"), vec!["0.32  2024-08-16", "  - newest", "", "0.31  2021-11-23", "  - newer"]);
        // markdown headings, v-prefixed versions
        let md = "# Changes\n\n## [v2.0] - 2024\n- big\n\n## [v1.9] - 2023\n- small\n";
        assert_eq!(changelog_added("", md, "1.9", "2.0"), vec!["## [v2.0] - 2024", "- big"]);
    }

    #[test]
    fn changelog_newest_last() {
        let old = "1.0 first\n  - a\n";
        let new = "1.0 first\n  - a\n1.1 second\n  - b\n";
        assert_eq!(changelog_added(old, new, "1.0", "1.1"), vec!["1.1 second", "  - b"]);
    }

    #[test]
    fn changelog_without_versions() {
        // no line starts an entry: the text that's new, up to where the old text goes on
        let old = "Changes\n\n* fixed x\n* fixed y\n* fixed z\n";
        let new = "Changes\n\n* added w\n\n* fixed x\n* fixed y\n* fixed z\n";
        assert_eq!(changelog_added(old, new, "1.0", "1.1"), vec!["* added w"]);
    }
}
