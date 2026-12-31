//! The project a main CLI command works on, and how it installs: one value per install, as a
//! process can run more than one.

use crate::project::{ProjectOpts, PROJECT_STATE_DIR};
use crate::project_state::Project;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub(crate) struct Ctx {
    /// None: the current directory (the carmel and carton front ends)
    pub(crate) root: Option<PathBuf>,
    /// `--cpanfile FILE`, absolute; None: the root's `cpanfile`
    pub(crate) cpanfile: Option<PathBuf>,
    /// Empty when a main CLI project has none. None: the front ends, scripts' and tools'
    /// environments, which don't read it
    pub(crate) toml: Option<Arc<crate::caravan_toml::Config>>,
    /// the command line's and the environment's, over caravan.toml's for a main CLI project
    pub(crate) settings: crate::settings::Settings,
    pub(crate) opts: ProjectOpts,
    /// caravan install --cached: everything comes from vendor/cache
    pub(crate) cached: bool,
    /// caravan package --cached: vendor/cache gets only what the download cache has
    pub(crate) package_cached: bool,
    pub(crate) rollout_local: bool,
    /// where `.perl-version` is looked for, when it isn't the root (`caravan run --with`)
    pub(crate) pin_root: Option<PathBuf>,
    pub(crate) prefs_root: Option<PathBuf>,
    /// `caravan run --with` in a project: the versions the environment must keep
    pub(crate) locked: Option<Arc<Locked>>,
    pub(crate) prepared: bool,
    /// a command that reads the installed project: it takes the pure-Perl choice env.json records,
    /// not what the environment and caravan.toml would choose now
    pub(crate) as_installed: bool,
    pub(crate) features: OnceLock<(Vec<String>, &'static str)>,
    pub(crate) distroprefs: OnceLock<Vec<PathBuf>>,
    pub(crate) show_logs: OnceLock<Option<bool>>,
    pub(crate) keep_perl5lib: OnceLock<bool>,
    pub(crate) lock_test_deps: OnceLock<bool>,
    pub(crate) pure_perl: OnceLock<PurePerl>,
}

/// PUREPERL_ONLY=1 / --pureperl-only builds, from their own artifact repository `<perl>-<arch>-pp`
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PurePerl {
    pub(crate) on: bool,
    /// env.json's `pure_perl_from`: PURE_PERL_EXPLICIT, a variable's name, "caravan.toml" or "default"
    pub(crate) from: &'static str,
}

/// Chosen on the command line: it stays until the next `caravan install` chooses again
pub(crate) const PURE_PERL_EXPLICIT: &str = "explicit";

/// The variable with PUREPERL_ONLY=1 or --pureperl-only, which caravan replaces for its builds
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

/// An env.json without it means compiled builds.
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

pub(crate) struct Locked {
    pub(crate) snapshot: crate::snapshot::Snapshot,
    pub(crate) name: String,
    pub(crate) extras: Vec<String>,
    pub(crate) held: Held,
}

impl Locked {
    pub(crate) fn new(snapshot: crate::snapshot::Snapshot, name: String, snapshot_name: &str, extras: Vec<String>) -> Locked {
        let mut held = Self::held(&snapshot);
        held.name = name.clone();
        held.hint = held_hint(snapshot_name);
        Locked { snapshot, name, extras, held }
    }

    /// A package two of its dists provide (Log::Message::Handlers, in both Log-Message and
    /// Log-Message-Simple) isn't pinned: one pin would rule out the other dist. `check_layer` still
    /// holds every dist to the project's version.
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

    /// A dist outside the project that declares one of its packages too (Types-Serialiser has
    /// JSON::PP::Boolean) isn't ruled out; `check_layer` refuses only a copy that would hide the
    /// project's file.
    fn held(snapshot: &crate::snapshot::Snapshot) -> Held {
        let mut held = Held::default();
        for d in &snapshot.dists {
            let dist = crate::dist::name_of(&d.name);
            for pkg in d.provides.keys() {
                held.packages.entry(pkg.clone()).or_insert_with(|| dist.clone());
            }
            held.dists.insert(dist, d.name.clone());
        }
        held
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    pub(crate) packages: std::collections::HashMap<String, String>,
    pub(crate) dists: std::collections::HashMap<String, String>,
    pub(crate) name: String,
    /// `{module}` is the module the conflict is over
    pub(crate) hint: String,
}

impl Held {
    pub(crate) fn is_snapshot(&self, who: &str) -> bool {
        !self.name.is_empty() && who.starts_with(&self.name)
    }
}

pub(crate) fn held_hint(snapshot_name: &str) -> String {
    format!("caravan run --with adds to the project without changing its versions ({snapshot_name}); to let them change, add the module to the project with `caravan add`.")
}

impl Ctx {
    pub(crate) fn project_at(root: &Path, cpanfile: Option<PathBuf>, toml: Option<crate::caravan_toml::Config>) -> Ctx {
        let toml = toml.unwrap_or_else(|| crate::caravan_toml::Config { path: root.join(crate::caravan_toml::NAME), ..Default::default() });
        let toml = Arc::new(toml);
        Ctx { root: Some(root.to_path_buf()), cpanfile, settings: crate::settings::Settings::project(toml.clone()), toml: Some(toml), ..Default::default() }
    }

    pub(crate) fn env_at(dir: &Path) -> Ctx {
        Ctx { root: Some(dir.to_path_buf()), ..Default::default() }
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.root.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }

    pub(crate) fn in_root(&self, rel: &str) -> PathBuf {
        self.root.as_ref().map(|r| r.join(rel)).unwrap_or_else(|| PathBuf::from(rel))
    }

    /// The root, so a subdirectory can't pick another perl than the project was installed with
    pub(crate) fn pin_base(&self) -> Option<&Path> {
        self.pin_root.as_deref().or(self.root.as_deref())
    }

    pub(crate) fn toml(&self) -> Option<&crate::caravan_toml::Config> {
        self.toml.as_deref()
    }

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

    fn env_bool(var: &str) -> Option<(bool, String)> {
        crate::caravan_toml::env_bool(var).map(|b| (b, var.to_string()))
    }

    fn file<T: Clone>(&self, get: impl Fn(&crate::caravan_toml::Config) -> &Option<crate::caravan_toml::Setting<T>>) -> Option<(T, String)> {
        self.toml().and_then(|c| c.layer(get(c)))
    }

    /// A main CLI project's only: never a script's environment or `caravan run --with`'s.
    pub(crate) fn lock_test_deps(&self) -> bool {
        *self.lock_test_deps.get_or_init(|| {
            if self.toml.is_none() || self.locked.is_some() {
                return false;
            }
            crate::caravan_toml::pick("install.lock-test-deps", true, [Self::env_bool("CARAVAN_LOCK_TEST_DEPS"), self.file(|c| &c.lock_test_deps)], false, bool::to_string)
        })
    }

    /// A CI job that sets CARAVAN_TEST would otherwise stop testing without a word
    pub(crate) fn warn_caravan_test(&self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        if self.toml.is_some() && std::env::var_os("CARAVAN_TEST").is_some_and(|v| !v.is_empty()) {
            ONCE.call_once(|| crate::event::warn("warning: CARAVAN_TEST is ignored: caravan install doesn't run dependencies' tests; run caravan test-deps"));
        }
    }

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

    pub(crate) fn features_source(&self) -> String {
        if self.toml.is_some() && std::env::var_os("CARAVAN_FEATURES").is_some() { "CARAVAN_FEATURES".into() } else { format!("{}'s features", crate::caravan_toml::NAME) }
    }

    /// Read after the project's vendor/prefs
    pub(crate) fn distroprefs(&self) -> &[PathBuf] {
        self.distroprefs.get_or_init(|| {
            let env = std::env::var_os("CARAVAN_DISTROPREFS").map(|e| (crate::distroprefs::split(&e), "CARAVAN_DISTROPREFS".to_string()));
            crate::caravan_toml::pick("install.distroprefs", self.toml.is_some(), [env, self.file(|c| &c.distroprefs)], vec![], |l| crate::caravan_toml::show_list(l))
        })
    }

    pub(crate) fn show_logs(&self) -> Option<bool> {
        *self.show_logs.get_or_init(|| {
            let some = |l: Option<(bool, String)>| l.map(|(b, f)| (Some(b), f));
            let cli = self.opts.show_logs.map(|b| (b, if b { "--show-logs" } else { "--no-show-logs" }.to_string()));
            crate::caravan_toml::pick("install.show-logs", self.toml.is_some(), [some(cli), some(Self::env_bool("CARAVAN_SHOW_LOGS")), some(self.file(|c| &c.show_logs))], None, |v| v.map_or("auto".to_string(), |b| b.to_string()))
        })
    }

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

    pub(crate) fn inherited_pure_perl(&self) -> (bool, &'static str) {
        self.inherited_pure_perl_layer().map(|(v, _)| v).unwrap_or((false, "default"))
    }

    pub(crate) fn keep_perl5lib(&self) -> bool {
        *self.keep_perl5lib.get_or_init(|| crate::caravan_toml::pick("exec.keep-perl5lib", self.toml.is_some(), [Self::env_bool("CARAVAN_KEEP_PERL5LIB"), self.file(|c| &c.keep_perl5lib)], false, bool::to_string))
    }
}
