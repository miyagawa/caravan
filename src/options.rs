//! cpanm's command line (Getopt::Long with bundling), parsed into Options.

// stage 5b deletes this: the front ends are aliases now (src/alias.rs)
#![allow(dead_code)]

use anyhow::{bail, Result};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    Install,
    Info,
    Look,
    Uninstall,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Help,
    Version,
    SelfUpgrade,
}

/// Whether a top-level target that's installed and satisfied is left alone (cpm), or
/// resolved and upgraded to what the lookup finds (cpanm)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum KeepSatisfying {
    #[default]
    No,
    /// targets with a version range (`cpm install 'Foo~> 1.0'`)
    Ranged,
    /// every target (cpm installing a cpanfile's requirements)
    All,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub cmd: Cmd,
    pub action: Option<Action>,
    pub notest: bool,
    pub test_only: bool,
    pub installdeps: bool,
    pub force: bool,
    pub sudo: bool,
    pub verbose: bool,
    pub quiet: bool,
    pub interactive: bool,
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
    /// an explicit lookup order (cpm's `--resolver`); empty: cpanm's
    pub resolvers: Vec<crate::engine::Lookup>,
    /// whether the usual lookups come after `resolvers`: Some(false), never, even with no
    /// resolver; Some(true), always; None, unless a resolver that isn't a set of pins is given
    pub default_resolvers: Option<bool>,
    /// --perl: the perl to install for
    pub perl: Option<String>,
    pub local_lib: Option<String>,
    pub self_contained: bool,
    /// cpm's --target-perl: resolve as if the perl were this version (core modules and
    /// `requires 'perl'` from its Module::CoreList entry); implies self_contained
    pub target_perl: Option<String>,
    pub exclude_vendor: bool,
    /// the main CLI: the command takes -f (`bead install`, `bead lib install`), so a failed
    /// test's message names it
    pub force_flag: bool,
    /// --configure-timeout / --build-timeout / --test-timeout (cpanm, cpm); None: the
    /// settings' (`Options::timeouts`)
    pub configure_timeout: Option<u64>,
    pub build_timeout: Option<u64>,
    pub test_timeout: Option<u64>,
    pub uninstall_shadows: bool,
    pub skip_installed: bool,
    pub skip_satisfied: bool,
    /// which targets keep an installed version that satisfies them (cpm)
    pub keep_satisfying_targets: KeepSatisfying,
    /// targets are a cpanfile's requirements (bead install, carmel, carton): one that's already
    /// satisfied is skipped silently, as `cpanm --installdeps` does, not "is up to date"
    pub quiet_satisfied_targets: bool,
    /// honor a dist's `x_static_install: 1` (cpanm's --static-install; on by default)
    pub static_install: bool,
    pub pod2man: bool,
    pub install_types: Vec<String>,
    pub with_develop: bool,
    pub with_configure: bool,
    pub showdeps: bool,
    pub scandeps: bool,
    /// `bead lib install --dry-run -v`: the plan lists each dist's requirements
    pub scan_requirements: bool,
    /// work directories older than this many days are removed (cpanm --auto-cleanup)
    pub auto_cleanup: u64,
    /// the caller reports what was installed (the main CLI)
    pub no_summary: bool,
    /// build.log as cpanm-reporter reads cpanm's (`bead cpanm`): each dist's lines in one
    /// block, `Entering Foo-1.0` relative to the work directory, which links each unpacked
    /// dist under its own name (`latest-build/Foo-1.0/MYMETA.json`)
    pub cpanm_log: bool,
    /// the main CLI's renderers, by `event::verbosity` (the status line on a terminal, a
    /// summary otherwise, cpanm's step lines with -v), or a front end's (cpanm's lines);
    /// and whose wording the engine's own errors take (`Ui::full_stop`)
    pub ui: crate::event::Ui,
    /// the caller says why a fetch failed, once, after the run (a main CLI project command's
    /// error): the failed step is marked without the reason, and only where steps are shown
    pub fetch_failures_explained: bool,
    /// --format for --scandeps: tree (default), dists, json, yaml; plan for `bead lib install --dry-run`
    pub format: String,
    pub save_dists: Option<String>,
    pub skip_configure: bool,
    pub verify: bool,
    pub dev_release: bool,
    /// modules whose dev releases count (cpm's `Module@dev`, a cpanfile's `dev => 1`)
    pub dev_modules: Vec<String>,
    pub metacpan: bool,
    pub build_args: BTreeMap<String, String>,
    pub features: BTreeMap<String, bool>,
    pub pure_perl: bool,
    /// with `pure_perl` (`bead lib install --pure-perl`): a module installed in the final
    /// lib's arch directory (a compiled build's) doesn't count as installed, so its
    /// pure-Perl build replaces it
    pub replace_compiled: bool,
    pub cpanfile_path: String,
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
            action: None,
            notest: false,
            test_only: false,
            installdeps: false,
            force: false,
            sudo: false,
            verbose: false,
            quiet: false,
            interactive: false,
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
            resolvers: vec![],
            default_resolvers: None,
            perl: None,
            local_lib: None,
            self_contained: false,
            target_perl: None,
            exclude_vendor: false,
            force_flag: false,
            configure_timeout: None,
            build_timeout: None,
            test_timeout: None,
            uninstall_shadows: false, // only default on perl < 5.12
            skip_installed: true,
            skip_satisfied: false,
            keep_satisfying_targets: KeepSatisfying::No,
            quiet_satisfied_targets: false,
            static_install: true,
            pod2man: true,
            install_types: vec!["requires".into()],
            with_develop: false,
            with_configure: false,
            showdeps: false,
            scandeps: false,
            scan_requirements: false,
            auto_cleanup: 7,
            no_summary: false,
            cpanm_log: false,
            ui: crate::event::Ui::Compat,
            fetch_failures_explained: false,
            format: "tree".into(),
            save_dists: None,
            skip_configure: false,
            verify: false,
            dev_release: false,
            dev_modules: vec![],
            metacpan: false,
            build_args: BTreeMap::new(),
            features: BTreeMap::new(),
            pure_perl: false,
            replace_compiled: false,
            cpanfile_path: "cpanfile".into(),
            prefs_project: None,
            prefs_dirs: None,
            settings: crate::settings::Settings::env(),
            argv: vec![],
            targets: vec![],
            jobs: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4),
        }
    }
}

