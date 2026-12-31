//! The settings read below the project's install, where no `Ctx` reaches: the command line's
//! and the CARAVAN_ variables' values, and a project's caravan.toml under them.
//! Each install carries its own, so only the project's work sees its caravan.toml: the rest get
//! `Settings::env()`.

use crate::caravan_toml::{env_bool, env_list, pick, show_list, Config, Setting};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub struct Settings(Arc<Inner>);

struct Inner {
    /// None: the command line and the environment alone
    file: Option<Arc<Config>>,
    disable: OnceLock<Vec<String>>,
    enable: OnceLock<Vec<String>>,
    perl_download: OnceLock<(bool, String)>,
    cooldown: OnceLock<crate::cooldown::Policy>,
    timeouts: OnceLock<Result<Timeouts, String>>,
    retries: OnceLock<Result<u32, String>>,
    index_max_age: OnceLock<Result<u64, String>>,
}

fn warn_unknown_names(list: &[String], from: &str) {
    static WARNED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut warned = crate::sync::lock(&WARNED);
    for name in unknown_names(list) {
        let key = format!("{from}\0{name}");
        if !warned.contains(&key) {
            let page = if from.starts_with("CARAVAN_") { "caravan-env" } else { "caravan-toml" };
            crate::event::warn(&format!("warning: Caravan ignores `{name}` in {from}: it isn't a build shortcut (man {page} lists them)"));
            warned.push(key);
        }
    }
}

/// Either list takes the names of both, so a shortcut can be named whichever way it is by
/// default.
fn unknown_names(list: &[String]) -> impl Iterator<Item = &str> {
    list.iter().map(String::as_str).filter(|n| *n != "all" && !crate::reference::DISABLE.iter().chain(crate::reference::ENABLE).any(|(k, _)| k == n))
}

/// For a caller that didn't `check` at startup
fn bad_setting(e: &str) -> ! {
    eprintln!("error: {e}");
    std::process::exit(2)
}

fn env_parsed<T>(var: &str, what: &str, parse: impl Fn(&str) -> Option<T>) -> Result<Option<(T, String)>, String> {
    match std::env::var(var) {
        Ok(v) if !v.trim().is_empty() => match parse(&v) {
            Some(t) => Ok(Some((t, var.to_string()))),
            None => Err(format!("{var} must be {what}, not {v:?}")),
        },
        _ => Ok(None),
    }
}

/// For a 5xx or 429, a timeout or a dropped connection
pub const RETRIES: u32 = 2;

/// Seconds a step may go without output; 0: no limit
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timeouts {
    pub configure: u64,
    pub build: u64,
    pub test: u64,
}

impl Default for Timeouts {
    /// cpanm's, but a configure gets 300s, not 60: a Makefile.PL that compiles a library without a
    /// word (JavaScript::QuickJS) can take over 60s while other dists build beside it.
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
    /// For work that isn't a main CLI project's
    pub fn env() -> Settings {
        static ENV: OnceLock<Settings> = OnceLock::new();
        ENV.get_or_init(|| Settings::new(None)).clone()
    }

    pub fn project(file: Arc<Config>) -> Settings {
        Settings::new(Some(file))
    }

    fn new(file: Option<Arc<Config>>) -> Settings {
        Settings(Arc::new(Inner { file, disable: OnceLock::new(), enable: OnceLock::new(), perl_download: OnceLock::new(), cooldown: OnceLock::new(), timeouts: OnceLock::new(), retries: OnceLock::new(), index_max_age: OnceLock::new() }))
    }

    fn file(&self) -> Option<&Config> {
        self.0.file.as_deref()
    }

    /// Only a project's settings are traced: the rest have no caravan.toml
    fn traced(&self) -> bool {
        self.0.file.is_some()
    }

    pub fn disable(&self) -> &[String] {
        self.0.disable.get_or_init(|| self.shortcut_names("install.disable", "CARAVAN_DISABLE", |c| &c.disable))
    }

    pub fn enable(&self) -> &[String] {
        self.0.enable.get_or_init(|| self.shortcut_names("install.enable", "CARAVAN_ENABLE", |c| &c.enable))
    }

