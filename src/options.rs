//! The engine's options: what caravan lib install and a project's builder set.

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Install,
    Look,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub cmd: Cmd,
    /// A project's builder, not `caravan lib install`. A satisfied requirement is left alone unless
    /// forced, silently. Every dist's configure requirements are built, as the snapshot pins them.
    /// Strict pins rule out development releases. The command's own error says what couldn't be
    /// found (`App::explain_missing`).
    pub project: bool,
    pub notest: bool,
    pub force: bool,
    pub verbose: bool,
    pub mirrors: Vec<String>,
    pub mirror_only: bool,
    /// Used in place of `mirrors`, `mirror_only` and `mirror_first`. None: none are configured, or
    /// `--cached`.
    pub indexes: Option<crate::indexes::IndexSet>,
    pub mirror_index: Option<String>,
    /// vendor/cache (`mirrors`) and nothing else, not even a cpanfile's `mirror =>`
    pub offline: bool,
    pub cascade_search: bool,
    /// Build into and reuse from this directory. None: the perl's own under caravan's home
    pub artifact_repo: Option<std::path::PathBuf>,
    pub rebuild: bool,
    /// Search the first mirror's index before CPAN MetaDB
    pub mirror_first: bool,
    /// a MetaDB history tie (same version twice) goes to the newest line, not the oldest (a
    /// project)
    pub metadb_newest_first: bool,
    /// What's in the lib the caller installs into already counts as installed
    pub final_lib: Option<String>,
    pub self_contained: bool,
    /// the command takes -f, so a failed test's message names it
    pub force_flag: bool,
    pub skip_installed: bool,
    pub install_types: Vec<String>,
    pub scandeps: bool,
    /// `caravan lib install --dry-run -v`: the plan lists each dist's requirements
    pub scan_requirements: bool,
    pub dev_release: bool,
    pub features: BTreeMap<String, bool>,
    pub pure_perl: bool,
    /// a module in the final lib's arch directory (a compiled build's) doesn't count as installed,
    /// so its pure-Perl build replaces it
    pub replace_compiled: bool,
    /// Whose `vendor/prefs` distroprefs builds follow: project commands only, never `caravan lib`
    pub prefs_project: Option<std::path::PathBuf>,
    /// None: CARAVAN_DISTROPREFS
    pub prefs_dirs: Option<Vec<std::path::PathBuf>>,
    pub settings: crate::settings::Settings,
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
            jobs: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        }
    }
}

/// As cpanm's configure_mirrors: a path from `/` is a file: URL, and a trailing `/` goes
pub fn mirror_url(m: &str) -> String {
    let m = m.trim_end_matches('/');
    if m.starts_with('/') {
        format!("file://{m}")
    } else if std::path::Path::new(m).is_absolute() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors() {
        assert_eq!(mirror_url("/srv/darkpan/"), "file:///srv/darkpan");
        assert_eq!(mirror_url("file:///srv/darkpan"), "file:///srv/darkpan");
        assert_eq!(mirror_url("https://www.cpan.org/"), "https://www.cpan.org");
    }
}
