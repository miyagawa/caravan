//! The settings read below the project's install, where no `Ctx` reaches: `disable` (the
//! engine, the rollout, unpacking, distroprefs), `perl.download` (perl selection), the
//! cooldown (the picker) and the step timeouts (the engine). A `Settings` is the command
//! line's and the CARAVAN_ variables' values (CARAVAN_DISABLE, CARAVAN_NO_PERL_DOWNLOAD, CARAVAN_COOLDOWN,
//! CARAVAN_COOLDOWN_EXEMPT, CARAVAN_CONFIGURE_TIMEOUT, CARAVAN_BUILD_TIMEOUT, CARAVAN_TEST_TIMEOUT,
//! CARAVAN_RETRIES, CARAVAN_INDEX_MAX_AGE), and for a
//! main CLI project its caravan.toml under them. Each install carries its own (`Ctx::settings`,
//! then `Options::settings` into the engine and the Picker), so only the project's work sees
//! its caravan.toml: the front ends, `caravan lib`, scripts' and tools' environments get
//! `Settings::env()`. Each value is worked out once, when first read.

use crate::caravan_toml::{env_bool, env_list, pick, show_list, Config};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub struct Settings(Arc<Inner>);

struct Inner {
    /// the project's caravan.toml; None: the command line and the environment alone
    file: Option<Arc<Config>>,
    disable: OnceLock<Vec<String>>,
    enable: OnceLock<Vec<String>>,
    perl_download: OnceLock<(bool, String)>,
    cooldown: OnceLock<crate::cooldown::Policy>,
    timeouts: OnceLock<Result<Timeouts, String>>,
    retries: OnceLock<Result<u32, String>>,
    index_max_age: OnceLock<Result<u64, String>>,
}

/// The names in `list` (from `from`, CARAVAN_DISABLE or a caravan.toml line) that aren't
/// Caravan's features: a warning each, once a run, and the run goes on without them
fn warn_unknown_names(list: &[String], from: &str) {
    static WARNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut warned = WARNED.lock().unwrap_or_else(|e| e.into_inner());
    for name in unknown_names(list) {
        let key = format!("{from}\0{name}");
        if !warned.contains(&key) {
            let page = if from.starts_with("CARAVAN_") { "caravan-env" } else { "caravan-toml" };
            crate::event::warn(&format!("warning: Caravan ignores `{name}` in {from}: it isn't one of Caravan's features (man {page} lists them)"));
            warned.push(key);
        }
    }
}