    fn shortcut_names(&self, key: &str, var: &str, get: fn(&Config) -> &Option<Setting<Vec<String>>>) -> Vec<String> {
        let env = env_list(var).map(|l| (l, var.to_string()));
        let file = self.file().and_then(|c| c.layer(get(c)));
        let from = env.as_ref().or(file.as_ref()).map(|(_, from)| from.clone());
        let list = pick(key, self.traced(), [env, file], vec![], |l| show_list(l));
        if let Some(from) = from {
            warn_unknown_names(&list, &from);
        }
        list
    }

    /// `disable` wins when it names the shortcut too, or all.
    pub fn enabled(&self, name: &str) -> bool {
        debug_assert!(crate::reference::ENABLE.iter().any(|(n, _)| *n == name), "{name} isn't in reference::ENABLE");
        self.enable().iter().any(|s| s == name || s == "all") && !self.disable().iter().any(|s| s == name || s == "all")
    }

    /// Turns off one of caravan's departures from cpanm's build, to measure what it's worth
    pub fn disabled(&self, name: &str) -> bool {
        debug_assert!(crate::reference::DISABLE.iter().any(|(n, _)| *n == name), "{name} isn't in reference::DISABLE");
        self.disable().iter().any(|s| s == name || s == "all")
    }

    fn perl_download(&self) -> &(bool, String) {
        self.0.perl_download.get_or_init(|| {
            let env = env_bool("CARAVAN_NO_PERL_DOWNLOAD").map(|no| ((!no, "CARAVAN_NO_PERL_DOWNLOAD is set".to_string()), "CARAVAN_NO_PERL_DOWNLOAD".to_string()));
            let file = self.file().and_then(|c| c.perl_download.as_ref().map(|s| ((s.value, format!("{} sets perl.download = false", c.at(s.line))), c.at(s.line))));
            pick("perl.download", self.traced(), [env, file], (true, String::new()), |(on, _)| on.to_string())
        })
    }

    /// None when a missing perl may be downloaded
    pub fn perl_download_off(&self) -> Option<&str> {
        let (on, why) = self.perl_download();
        (!on).then_some(why.as_str())
    }

    pub fn cooldown(&self) -> &crate::cooldown::Policy {
        self.0.cooldown.get_or_init(|| {
            crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref()).unwrap_or_else(|e| bad_setting(&e))
        })
    }

    fn timeouts_checked(&self) -> &Result<Timeouts, String> {
        self.0.timeouts.get_or_init(|| {
            let d = Timeouts::default();
            let one = |key: &str, var: &str, get: fn(&Config) -> &Option<Setting<u64>>, default: u64| -> Result<u64, String> {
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

    pub fn timeouts(&self) -> Timeouts {
        self.timeouts_checked().clone().unwrap_or_else(|e| bad_setting(&e))
    }

    fn retries_checked(&self) -> &Result<u32, String> {
        self.0.retries.get_or_init(|| {
            let env = env_parsed("CARAVAN_RETRIES", "a number of retries (0: none)", |v| v.trim().parse().ok())?;
            let file = self.file().and_then(|c| c.layer(&c.retries));
            Ok(pick("install.retries", self.traced(), [env, file], RETRIES, u32::to_string))
        })
    }

    pub fn retries(&self) -> u32 {
        self.retries_checked().clone().unwrap_or_else(|e| bad_setting(&e))
    }

    /// Seconds an index's cached copy is used without asking its server; 0: asked on every run that
    /// looks modules up
    fn index_max_age_checked(&self) -> &Result<u64, String> {
        self.0.index_max_age.get_or_init(|| {
            let env = env_parsed("CARAVAN_INDEX_MAX_AGE", "a time such as 1h or 30m, or a number of seconds (0: check on every run)", |v| crate::caravan_toml::parse_age(v).ok())?;
            let file = self.file().and_then(|c| c.layer(&c.index_max_age));
            Ok(pick("install.index-max-age", self.traced(), [env, file], 0, u64::to_string))
        })
    }

    pub fn index_max_age(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.index_max_age_checked().clone().unwrap_or_else(|e| bad_setting(&e)))
    }

    /// At startup, so a bad setting fails the command before it does anything, not at the first
    /// lookup, build or download.
    pub fn check(&self) -> Result<(), String> {
        crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref())?;
        self.retries_checked().clone()?;
        self.index_max_age_checked().clone()?;
        self.timeouts_checked().clone().map(|_| ())
    }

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
