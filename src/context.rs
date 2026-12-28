//! The project a main CLI command works on, and how it installs: one value per install,
//! handed to `project::run_from_main_cli` and down from there, instead of process-wide settings.
//! A process can run more than one install (`caravan run` installs the project, then the
//! environment `--with` adds on top of it; a script's environment; a tool's), each with
//! its own.

use crate::project::{ProjectOpts, PROJECT_STATE_DIR};
use crate::project_state::Project;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub(crate) struct Ctx {
    /// the project's root (`find_project`), where `.caravan/` lives and where `.perl-version`
    /// is looked for; None: the current directory (the carmel and carton front ends)
    pub(crate) root: Option<PathBuf>,
    /// the cpanfile named (`--cpanfile FILE`), absolute; None: the
    /// root's `cpanfile`
    pub(crate) cpanfile: Option<PathBuf>,
    /// the project's caravan.toml, for a main CLI project command (empty when there's none): its
    /// settings and the CARAVAN_ variables only it reads (CARAVAN_FEATURES). None: the
    /// front ends, scripts' and tools' environments, which read neither
    pub(crate) toml: Option<Arc<crate::caravan_toml::Config>>,
    /// what the engine, perl selection and the picker read (`disable`, `perl.download`, the
    /// cooldown): the project's caravan.toml under the command line and the environment, for a
    /// main CLI project; the command line and the environment alone (`Settings::env`) for
    /// the rest. Handed to the engine as `Options::settings`.
    pub(crate) settings: crate::settings::Settings,
    /// `caravan install`'s build options
    pub(crate) opts: ProjectOpts,
    /// caravan install --cached: everything comes from vendor/cache
    pub(crate) cached: bool,
    /// caravan package --cached: vendor/cache gets only what the download cache has
    pub(crate) package_cached: bool,
    /// caravan install --local: copy the project's modules into its local/ once it's resolved
    pub(crate) rollout_local: bool,
    /// where `.perl-version` is looked for, when it isn't the root: the environment `caravan run
    /// --with` adds to a project runs with the project's perl
    pub(crate) pin_root: Option<PathBuf>,
    /// the project whose `vendor/prefs` the builds follow, when it isn't the cpanfile's
    /// directory: the environment `caravan run --with` adds to a project builds as the project does
    pub(crate) prefs_root: Option<PathBuf>,
    /// `caravan run --with` in a project: the versions the environment must keep, the
    /// project's snapshot's (hard pins)
    pub(crate) locked: Option<Arc<Locked>>,
    /// `caravan run` checked (and installed) the project already: its exec needn't say it's
    /// out of date
    pub(crate) prepared: bool,
    /// a command that reads the installed project (list, info, tree, look, package,
    /// test-deps): its builds are the pure-Perl or compiled ones env.json records, however
    /// that was chosen, not what the environment and caravan.toml would choose now
    pub(crate) as_installed: bool,
    /// worked out once per install: the features installed and where they came from
    pub(crate) features: OnceLock<(Vec<String>, &'static str)>,
    /// worked out once each (`Ctx::distroprefs` and the rest), traced then
    pub(crate) distroprefs: OnceLock<Vec<PathBuf>>,
    pub(crate) show_logs: OnceLock<Option<bool>>,
    pub(crate) keep_perl5lib: OnceLock<bool>,
    pub(crate) lock_test_deps: OnceLock<bool>,
    /// worked out once per install: whether it takes pure-Perl builds only
    pub(crate) pure_perl: OnceLock<PurePerl>,
}

/// Whether an install takes pure-Perl builds (PUREPERL_ONLY=1 / --pureperl-only), from their
/// artifact repository `<perl>-<arch>-pp` (`App::builds_dir`); a dist that compiles anyway
/// is said (`store::warn_compiled`)
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PurePerl {
    pub(crate) on: bool,
    /// where it came from, as env.json's `pure_perl_from` records it: PURE_PERL_EXPLICIT
    /// (the command line, or kept from the install that chose it), "PERL_MM_OPT",
    /// "PERL_MB_OPT", "CARAVAN_PURE_PERL", "caravan.toml", or "default" (off)
    pub(crate) from: &'static str,
}

/// env.json's `pure_perl_from` for a choice made on the command line: it stays until the
/// next `caravan install` chooses again, as an explicit feature selection does
pub(crate) const PURE_PERL_EXPLICIT: &str = "explicit";

/// The shell's pure-Perl request: PUREPERL_ONLY=1 in PERL_MM_OPT or --pureperl-only in
/// PERL_MB_OPT (which caravan replaces for its builds), named by the variable that has it
pub(crate) fn shell_pure_perl() -> Option<&'static str> {
    let has = |var: &str, word: &str| std::env::var(var).is_ok_and(|o| o.split_whitespace().any(|w| w == word));
    if has("PERL_MM_OPT", "PUREPERL_ONLY=1") {
        Some("PERL_MM_OPT")
    } else if has("PERL_MB_OPT", "--pureperl-only") {
        Some("PERL_MB_OPT")
    } else {
        None
    }
}