fn maybe_abs(p: &str) -> String {
    if p == "_" || p.starts_with('/') || p.starts_with('~') {
        return expand_tilde(p);
    }
    std::env::current_dir().map(|d| d.join(p).to_string_lossy().into_owned()).unwrap_or_else(|_| p.to_string())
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

/// cpanm's load_argv_from_fh: targets a line, split on whitespace, with what follows a
/// `#` left out (a line that's only `#` too)
pub fn targets_from(r: impl std::io::BufRead) -> Vec<String> {
    r.lines().map_while(Result::ok).flat_map(|l| l.split('#').next().unwrap_or("").split_whitespace().map(String::from).collect::<Vec<_>>()).collect()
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

/// Options that take a value: long names (and short aliases).
const WITH_VALUE: &[&str] = &[
    "perl", "local-lib", "l", "local-lib-contained", "L", "mirror", "mirror-index", "from", "M",
    "cpanmetadb", "auto-cleanup", "format", "save-dists", "configure-timeout", "build-timeout",
    "test-timeout", "with-feature", "without-feature", "cpanfile", "configure-args", "build-args",
    "test-args", "install-args", "jobs", "j",
];

fn short_to_long(c: char) -> Option<&'static str> {
    Some(match c {
        'f' => "force",
        'n' => "notest",
        'S' => "sudo",
        'v' => "verbose",
        'q' => "quiet",
        'h' => "help",
        'V' => "version",
        'l' => "local-lib",
        'L' => "local-lib-contained",
        'M' => "from",
        'i' => "install",
        'U' => "uninstall",
        'j' => "jobs",
        _ => return None,
    })
}

impl Options {
    /// The step timeouts: the command line's, else the settings' (BEAD_*_TIMEOUT, bead.toml);
    /// with neither, the main CLI configures for up to 300s without output, the front ends 60s
    pub fn timeouts(&self) -> crate::settings::Timeouts {
        let t = self.settings.timeouts();
        crate::settings::Timeouts {
            configure: self.configure_timeout.unwrap_or(if self.ui == crate::event::Ui::MainCli && !self.settings.configure_timeout_given() { crate::settings::MAIN_CLI_CONFIGURE_TIMEOUT } else { t.configure }),
            build: self.build_timeout.unwrap_or(t.build),
            test: self.test_timeout.unwrap_or(t.test),
        }
    }

    pub fn parse(args: &[String]) -> Result<Options> {
        Options::parse_with_env(args, std::env::var("PERL_CPANM_OPT").ok().as_deref())
    }

    /// cpanm puts PERL_CPANM_OPT before the command line, so the command line wins.
    pub fn parse_with_env(args: &[String], env_opt: Option<&str>) -> Result<Options> {
        let mut o = Options::default();
        let mut all: Vec<String> = env_opt.unwrap_or("").split_whitespace().map(String::from).collect();
        all.extend(args.iter().cloned());
        let mut i = 0;
        let mut rest = vec![];
        while i < all.len() {
            let a = all[i].clone();
            i += 1;
            if a == "--" {
                rest.extend(all[i..].iter().cloned());
                break;
            }
            if let Some(long) = a.strip_prefix("--") {
                let (name, inline) = match long.split_once('=') {
                    Some((n, v)) => (n.to_string(), Some(v.to_string())),
                    None => (long.to_string(), None),
                };
                let val = if WITH_VALUE.contains(&name.as_str()) {
                    match inline {
                        Some(v) => Some(v),
                        None => {
                            if i >= all.len() {
                                warn_option(format!("Option {name} requires an argument"));
                                continue;
                            }
                            i += 1;
                            Some(all[i - 1].clone())
                        }
                    }
                } else {
                    None
                };
                if let Err(e) = o.apply(&name, val) {
                    warn_option(e);
                }
            } else if a.len() > 1 && a.starts_with('-') {
                let chars: Vec<char> = a[1..].chars().collect();
                let mut j = 0;
                while j < chars.len() {
                    let c = chars[j];
                    j += 1;
                    let Some(long) = short_to_long(c) else {
                        warn_option(format!("Unknown option: {c}"));
                        continue;
                    };
                    if WITH_VALUE.contains(&long) {
                        let v: String = if j < chars.len() {
                            let v = chars[j..].iter().collect();
                            j = chars.len();
                            v
                        } else {
                            if i >= all.len() {
                                warn_option(format!("Option {c} requires an argument"));
                                continue;
                            }
                            i += 1;
                            all[i - 1].clone()
                        };
                        if let Err(e) = o.apply(long, Some(v)) {
                            warn_option(e);
                        }
                    } else if let Err(e) = o.apply(long, None) {
                        warn_option(e);
                    }
                }
            } else {
                rest.push(a);
            }
        }
        o.argv = rest;
        Ok(o)
    }

    fn apply(&mut self, name: &str, val: Option<String>) -> Result<()> {
        let v = || val.clone().unwrap_or_default();
        // negatable boolean options: --foo / --no-foo / --nofoo
        if NEGATABLE.contains(&name) {
            return self.set_bool(name, true);
        }
        let negated = name.strip_prefix("no-").or_else(|| name.strip_prefix("no"));
        if let Some(base) = negated
            && NEGATABLE.contains(&base) {
                return self.set_bool(base, false);
            }
        match name {
            // not negatable, as in cpanm: --no-verbose is an unknown option
            "v" | "verbose" => self.verbose = true,
            "f" | "force" => {
                self.skip_installed = false;
                self.force = true;
            }
            "test-only" => {
                self.notest = false;
                self.skip_installed = false;
                self.test_only = true;
            }
            "h" | "help" => self.action = Some(Action::Help),
            "V" | "version" => self.action = Some(Action::Version),
            "perl" => self.perl = Some(v()),
            "l" | "local-lib" => self.local_lib = Some(maybe_abs(&v())),
            "L" | "local-lib-contained" => {
                self.local_lib = Some(maybe_abs(&v()));
                self.self_contained = true;
                self.pod2man = false;
            }
            "mirror" => self.mirrors.push(v()),
            "mirror-index" => self.mirror_index = Some(maybe_abs(&v())),
            "M" | "from" => {
                self.mirrors = vec![v()];
                self.mirror_only = true;
            }
            "cpanmetadb" => self.cpanmetadb = v(),
            "installdeps" => self.installdeps = true,
            "reinstall" => self.skip_installed = false,
            "i" | "install" => self.cmd = Cmd::Install,
            "info" => self.cmd = Cmd::Info,
            "look" => {
                self.cmd = Cmd::Look;
                self.skip_installed = false;
            }
            "U" | "uninstall" => self.cmd = Cmd::Uninstall,
            "self-upgrade" => self.action = Some(Action::SelfUpgrade),
            "auto-cleanup" => self.auto_cleanup = v().parse().unwrap_or(7),
            "format" => self.format = v(),
            "scandeps" => self.scandeps = true,
            "showdeps" => {
                self.showdeps = true;
                self.skip_installed = false;
            }
            "save-dists" => self.save_dists = Some(maybe_abs(&v())),
            "configure-timeout" => self.configure_timeout = v().parse().ok(),
            "build-timeout" => self.build_timeout = v().parse().ok(),
            "test-timeout" => self.test_timeout = v().parse().ok(),
            "with-develop" => self.with_develop = true,
            "without-develop" => self.with_develop = false,
            "with-configure" => self.with_configure = true,
            "without-configure" => self.with_configure = false,
            "with-feature" => {
                self.features.insert(v(), true);
            }
            "without-feature" => {
                self.features.insert(v(), false);
            }
            "with-all-features" => {
                self.features.insert("__all".into(), true);
            }
            "cpanfile" => self.cpanfile_path = v(),
            "with-recommends" | "with-suggests" => {
                let t = name.trim_start_matches("with-").to_string();
                if !self.install_types.contains(&t) {
                    self.install_types.push(t);
                }
            }
            "without-recommends" | "without-suggests" => {
                let t = name.trim_start_matches("without-");
                self.install_types.retain(|x| x != t);
            }
            "configure-args" | "build-args" | "test-args" | "install-args" => {
                self.build_args.insert(name.trim_end_matches("-args").to_string(), v());
            }
            "j" | "jobs" => self.jobs = v().parse().unwrap_or(self.jobs).max(1),
            other => bail!("Unknown option: {other}"),
        }
        Ok(())
    }

    fn set_bool(&mut self, name: &str, b: bool) -> Result<()> {
        match name {
            "n" | "notest" => self.notest = b,
            "S" | "sudo" => self.sudo = b,
            "verify" => self.verify = b,
            "q" | "quiet" => self.quiet = b,
            "self-contained" => self.self_contained = b,
            "exclude-vendor" => self.exclude_vendor = b,
            "mirror-only" => self.mirror_only = b,
            "cascade-search" => self.cascade_search = b,
            // accepted for compatibility, nothing to do: bead doesn't prompt
            "prompt" => {}
            "skip-installed" => self.skip_installed = b,
            "skip-satisfied" => self.skip_satisfied = b,
            "interactive" => self.interactive = b,
            "uninst-shadows" => self.uninstall_shadows = b,
            "lwp" | "wget" | "curl" => {}
            "man-pages" => self.pod2man = b,
            "skip-configure" => self.skip_configure = b,
            "static-install" => self.static_install = b,
            "dev" => self.dev_release = b,
            "metacpan" => self.metacpan = b,
            "report-perl-version" => {}
            "pp" | "pureperl" => self.pure_perl = b,
            _ => bail!("Unknown option: {name}"),
        }
        Ok(())
    }
}

/// An option cpanm's Getopt::Long can't take: it warns, and cpanm goes on without it
fn warn_option(e: impl std::fmt::Display) {
    eprintln!("{e}");
}

const NEGATABLE: &[&str] = &[
    "notest", "n", "sudo", "S", "verify", "quiet", "q", "self-contained", "exclude-vendor",
    "mirror-only", "cascade-search", "prompt", "skip-installed", "skip-satisfied", "interactive",
    "uninst-shadows", "lwp", "wget", "curl", "man-pages", "skip-configure", "static-install", "dev",
    "metacpan", "report-perl-version", "pp", "pureperl",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Options {
        Options::parse_with_env(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), None).unwrap()
    }

    #[test]
    fn configure_timeout_defaults() {
        // tests run with no BEAD_CONFIGURE_TIMEOUT and no bead.toml
        if std::env::var_os("BEAD_CONFIGURE_TIMEOUT").is_some() {
            return;
        }
        let mut o = p(&["Foo"]);
        assert_eq!(o.timeouts().configure, 60, "a front end keeps cpanm's");
        o.ui = crate::event::Ui::MainCli;
        assert_eq!(o.timeouts().configure, crate::settings::MAIN_CLI_CONFIGURE_TIMEOUT, "the main CLI waits longer");
        let o = Options { ui: crate::event::Ui::MainCli, ..p(&["--configure-timeout", "30", "Foo"]) };
        assert_eq!(o.timeouts().configure, 30, "a flag wins");
    }

    #[test]
    fn parse() {
        let o = p(&["-nq", "-L", "/tmp/x", "--mirror", "http://m/", "Foo", "--no-notest", "--reinstall"]);
        assert!(!o.notest);
        assert!(o.quiet);
        assert!(o.self_contained);
        assert_eq!(o.local_lib.as_deref(), Some("/tmp/x"));
        assert_eq!(o.mirrors, vec!["http://m/"]);
        assert_eq!(o.argv, vec!["Foo"]);
        assert!(!o.skip_installed);
        let o = p(&["-Uf", "Foo", "--with-feature=x", "--test-args=-j1"]);
        assert_eq!(o.cmd, Cmd::Uninstall);
        assert!(o.force);
        assert_eq!(o.features.get("x"), Some(&true));
        assert_eq!(o.build_args.get("test").map(|s| s.as_str()), Some("-j1"));
        // an option cpanm doesn't take is warned about and skipped, as Getopt::Long does
        let o = p(&["--unknown-option", "--no-verbose", "-Z", "Foo"]);
        assert_eq!(o.argv, vec!["Foo"]);
        assert!(!o.verbose);
        let o = Options::parse_with_env(&["--no-notest".to_string()], Some("-q --notest")).unwrap();
        assert!(!o.notest && o.quiet);
    }

    #[test]
    fn stdin_targets() {
        let text = "# from cpan-outdated\nPlack\n  Moo  Try::Tiny # two\n#\n\nFoo@1.0\n";
        assert_eq!(targets_from(text.as_bytes()), vec!["Plack", "Moo", "Try::Tiny", "Foo@1.0"]);
    }

    #[test]
    fn mirrors() {
        assert_eq!(mirror_url("/srv/darkpan/"), "file:///srv/darkpan");
        assert_eq!(mirror_url("file:///srv/darkpan"), "file:///srv/darkpan");
        assert_eq!(mirror_url("https://www.cpan.org/"), "https://www.cpan.org");
    }
}
