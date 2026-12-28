//! The engine's options: what bead lib install and a project's builder set.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Install,
    Look,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub cmd: Cmd,
    /// A project's builder (`App::engine_options`), not `bead lib install`. The targets are
    /// a cpanfile's requirements: one that's satisfied already is left alone unless forced,
    /// and silently. A snapshot will pin every dist's configure requirements, so they're
    /// built even for a dist that installs statically and doesn't need them. Strict pins
    /// (the snapshot, past cascade) rule out development releases. And the command's own
    /// error says what couldn't be found or fetched, and why (`App::explain_missing`), so
    /// the failed step is marked without the reason, and only where steps are shown.
    pub project: bool,
    pub notest: bool,
    pub force: bool,
    pub verbose: bool,
    pub mirrors: Vec<String>,
    pub mirror_only: bool,
    /// the main CLI's package indexes: its lookups, pins and download order, in
    /// place of `mirrors`, `mirror_only` and `mirror_first`. None: none are configured, or
    /// `--cached`.
    pub indexes: Option<crate::indexes::IndexSet>,
    pub mirror_index: Option<String>,
    /// `--cached`: vendor/cache (`mirrors`) and nothing else, not even a cpanfile's
    /// `mirror =>`
    pub offline: bool,
    pub cascade_search: bool,
    /// Build into (and reuse prebuilt artifacts from) this artifact repository directory.
    /// None: the perl's own under bead's home (its pure-Perl one with `pure_perl`, or when
    /// the shell asks for pure-Perl builds)
    pub artifact_repo: Option<std::path::PathBuf>,
    /// Build again even when the artifact repository has the distribution.
    pub rebuild: bool,
    /// Search the first mirror's index before CPAN MetaDB (a project mirror with CPAN fallback).
    pub mirror_first: bool,
    /// a MetaDB history tie (same version twice) goes to the newest line (`bead lib
    /// install`), not the oldest (a project)
    pub metadb_newest_first: bool,
    /// The lib the caller installs the targets' runtime closure into, from the artifact
    /// repository: what's in it already counts as installed
    pub final_lib: Option<String>,
    pub self_contained: bool,
    /// the command takes -f (`bead install`, `bead lib install`), so a failed test's message
    /// names it
    pub force_flag: bool,
    pub skip_installed: bool,
    pub install_types: Vec<String>,
    pub scandeps: bool,
    /// `bead lib install --dry-run -v`: the plan lists each dist's requirements
    pub scan_requirements: bool,
    pub dev_release: bool,
    pub features: BTreeMap<String, bool>,
    pub pure_perl: bool,
    /// with `pure_perl` (`bead lib install --pure-perl`): a module installed in the final
    /// lib's arch directory (a compiled build's) doesn't count as installed, so its
    /// pure-Perl build replaces it
    pub replace_compiled: bool,
    /// The project whose committed `vendor/prefs` distroprefs builds follow: project
    /// commands only, never `bead lib` (distroprefs::for_project)
    pub prefs_project: Option<std::path::PathBuf>,
    /// The prefs directories after vendor/prefs, when the main CLI worked them out
    /// (`Ctx::distroprefs`); None: BEAD_DISTROPREFS
    pub prefs_dirs: Option<Vec<std::path::PathBuf>>,
    /// `disable`, `perl.download`, the cooldown and the timeouts: a main CLI project's
    /// (`Ctx::settings`), else the command line's and the environment's
    pub settings: crate::settings::Settings,
    /// the targets, typed (`crate::target`)
    pub targets: Vec<crate::engine::Target>,
    pub jobs: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            cmd: Cmd::Install,
            project: false,
            notest: false,
            force: false,
            verbose: false,
            mirrors: vec![],
            mirror_only: false,
            indexes: None,
            offline: false,
            mirror_index: None,
            cascade_search: false,
            artifact_repo: None,
            rebuild: false,
            mirror_first: false,
            metadb_newest_first: false,
            final_lib: None,
            self_contained: false,
            force_flag: false,
            skip_installed: true,
            install_types: vec!["requires".into()],
            scandeps: false,
            scan_requirements: false,
            dev_release: false,
            features: BTreeMap::new(),
            pure_perl: false,
            replace_compiled: false,
            prefs_project: None,
            prefs_dirs: None,
            settings: crate::settings::Settings::env(),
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