/// What turned pure-Perl builds on or off, as a message names it
pub(crate) fn pure_perl_source(from: &str) -> &'static str {
    match from {
        "PERL_MM_OPT" => "PERL_MM_OPT's PUREPERL_ONLY=1",
        "PERL_MB_OPT" => "PERL_MB_OPT's --pureperl-only",
        "CARAVAN_PURE_PERL" => "CARAVAN_PURE_PERL",
        "caravan.toml" => "caravan.toml's pure-perl",
        PURE_PERL_EXPLICIT => "--pure-perl",
        _ => "the default",
    }
}

/// What env.json records of the pure-Perl choice: on, and where it came from.
/// An env.json without it means compiled builds, by default.
pub(crate) fn recorded_pure_perl(env: &serde_json::Value) -> PurePerl {
    let from = match env["pure_perl_from"].as_str() {
        Some(PURE_PERL_EXPLICIT) => PURE_PERL_EXPLICIT,
        Some("PERL_MM_OPT") => "PERL_MM_OPT",
        Some("PERL_MB_OPT") => "PERL_MB_OPT",
        Some("CARAVAN_PURE_PERL") => "CARAVAN_PURE_PERL",
        Some("caravan.toml") => "caravan.toml",
        _ => "default",
    };
    PurePerl { on: env["pure_perl"].as_bool().unwrap_or(false), from }
}

/// The snapshot an environment layered on a project is held to (`Ctx::locked`)
pub(crate) struct Locked {
    pub(crate) snapshot: crate::snapshot::Snapshot,
    /// what a conflict calls it: "the project's cpanfile.snapshot"
    pub(crate) name: String,
    /// the modules `--with` asks for, which a conflict names as its
    pub(crate) extras: Vec<String>,
    /// who holds each package and each dist's release (`Locked::new`)
    pub(crate) held: Held,
}

/// A dist's name without its version, from its release name ("JSON-PP-4.19" => "JSON-PP")
pub(crate) fn dist_name(distvname: &str) -> String {
    crate::dist::DistnameInfo::new(&format!("{distvname}.tar.gz")).dist
}

impl Locked {
    /// `name`: what a conflict calls the snapshot ("the project's cpanfile.snapshot"),
    /// `snapshot_name` its file's name
    pub(crate) fn new(snapshot: crate::snapshot::Snapshot, name: String, snapshot_name: &str, extras: Vec<String>) -> Locked {
        let mut held = Self::held(&snapshot);
        held.name = name.clone();
        held.hint = held_hint(snapshot_name);
        Locked { snapshot, name, extras, held }
    }

    /// Each package the snapshot's dists provide at a version, pinned to exactly that version.
    /// A package two of its dists provide (Log::Message::Handlers, in both Log-Message and
    /// Log-Message-Simple) isn't pinned: each copy is its own dist's, which its other
    /// packages pin, and one pin would rule out the other dist (`check_layer` still holds
    /// every dist to the project's version).
    pub(crate) fn constraints(&self) -> Vec<crate::resolve::Constraint> {
        let mut providers: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for d in &self.snapshot.dists {
            for pkg in d.provides.keys() {
                *providers.entry(pkg.as_str()).or_default() += 1;
            }
        }
        let mut out = vec![];
        for d in &self.snapshot.dists {
            for (pkg, v) in d.provides.iter().filter(|(p, _)| providers[p.as_str()] == 1) {
                if let Some(v) = v.as_deref().filter(|v| !v.is_empty() && *v != "undef") {
                    out.push(crate::resolve::Constraint { module: pkg.clone(), req: format!("== {v}"), why: format!("{} ({})", self.name, d.name) });
                }
            }
        }
        out
    }

