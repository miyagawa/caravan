//! The settings read below the project's install, where no `Ctx` reaches: `disable` (the
//! engine, the rollout, unpacking, distroprefs), `perl.download` (perl selection), the
//! cooldown (the picker) and the step timeouts (the engine). A `Settings` is the command
//! line's and the BEAD_ variables' values (BEAD_DISABLE, BEAD_NO_PERL_DOWNLOAD, BEAD_COOLDOWN,
//! BEAD_COOLDOWN_EXEMPT, BEAD_CONFIGURE_TIMEOUT, BEAD_BUILD_TIMEOUT, BEAD_TEST_TIMEOUT,
//! BEAD_RETRIES, BEAD_INDEX_MAX_AGE), and for a
//! main CLI project its bead.toml under them. Each install carries its own (`Ctx::settings`,
//! then `Options::settings` into the engine and the Picker), so only the project's work sees
//! its bead.toml: the front ends, `bead lib`, scripts' and tools' environments get
//! `Settings::env()`. Each value is worked out once, when first read.

use crate::bead_toml::{env_bool, env_list, pick, show_list, Config};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub struct Settings(Arc<Inner>);

struct Inner {
    /// the project's bead.toml; None: the command line and the environment alone
    file: Option<Arc<Config>>,
    disable: OnceLock<Vec<String>>,
    perl_download: OnceLock<(bool, String)>,
    cooldown: OnceLock<crate::cooldown::Policy>,
    timeouts: OnceLock<Result<Timeouts, String>>,
    retries: OnceLock<Result<u32, String>>,
    index_max_age: OnceLock<Result<u64, String>>,
}

/// How many more times a download that failed in a way that can pass (a 5xx or 429, a
/// timeout, a dropped connection) is tried, by default
pub const RETRIES: u32 = 2;

/// Seconds a configure, build or test step may go without output; 0: no limit
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeouts {
    pub configure: u64,
    pub build: u64,
    pub test: u64,
}

impl Default for Timeouts {
    /// cpanm's
    fn default() -> Timeouts {
        Timeouts { configure: 60, build: 3600, test: 1800 }
    }
}

/// The main CLI's configure timeout when none is set: a Makefile.PL that compiles a library
/// without a word (JavaScript::QuickJS) can take over cpanm's 60s while other dists build
/// beside it. The front ends keep cpanm's.
pub const MAIN_CLI_CONFIGURE_TIMEOUT: u64 = 300;

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").field("file", &self.0.file.as_ref().map(|c| &c.path)).finish()
    }
}

impl Default for Settings {
    fn default() -> Settings {
        Settings::env()
    }
}

impl Settings {
    /// The command line's and the environment's, for work that isn't a main CLI project's
    pub fn env() -> Settings {
        static ENV: OnceLock<Settings> = OnceLock::new();
        ENV.get_or_init(|| Settings::new(None)).clone()
    }

    /// A main CLI project's: its bead.toml under the command line and the environment
    pub fn project(file: Arc<Config>) -> Settings {
        Settings::new(Some(file))
    }

    fn new(file: Option<Arc<Config>>) -> Settings {
        Settings(Arc::new(Inner { file, disable: OnceLock::new(), perl_download: OnceLock::new(), cooldown: OnceLock::new(), timeouts: OnceLock::new(), retries: OnceLock::new(), index_max_age: OnceLock::new() }))
    }

    fn file(&self) -> Option<&Config> {
        self.0.file.as_deref()
    }

    /// BEAD_TRACE names where a project's settings come from; the rest have no bead.toml
    fn traced(&self) -> bool {
        self.0.file.is_some()
    }

    /// BEAD_DISABLE, else bead.toml's `disable`, else none
    pub fn disable(&self) -> &[String] {
        self.0.disable.get_or_init(|| {
            let file = self.file().and_then(|c| c.layer(&c.disable));
            pick("install.disable", self.traced(), [env_list("BEAD_DISABLE").map(|l| (l, "BEAD_DISABLE".into())), file], vec![], |l| show_list(l))
        })
    }

    /// BEAD_DISABLE=static,make-j,split-deps,cc-probe,par-rollout,config-first,mm-shell,mm-dirs,
    /// mm-noop,quiet-cc,plenv-shim (or all), or bead.toml's `disable`: turn off one of bead's departures from cpanm's
    /// build, to measure what it's worth
    pub fn disabled(&self, name: &str) -> bool {
        self.disable().iter().any(|s| s == name || s == "all")
    }

    /// Whether bead may download a perl it needs, and why not: BEAD_NO_PERL_DOWNLOAD, else
    /// bead.toml's `perl.download`, else it may
    fn perl_download(&self) -> &(bool, String) {
        self.0.perl_download.get_or_init(|| {
            let env = env_bool("BEAD_NO_PERL_DOWNLOAD").map(|no| ((!no, "BEAD_NO_PERL_DOWNLOAD is set".to_string()), "BEAD_NO_PERL_DOWNLOAD".to_string()));
            let file = self.file().and_then(|c| c.perl_download.as_ref().map(|s| ((s.value, format!("{} sets perl.download = false", c.at(s.line))), c.at(s.line))));
            pick("perl.download", self.traced(), [env, file], (true, String::new()), |(on, _)| on.to_string())
        })
    }

    /// Why a missing perl isn't downloaded; None when it may be
    pub fn perl_download_off(&self) -> Option<&str> {
        let (on, why) = self.perl_download();
        (!on).then_some(why.as_str())
    }

