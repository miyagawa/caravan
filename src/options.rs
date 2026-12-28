//! The engine's options: what bead lib install and a project's builder set.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Install,
    Look,
}

/// Whether a top-level target that's installed and satisfied is left alone (cpm), or
/// resolved and upgraded to what the lookup finds (cpanm)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum KeepSatisfying {
    #[default]
    No,
    /// every target (cpm installing a cpanfile's requirements)
    All,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub cmd: Cmd,
    pub notest: bool,
    pub force: bool,
    pub verbose: bool,
    pub mirrors: Vec<String>,
    pub mirror_only: bool,
    /// the main CLI's package indexes: its lookups, pins and download order, in
    /// place of `mirrors`, `mirror_only` and `mirror_first`. None: a front end's.
    pub indexes: Option<crate::indexes::IndexSet>,
    pub mirror_index: Option<String>,
    /// the main CLI's: a strict `mirror_index` (the snapshot, past cascade) rules out
    /// development releases too, with indexes configured or not
    pub strict_pins_no_dev: bool,
    /// `--cached`: vendor/cache (`mirrors`) and nothing else, not even a cpanfile's
    /// `mirror =>`
    pub offline: bool,
    pub cpanmetadb: String,
    pub cascade_search: bool,
    /// Build into (and reuse prebuilt artifacts from) this artifact repository directory.
    pub artifact_repo: Option<std::path::PathBuf>,
    /// Build again even when the artifact repository has the distribution.
    pub rebuild: bool,
    /// A snapshot will pin every dist's configure deps (carmel, carton, project installs):
    /// build them even for dists that install statically and so don't need them.
    pub pin_configure_deps: bool,
    /// Search the first mirror's index before CPAN MetaDB (a project mirror with CPAN fallback).
    pub mirror_first: bool,
    /// a MetaDB history tie (same version twice) goes to the newest line, as cpm's resolver
    /// does; cpanm (Menlo) takes the oldest
    pub metadb_newest_first: bool,
    /// Build into the artifact repository through a staging lib, then roll out only the targets'
    /// runtime closure into this lib (like `carmel rollout`; cpm's --final-install=runtime).
    pub final_lib: Option<String>,
    /// The caller installs the results from the artifact repository (a main CLI project
    /// install, `bead lib install`, `cpm install`): a build is reported as built
    /// (`Done::Built`), not installed.
    pub store_install: bool,
    /// build against dependencies' blibs instead of installing them into a staging lib
    pub no_staging: bool,
    pub local_lib: Option<String>,
    pub self_contained: bool,
    /// the main CLI: the command takes -f (`bead install`, `bead lib install`), so a failed
    /// test's message names it
    pub force_flag: bool,
    pub skip_installed: bool,
    /// which targets keep an installed version that satisfies them (cpm)
    pub keep_satisfying_targets: KeepSatisfying,
    /// targets are a cpanfile's requirements (bead install, carmel, carton): one that's already
    /// satisfied is skipped silently, as `cpanm --installdeps` does, not "is up to date"
    pub quiet_satisfied_targets: bool,
    pub pod2man: bool,
    pub install_types: Vec<String>,
    pub scandeps: bool,
    /// `bead lib install --dry-run -v`: the plan lists each dist's requirements
    pub scan_requirements: bool,
    /// the caller reports what was installed (the main CLI)
    pub no_summary: bool,
    /// the caller says why a fetch failed, once, after the run (a main CLI project command's
    /// error): the failed step is marked without the reason, and only where steps are shown
    pub fetch_failures_explained: bool,
    pub verify: bool,
    pub dev_release: bool,
    pub metacpan: bool,
    pub features: BTreeMap<String, bool>,
    pub pure_perl: bool,
    /// with `pure_perl` (`bead lib install --pure-perl`): a module installed in the final
    /// lib's arch directory (a compiled build's) doesn't count as installed, so its
    /// pure-Perl build replaces it
    pub replace_compiled: bool,
    /// The project whose committed `vendor/prefs` distroprefs builds follow: project
    /// commands only, never `bead lib`, cpanm or cpm (distroprefs::for_project)
    pub prefs_project: Option<std::path::PathBuf>,
    /// The prefs directories after vendor/prefs, when the main CLI worked them out
    /// (`Ctx::distroprefs`); None: BEAD_DISTROPREFS
    pub prefs_dirs: Option<Vec<std::path::PathBuf>>,
    /// `disable`, `perl.download`, the cooldown and the timeouts: a main CLI project's
    /// (`Ctx::settings`), else the command line's and the environment's
    pub settings: crate::settings::Settings,
    pub argv: Vec<String>,
    /// the main CLI's targets, typed (`crate::target`); when there are none, `argv` read as
    /// the front ends read it
    pub targets: Vec<crate::engine::Target>,
    pub jobs: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            cmd: Cmd::Install,
            notest: false,
            force: false,
            verbose: false,
            mirrors: vec![],
            mirror_only: false,
            indexes: None,
            strict_pins_no_dev: false,
            offline: false,
            mirror_index: None,
            cpanmetadb: "https://cpanmetadb.plackperl.org/v1.0/".into(),
            cascade_search: false,
            artifact_repo: None,
            rebuild: false,
            pin_configure_deps: false,
            mirror_first: false,
            metadb_newest_first: false,
            final_lib: None,
            store_install: false,
            no_staging: false,
            local_lib: None,
            self_contained: false,
            force_flag: false,
            skip_installed: true,
            keep_satisfying_targets: KeepSatisfying::No,
            quiet_satisfied_targets: false,
            pod2man: true,
            install_types: vec!["requires".into()],
            scandeps: false,
            scan_requirements: false,
            no_summary: false,
            fetch_failures_explained: false,
            verify: false,
            dev_release: false,
            metacpan: false,
            features: BTreeMap::new(),
            pure_perl: false,
            replace_compiled: false,
            prefs_project: None,
            prefs_dirs: None,
            settings: crate::settings::Settings::env(),
            argv: vec![],
            targets: vec![],
            jobs: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        }
    }
}