    /// Who holds each package: package => the name of the project's dist that provides it
    /// ("JSON::PP::Boolean" => "JSON-PP"), and each project dist's release: dist name =>
    /// its name and version ("JSON-PP" => "JSON-PP-4.19"). The pins of `constraints` hold
    /// the project's dist to its release; a dist outside the project that declares one of its
    /// packages too (Types-Serialiser has JSON::PP::Boolean 1.01 in Types/Serialiser.pm)
    /// isn't ruled out by them (`Resolver::accepts`), and `check_layer` refuses only a copy
    /// that would hide the project's file.
    fn held(snapshot: &crate::snapshot::Snapshot) -> Held {
        let mut held = Held::default();
        for d in &snapshot.dists {
            let dist = dist_name(&d.name);
            for pkg in d.provides.keys() {
                held.packages.entry(pkg.clone()).or_insert_with(|| dist.clone());
            }
            held.dists.insert(dist, d.name.clone());
        }
        held
    }
}

/// What `Locked::held` gives the resolver
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    /// package => the project's dist name that provides it
    pub(crate) packages: std::collections::HashMap<String, String>,
    /// the project's dist name => its release, by name and version
    pub(crate) dists: std::collections::HashMap<String, String>,
    /// what a conflict names the snapshot's pins by (`Locked::name`)
    pub(crate) name: String,
    /// what a conflict with the snapshot's pins says to do (`{module}`: the module the
    /// conflict is over)
    pub(crate) hint: String,
}

impl Held {
    /// Whether a requirement's `who` (`Constraint::why`) is the snapshot's pin
    pub(crate) fn is_snapshot(&self, who: &str) -> bool {
        !self.name.is_empty() && who.starts_with(&self.name)
    }
}

/// What a conflict with the project's versions says to do, for `caravan run --with`
pub(crate) fn held_hint(snapshot_name: &str) -> String {
    format!("caravan run --with adds to the project without changing its versions ({snapshot_name}); to let them change, add the module to the project with `caravan add`.")
}

impl Ctx {
    /// A project at `root`, with the cpanfile named for the run (if any)
    pub(crate) fn project_at(root: &Path, cpanfile: Option<PathBuf>, toml: Option<crate::caravan_toml::Config>) -> Ctx {
        let toml = toml.unwrap_or_else(|| crate::caravan_toml::Config { path: root.join(crate::caravan_toml::NAME), ..Default::default() });
        let toml = Arc::new(toml);
        Ctx { root: Some(root.to_path_buf()), cpanfile, settings: crate::settings::Settings::project(toml.clone()), toml: Some(toml), ..Default::default() }
    }

    /// A hidden environment's (a script's, a tool's): its own cpanfile at `dir`, no caravan.toml
    pub(crate) fn env_at(dir: &Path) -> Ctx {
        Ctx { root: Some(dir.to_path_buf()), ..Default::default() }
    }