    /// The cooldown in effect; one that doesn't parse ends the command (`check` says so at
    /// startup; this is for a caller that didn't)
    pub fn cooldown(&self) -> &crate::cooldown::Policy {
        self.0.cooldown.get_or_init(|| {
            crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref()).unwrap_or_else(|e| {
                eprintln!("error: {e}");
                std::process::exit(2)
            })
        })
    }

    /// The step timeouts: BEAD_CONFIGURE_TIMEOUT / BEAD_BUILD_TIMEOUT / BEAD_TEST_TIMEOUT,
    /// else bead.toml's `configure-timeout` / `build-timeout` / `test-timeout`, else cpanm's
    /// (a front end's --configure-timeout and the rest win over them: `Options::timeouts`).
    /// An error when a variable isn't a number (`check` says so at startup)
    fn timeouts_checked(&self) -> &Result<Timeouts, String> {
        self.0.timeouts.get_or_init(|| {
            let d = Timeouts::default();
            let one = |key: &str, var: &str, get: fn(&Config) -> &Option<crate::bead_toml::Setting<u64>>, default: u64| -> Result<u64, String> {
                let env = crate::bead_toml::env_secs(var)?.map(|n| (n, var.to_string()));
                let file = self.file().and_then(|c| c.layer(get(c)));
                Ok(pick(key, self.traced(), [env, file], default, u64::to_string))
            };
            Ok(Timeouts {
                configure: one("install.configure-timeout", "BEAD_CONFIGURE_TIMEOUT", |c| &c.configure_timeout, d.configure)?,
                build: one("install.build-timeout", "BEAD_BUILD_TIMEOUT", |c| &c.build_timeout, d.build)?,
                test: one("install.test-timeout", "BEAD_TEST_TIMEOUT", |c| &c.test_timeout, d.test)?,
            })
        })
    }

    /// Whether BEAD_CONFIGURE_TIMEOUT or bead.toml's `configure-timeout` sets the configure
    /// timeout (else the main CLI uses its own default, `MAIN_CLI_CONFIGURE_TIMEOUT`)
    pub fn configure_timeout_given(&self) -> bool {
        matches!(crate::bead_toml::env_secs("BEAD_CONFIGURE_TIMEOUT"), Ok(Some(_))) || self.file().is_some_and(|c| c.layer(&c.configure_timeout).is_some())
    }

    /// The step timeouts in effect (`timeouts_checked`); a bad variable a caller didn't
    /// `check` ends the command
    pub fn timeouts(&self) -> Timeouts {
        self.timeouts_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        })
    }

    /// The download retries: BEAD_RETRIES, else bead.toml's `install.retries`, else
    /// `RETRIES`. An error when the variable isn't a number (`check` says so at startup)
    fn retries_checked(&self) -> &Result<u32, String> {
        self.0.retries.get_or_init(|| {
            let env = match std::env::var("BEAD_RETRIES") {
                Ok(v) if !v.trim().is_empty() => Some((v.trim().parse::<u32>().map_err(|_| format!("BEAD_RETRIES must be a number of retries (0: none), not {v:?}"))?, "BEAD_RETRIES".to_string())),
                _ => None,
            };
            let file = self.file().and_then(|c| c.layer(&c.retries));
            Ok(pick("install.retries", self.traced(), [env, file], RETRIES, u32::to_string))
        })
    }

    /// The download retries in effect (`retries_checked`); a bad BEAD_RETRIES a caller
    /// didn't `check` ends the command
    pub fn retries(&self) -> u32 {
        self.retries_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        })
    }

    /// How long a package index's cached copy is used without asking its server whether
    /// it's still current, in seconds: BEAD_INDEX_MAX_AGE, else bead.toml's
    /// `install.index-max-age`, else 0 (asked on every run that looks modules up). An error
    /// when the variable isn't an age (`check` says so at startup)
    fn index_max_age_checked(&self) -> &Result<u64, String> {
        self.0.index_max_age.get_or_init(|| {
            let env = match std::env::var("BEAD_INDEX_MAX_AGE") {
                Ok(v) if !v.trim().is_empty() => Some((
                    crate::bead_toml::parse_age(&v).map_err(|_| format!("BEAD_INDEX_MAX_AGE must be a time such as 1h or 30m, or a number of seconds (0: check on every run), not {v:?}"))?,
                    "BEAD_INDEX_MAX_AGE".to_string(),
                )),
                _ => None,
            };
            let file = self.file().and_then(|c| c.layer(&c.index_max_age));
            Ok(pick("install.index-max-age", self.traced(), [env, file], 0, u64::to_string))
        })
    }

    /// The index max age in effect (`index_max_age_checked`); a bad BEAD_INDEX_MAX_AGE a
    /// caller didn't `check` ends the command
    pub fn index_max_age(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.index_max_age_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        }))
    }

    /// Check the settings that can be wrong, at startup: a bad BEAD_COOLDOWN or bead.toml
    /// `cooldown` fails the command before it does anything, not when the first release is
    /// looked up, a bad BEAD_*_TIMEOUT before the first build, and a bad
    /// BEAD_RETRIES or BEAD_INDEX_MAX_AGE before the first download
    pub fn check(&self) -> Result<(), String> {
        crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref())?;
        self.retries_checked().clone()?;
        self.index_max_age_checked().clone()?;
        self.timeouts_checked().clone().map(|_| ())
    }

    /// BEAD_TRACE: the settings in effect and where each came from, as a project command
    /// starts (`enter_project`)
    pub fn trace(&self) {
        crate::trace::mark(|| self.cooldown().describe());
        self.disable();
        self.perl_download();
        let _ = self.timeouts_checked();
        let _ = self.retries_checked();
        let _ = self.index_max_age_checked();
    }
}
