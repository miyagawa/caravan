//! The project a main CLI command works on, and how it installs: one value per install,
//! handed to `carmel::run_from_main_cli` and down from there, instead of process-wide settings.
//! A process can run more than one install (`bead run` installs the project, then the
//! environment `--with` adds on top of it; a script's environment; a tool's), each with
//! its own.

use crate::carmel::{ProjectOpts, PROJECT_STATE_DIR};
use crate::project_state::Project;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
pub(crate) struct Ctx {
    /// the project's root (`find_project`), where `.bead/` lives and where `.perl-version`
    /// is looked for; None: the current directory (the carmel and carton front ends)
    pub(crate) root: Option<PathBuf>,
    /// the cpanfile named (`--cpanfile FILE`, PERL_CARMEL_CPANFILE), absolute; None: the
    /// root's `cpanfile`
    pub(crate) cpanfile: Option<PathBuf>,
    /// the project's bead.toml
    pub(crate) toml: Option<Arc<crate::bead_toml::Config>>,
    /// `bead install`'s build options
    pub(crate) opts: ProjectOpts,
    /// bead install --cached: everything comes from vendor/cache
    pub(crate) cached: bool,
    /// bead package --cached: vendor/cache gets only what the download cache has
    pub(crate) package_cached: bool,
    /// bead install --local: copy the project's modules into its local/ once it's resolved
    pub(crate) rollout_local: bool,
    /// where `.perl-version` is looked for, when it isn't the root: the environment `bead run
    /// --with` adds to a project runs with the project's perl
    pub(crate) pin_root: Option<PathBuf>,
    /// the project whose `vendor/prefs` the builds follow, when it isn't the cpanfile's
    /// directory: the environment `bead run --with` adds to a project builds as the project does
    pub(crate) prefs_root: Option<PathBuf>,
    /// `bead run --with` in a project: the versions the environment must keep, the
    /// project's snapshot's (hard pins)
    pub(crate) locked: Option<Arc<Locked>>,
    /// `bead run` checked (and installed) the project already: its exec needn't say it's
    /// out of date
    pub(crate) prepared: bool,
    /// worked out once per install: the features installed and where they came from
    pub(crate) features: OnceLock<(Vec<String>, &'static str)>,
    /// worked out once per install: whether it runs the tests of what it builds
    pub(crate) tests_on: OnceLock<bool>,
}

/// The snapshot an environment layered on a project is held to (`Ctx::locked`)
pub(crate) struct Locked {
    pub(crate) snapshot: crate::snapshot::Snapshot,
    /// what a conflict calls it: "the project's cpanfile.snapshot"
    pub(crate) name: String,
    /// the modules `--with` asks for, which a conflict names as its
    pub(crate) extras: Vec<String>,
}

impl Locked {
    /// Each package the snapshot's dists provide at a version, pinned to exactly that version
    pub(crate) fn constraints(&self) -> Vec<crate::resolve::Constraint> {
        let mut out = vec![];
        for d in &self.snapshot.dists {
            for (pkg, v) in &d.provides {
                if let Some(v) = v.as_deref().filter(|v| !v.is_empty() && *v != "undef") {
                    out.push(crate::resolve::Constraint { module: pkg.clone(), req: format!("== {v}"), why: format!("{} ({})", self.name, d.name) });
                }
            }
        }
        out
    }
}

impl Ctx {
    /// A project at `root`, with the cpanfile named for the run (if any)
    pub(crate) fn project_at(root: &Path, cpanfile: Option<PathBuf>, toml: Option<crate::bead_toml::Config>) -> Ctx {
        Ctx { root: Some(root.to_path_buf()), cpanfile, toml: toml.map(Arc::new), ..Default::default() }
    }

    /// A hidden environment's (a script's, a tool's): its own cpanfile at `dir`, no bead.toml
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

    pub(crate) fn toml(&self) -> Option<&crate::bead_toml::Config> {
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

    /// Whether the main CLI's install runs the tests of what it builds: --test / --no-test, else
    /// bead.toml's `test`, else not
    pub(crate) fn tests_on(&self) -> bool {
        *self.tests_on.get_or_init(|| {
            let file = self.toml().and_then(|c| c.test.as_ref().map(|t| (t.value, c.at(t.line))));
            let (on, from) = match (self.opts.test, file) {
                (Some(t), _) => (t, if t { "--test".to_string() } else { "--no-test".to_string() }),
                (None, Some((t, at))) => (t, at),
                (None, None) => (false, "default".to_string()),
            };
            crate::trace::mark(|| format!("setting install.test = {on} ({from})"));
            on
        })
    }

    /// bead.toml's `features`, as written
    pub(crate) fn toml_features(&self) -> Vec<String> {
        self.toml().and_then(|c| c.features.as_ref()).map(|f| f.value.clone()).unwrap_or_default()
    }
}