/// A mirror as cpanm's configure_mirrors takes it: a path from `/` is a file: URL, and a
/// trailing `/` goes
pub fn mirror_url(m: &str) -> String {
    let m = m.trim_end_matches('/');
    if m.starts_with('/') {
        format!("file://{m}")
    } else if std::path::Path::new(m).is_absolute() {
        // a path with a drive (Windows)
        crate::http::file_url(std::path::Path::new(m.trim_end_matches('\\')))
    } else {
        m.to_string()
    }
}

pub fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(h) = std::env::var("HOME") {
            return format!("{h}/{rest}");
        }
    } else if p == "~"
        && let Ok(h) = std::env::var("HOME") {
            return h;
        }
    p.to_string()
}

impl Options {
    /// The step timeouts: the settings' (BEAD_*_TIMEOUT, bead.toml); without one, a
    /// configure runs for up to 300s without output
    pub fn timeouts(&self) -> crate::settings::Timeouts {
        let t = self.settings.timeouts();
        crate::settings::Timeouts { configure: if self.settings.configure_timeout_given() { t.configure } else { crate::settings::MAIN_CLI_CONFIGURE_TIMEOUT }, ..t }
    }
}

/// An option cpanm's Getopt::Long can't take: it warns, and cpanm goes on without it
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configure_timeout_defaults() {
        // tests run with no BEAD_CONFIGURE_TIMEOUT and no bead.toml
        if std::env::var_os("BEAD_CONFIGURE_TIMEOUT").is_some() {
            return;
        }
        let o = Options::default();
        assert_eq!(o.timeouts().configure, crate::settings::MAIN_CLI_CONFIGURE_TIMEOUT, "longer than cpanm's 60s");
    }

    #[test]
    fn mirrors() {
        assert_eq!(mirror_url("/srv/darkpan/"), "file:///srv/darkpan");
        assert_eq!(mirror_url("file:///srv/darkpan"), "file:///srv/darkpan");
        assert_eq!(mirror_url("https://www.cpan.org/"), "https://www.cpan.org");
    }
}