/// The names in a disable or enable list that are neither `all` nor a feature's
/// (`reference::DISABLE` and `reference::ENABLE`: either list takes the names of both, so a
/// feature can be named whichever way it is by default)
fn unknown_names(list: &[String]) -> impl Iterator<Item = &str> {
    list.iter().map(String::as_str).filter(|n| *n != "all" && !crate::reference::DISABLE.iter().chain(crate::reference::ENABLE).any(|(k, _)| k == n))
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
    /// cpanm's for a build and its tests. A configure gets 300s, not cpanm's 60: a
    /// Makefile.PL that compiles a library without a word (JavaScript::QuickJS) can take
    /// over 60s while other dists build beside it.
    fn default() -> Timeouts {
        Timeouts { configure: 300, build: 3600, test: 1800 }
    }
}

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

    /// A main CLI project's: its caravan.toml under the command line and the environment
    pub fn project(file: Arc<Config>) -> Settings {
        Settings::new(Some(file))
    }

    fn new(file: Option<Arc<Config>>) -> Settings {
        Settings(Arc::new(Inner { file, disable: OnceLock::new(), enable: OnceLock::new(), perl_download: OnceLock::new(), cooldown: OnceLock::new(), timeouts: OnceLock::new(), retries: OnceLock::new(), index_max_age: OnceLock::new() }))
    }

    fn file(&self) -> Option<&Config> {
        self.0.file.as_deref()
    }

    /// CARAVAN_TRACE names where a project's settings come from; the rest have no caravan.toml
    fn traced(&self) -> bool {
        self.0.file.is_some()
    }

    /// CARAVAN_DISABLE, else caravan.toml's `disable`, else none
    pub fn disable(&self) -> &[String] {
        self.0.disable.get_or_init(|| {
            let env = env_list("CARAVAN_DISABLE").map(|l| (l, "CARAVAN_DISABLE".to_string()));
            let file = self.file().and_then(|c| c.layer(&c.disable));
            let from = env.as_ref().or(file.as_ref()).map(|(_, from)| from.clone());
            let list = pick("install.disable", self.traced(), [env, file], vec![], |l| show_list(l));
            if let Some(from) = from {
                warn_unknown_names(&list, &from);
            }
            list
        })
    }

    /// CARAVAN_ENABLE, else caravan.toml's `enable`, else none
    pub fn enable(&self) -> &[String] {
        self.0.enable.get_or_init(|| {
            let env = env_list("CARAVAN_ENABLE").map(|l| (l, "CARAVAN_ENABLE".to_string()));
            let file = self.file().and_then(|c| c.layer(&c.enable));
            let from = env.as_ref().or(file.as_ref()).map(|(_, from)| from.clone());
            let list = pick("install.enable", self.traced(), [env, file], vec![], |l| show_list(l));
            if let Some(from) = from {
                warn_unknown_names(&list, &from);
            }
            list
        })
    }

    /// One of the names in `reference::ENABLE` (or all) is in CARAVAN_ENABLE or caravan.toml's
    /// `enable`: a feature that's off unless asked for. `disable` wins when it names
    /// it too, or all.
    pub fn enabled(&self, name: &str) -> bool {
        debug_assert!(crate::reference::ENABLE.iter().any(|(n, _)| *n == name), "{name} isn't in reference::ENABLE");
        self.enable().iter().any(|s| s == name || s == "all") && !self.disable().iter().any(|s| s == name || s == "all")
    }

    /// One of the names in `reference::DISABLE` (or all) is in CARAVAN_DISABLE or caravan.toml's
    /// `disable`: turn off one of Caravan's features (a speedup, a scheduling policy or other
    /// behavior), to measure what it's worth or to find the one that breaks a build
    pub fn disabled(&self, name: &str) -> bool {
        debug_assert!(crate::reference::DISABLE.iter().any(|(n, _)| *n == name), "{name} isn't in reference::DISABLE");
        self.disable().iter().any(|s| s == name || s == "all")
    }

    /// Whether caravan may download a perl it needs, and why not: CARAVAN_NO_PERL_DOWNLOAD, else
    /// caravan.toml's `perl.download`, else it may
    fn perl_download(&self) -> &(bool, String) {
        self.0.perl_download.get_or_init(|| {
            let env = env_bool("CARAVAN_NO_PERL_DOWNLOAD").map(|no| ((!no, "CARAVAN_NO_PERL_DOWNLOAD is set".to_string()), "CARAVAN_NO_PERL_DOWNLOAD".to_string()));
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

    /// The step timeouts: CARAVAN_CONFIGURE_TIMEOUT / CARAVAN_BUILD_TIMEOUT / CARAVAN_TEST_TIMEOUT,
    /// else caravan.toml's `configure-timeout` / `build-timeout` / `test-timeout`, else the
    /// defaults. An error when a variable isn't a number (`check` says so at startup)
    fn timeouts_checked(&self) -> &Result<Timeouts, String> {
        self.0.timeouts.get_or_init(|| {
            let d = Timeouts::default();
            let one = |key: &str, var: &str, get: fn(&Config) -> &Option<crate::caravan_toml::Setting<u64>>, default: u64| -> Result<u64, String> {
                let env = crate::caravan_toml::env_secs(var)?.map(|n| (n, var.to_string()));
                let file = self.file().and_then(|c| c.layer(get(c)));
                Ok(pick(key, self.traced(), [env, file], default, u64::to_string))
            };
            Ok(Timeouts {
                configure: one("install.configure-timeout", "CARAVAN_CONFIGURE_TIMEOUT", |c| &c.configure_timeout, d.configure)?,
                build: one("install.build-timeout", "CARAVAN_BUILD_TIMEOUT", |c| &c.build_timeout, d.build)?,
                test: one("install.test-timeout", "CARAVAN_TEST_TIMEOUT", |c| &c.test_timeout, d.test)?,
            })
        })
    }

    /// The step timeouts in effect (`timeouts_checked`); a bad variable a caller didn't
    /// `check` ends the command
    pub fn timeouts(&self) -> Timeouts {
        self.timeouts_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        })
    }

    /// The download retries: CARAVAN_RETRIES, else caravan.toml's `install.retries`, else
    /// `RETRIES`. An error when the variable isn't a number (`check` says so at startup)
    fn retries_checked(&self) -> &Result<u32, String> {
        self.0.retries.get_or_init(|| {
            let env = match std::env::var("CARAVAN_RETRIES") {
                Ok(v) if !v.trim().is_empty() => Some((v.trim().parse::<u32>().map_err(|_| format!("CARAVAN_RETRIES must be a number of retries (0: none), not {v:?}"))?, "CARAVAN_RETRIES".to_string())),
                _ => None,
            };
            let file = self.file().and_then(|c| c.layer(&c.retries));
            Ok(pick("install.retries", self.traced(), [env, file], RETRIES, u32::to_string))
        })
    }

    /// The download retries in effect (`retries_checked`); a bad CARAVAN_RETRIES a caller
    /// didn't `check` ends the command
    pub fn retries(&self) -> u32 {
        self.retries_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        })
    }

    /// How long a package index's cached copy is used without asking its server whether
    /// it's still current, in seconds: CARAVAN_INDEX_MAX_AGE, else caravan.toml's
    /// `install.index-max-age`, else 0 (asked on every run that looks modules up). An error
    /// when the variable isn't an age (`check` says so at startup)
    fn index_max_age_checked(&self) -> &Result<u64, String> {
        self.0.index_max_age.get_or_init(|| {
            let env = match std::env::var("CARAVAN_INDEX_MAX_AGE") {
                Ok(v) if !v.trim().is_empty() => Some((
                    crate::caravan_toml::parse_age(&v).map_err(|_| format!("CARAVAN_INDEX_MAX_AGE must be a time such as 1h or 30m, or a number of seconds (0: check on every run), not {v:?}"))?,
                    "CARAVAN_INDEX_MAX_AGE".to_string(),
                )),
                _ => None,
            };
            let file = self.file().and_then(|c| c.layer(&c.index_max_age));
            Ok(pick("install.index-max-age", self.traced(), [env, file], 0, u64::to_string))
        })
    }

    /// The index max age in effect (`index_max_age_checked`); a bad CARAVAN_INDEX_MAX_AGE a
    /// caller didn't `check` ends the command
    pub fn index_max_age(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.index_max_age_checked().clone().unwrap_or_else(|e| {
            eprintln!("error: {e}");
            std::process::exit(2)
        }))
    }

    /// Check the settings that can be wrong, at startup: a bad CARAVAN_COOLDOWN or caravan.toml
    /// `cooldown` fails the command before it does anything, not when the first release is
    /// looked up, a bad CARAVAN_*_TIMEOUT before the first build, and a bad
    /// CARAVAN_RETRIES or CARAVAN_INDEX_MAX_AGE before the first download
    pub fn check(&self) -> Result<(), String> {
        crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref())?;
        self.retries_checked().clone()?;
        self.index_max_age_checked().clone()?;
        self.timeouts_checked().clone().map(|_| ())
    }

    /// CARAVAN_TRACE: the settings in effect and where each came from, as a project command
    /// starts (`enter_project`)
    pub fn trace(&self) {
        crate::trace::mark(|| self.cooldown().describe());
        self.disable();
        self.enable();
        self.perl_download();
        let _ = self.timeouts_checked();
        let _ = self.retries_checked();
        let _ = self.index_max_age_checked();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unknown_names_are_the_ones_not_in_the_table() {
        let list: Vec<String> = ["all", "make-j", "make_j", "plenv-shim", "bogus"].map(String::from).to_vec();
        assert_eq!(super::unknown_names(&list).collect::<Vec<_>>(), ["make_j", "bogus"]);
    }
}