    /// The root found, else the current directory
    pub(crate) fn root(&self) -> PathBuf {
        self.root.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    /// A project path: under the root, else relative to the current directory
    pub(crate) fn in_root(&self, rel: &str) -> PathBuf {
        self.root.as_ref().map(|r| r.join(rel)).unwrap_or_else(|| PathBuf::from(rel))
    }

    /// Where `.perl-version` is looked for from: the root, so a subdirectory can't pick
    /// another perl than the one the project was installed with; None: the current directory
    pub(crate) fn pin_base(&self) -> Option<&Path> {
        self.pin_root.as_deref().or(self.root.as_deref())
    }

    pub(crate) fn toml(&self) -> Option<&crate::caravan_toml::Config> {
        self.toml.as_deref()
    }

    /// The project's cpanfile, snapshot and installed state
    pub(crate) fn project(&self) -> Project {
        let root = self.root();
        let cpanfile = self.cpanfile.clone().unwrap_or_else(|| root.join("cpanfile"));
        let default = cpanfile.file_name().is_some_and(|n| n == "cpanfile") && cpanfile.parent() == Some(root.as_path());
        let name = match cpanfile.strip_prefix(&root) {
            Ok(rel) => rel.to_string_lossy().into_owned(),
            Err(_) => cpanfile.to_string_lossy().into_owned(),
        };
        let state = if default { root.join(PROJECT_STATE_DIR) } else { root.join(PROJECT_STATE_DIR).join("projects").join(crate::project_state::state_id(&name)) };
        let snapshot = PathBuf::from(format!("{}.snapshot", cpanfile.display()));
        Project { cpanfile, snapshot, state, name, default }
    }

    /// A switch from the environment, for `pick`
    fn env_bool(var: &str) -> Option<(bool, String)> {
        crate::caravan_toml::env_bool(var).map(|b| (b, var.to_string()))
    }

    /// A caravan.toml setting, for `pick`
    fn file<T: Clone>(&self, get: impl Fn(&crate::caravan_toml::Config) -> &Option<crate::caravan_toml::Setting<T>>) -> Option<(T, String)> {
        self.toml().and_then(|c| c.layer(get(c)))
    }

    /// Whether installs pin the dependencies' test requirements in cpanfile.snapshot:
    /// CARAVAN_LOCK_TEST_DEPS, else caravan.toml's `lock-test-deps`, else not. A main CLI
    /// project's only: a script's environment and the one `caravan run --with` adds to a
    /// project (which reads the project's caravan.toml) never do.
    pub(crate) fn lock_test_deps(&self) -> bool {
        *self.lock_test_deps.get_or_init(|| {
            if self.toml.is_none() || self.locked.is_some() {
                return false;
            }
            crate::caravan_toml::pick("install.lock-test-deps", true, [Self::env_bool("CARAVAN_LOCK_TEST_DEPS"), self.file(|c| &c.lock_test_deps)], false, bool::to_string)
        })
    }

    /// CARAVAN_TEST used to turn on dependency tests in a main CLI project install. A project
    /// install runs none now, so one left set gets a warning, once a run: a CI job that
    /// sets it would otherwise stop testing without a word
    pub(crate) fn warn_caravan_test(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        if self.toml.is_some() && std::env::var_os("CARAVAN_TEST").is_some_and(|v| !v.is_empty()) {
            ONCE.call_once(|| crate::event::warn("warning: CARAVAN_TEST is ignored: caravan install doesn't run dependencies' tests; run caravan test-deps"));
        }
    }

    /// The features a project inherits, as given: CARAVAN_FEATURES (a main CLI project command),
    /// else caravan.toml's `features`, else none; and where they came from (None: the default)
    pub(crate) fn inherited_features(&self) -> (Vec<String>, Option<String>) {
        if self.toml.is_some()
            && let Some(mut l) = crate::caravan_toml::env_list("CARAVAN_FEATURES")
        {
            l.sort();
            l.dedup();
            return (l, Some("CARAVAN_FEATURES".into()));
        }
        match self.file(|c| &c.features) {
            Some((l, at)) => (l, Some(at)),
            None => (vec![], None),
        }
    }

    /// What an inherited feature selection follows, as a message names it
    pub(crate) fn features_source(&self) -> String {
        if self.toml.is_some() && std::env::var_os("CARAVAN_FEATURES").is_some() { "CARAVAN_FEATURES".into() } else { format!("{}'s features", crate::caravan_toml::NAME) }
    }

    /// The prefs directories read after the project's vendor/prefs: CARAVAN_DISTROPREFS (a colon
    /// list), else caravan.toml's `distroprefs`, else none
    pub(crate) fn distroprefs(&self) -> &[PathBuf] {
        self.distroprefs.get_or_init(|| {
            let env = std::env::var_os("CARAVAN_DISTROPREFS").map(|e| (crate::distroprefs::split(&e), "CARAVAN_DISTROPREFS".to_string()));
            crate::caravan_toml::pick("install.distroprefs", self.toml.is_some(), [env, self.file(|c| &c.distroprefs)], vec![], |l| crate::caravan_toml::show_list(l))
        })
    }

    /// Whether a failure prints the end of its build log: --show-logs / --no-show-logs, else
    /// CARAVAN_SHOW_LOGS, else caravan.toml's `show-logs`; None: as `log::print_failures` decides
    pub(crate) fn show_logs(&self) -> Option<bool> {
        *self.show_logs.get_or_init(|| {
            let some = |l: Option<(bool, String)>| l.map(|(b, f)| (Some(b), f));
            let cli = self.opts.show_logs.map(|b| (b, if b { "--show-logs" } else { "--no-show-logs" }.to_string()));
            crate::caravan_toml::pick("install.show-logs", self.toml.is_some(), [some(cli), some(Self::env_bool("CARAVAN_SHOW_LOGS")), some(self.file(|c| &c.show_logs))], None, |v| v.map_or("auto".to_string(), |b| b.to_string()))
        })
    }

    /// Whether the install takes pure-Perl builds: --pure-perl / --no-pure-perl, else (but on
    /// `caravan install`, which chooses again) what the last install chose on the command line,
    /// else CARAVAN_PURE_PERL, else the shell's PUREPERL_ONLY=1 / --pureperl-only, else
    /// caravan.toml's `pure-perl`, else off. CARAVAN_PURE_PERL and caravan.toml are a main CLI
    /// project's only; the shell's variables count for the front ends too.
    pub(crate) fn pure_perl(&self) -> &PurePerl {
        self.pure_perl.get_or_init(|| {
            let recorded = if self.opts.pure_perl.is_none() && !self.opts.choose_pure_perl && self.toml.is_some() { crate::project_state::read_env(self).map(|e| recorded_pure_perl(&e)) } else { None };
            if self.as_installed
                && let Some(r) = &recorded
            {
                if self.toml.is_some() {
                    crate::trace::mark(|| format!("setting install.pure-perl = {} (as installed, in env.json)", r.on));
                }
                return r.clone();
            }
            let kept = if let Some(r) = recorded {
                Some(r).filter(|r| r.from == PURE_PERL_EXPLICIT)
            } else {
                None
            };
            let cli = self.opts.pure_perl.map(|b| ((b, PURE_PERL_EXPLICIT), if b { "--pure-perl" } else { "--no-pure-perl" }.to_string()));
            let keep = kept.as_ref().map(|k| ((k.on, PURE_PERL_EXPLICIT), "chosen by an earlier caravan install, in env.json".to_string()));
            let (on, from) = crate::caravan_toml::pick("install.pure-perl", self.toml.is_some(), [cli, keep, self.inherited_pure_perl_layer()], (false, "default"), |(b, _)| b.to_string());
            PurePerl { on, from }
        })
    }

    /// The pure-Perl setting a project inherits, below the command line: CARAVAN_PURE_PERL, the
    /// shell's PUREPERL_ONLY=1 / --pureperl-only, caravan.toml's `pure-perl`
    fn inherited_pure_perl_layer(&self) -> Option<((bool, &'static str), String)> {
        // caravan's own variable first: CARAVAN_PURE_PERL=0 turns the shell's PUREPERL_ONLY off
        if self.toml.is_some()
            && let Some(b) = crate::caravan_toml::env_bool("CARAVAN_PURE_PERL")
        {
            return Some(((b, "CARAVAN_PURE_PERL"), "CARAVAN_PURE_PERL".to_string()));
        }
        if let Some(var) = shell_pure_perl() {
            return Some(((true, var), var.to_string()));
        }
        self.file(|c| &c.pure_perl).map(|(b, at)| ((b, "caravan.toml"), at))
    }

    /// What a project inherits now (`inherited_pure_perl_layer`): on or off, and from where
    pub(crate) fn inherited_pure_perl(&self) -> (bool, &'static str) {
        self.inherited_pure_perl_layer().map(|(v, _)| v).unwrap_or((false, "default"))
    }

    /// Whether caravan exec and caravan run keep the shell's PERL5LIB: CARAVAN_KEEP_PERL5LIB, else
    /// caravan.toml's `exec.keep-perl5lib`, else not
    pub(crate) fn keep_perl5lib(&self) -> bool {
        *self.keep_perl5lib.get_or_init(|| crate::caravan_toml::pick("exec.keep-perl5lib", self.toml.is_some(), [Self::env_bool("CARAVAN_KEEP_PERL5LIB"), self.file(|c| &c.keep_perl5lib)], false, bool::to_string))
    }
}
