//! The settings read below the project's install, where no `Ctx` reaches: `disable` (the
//! engine, the rollout, unpacking, distroprefs), `perl.download` (perl selection) and the
//! cooldown (the picker). A `Settings` is the command line's and the BEAD_ variables' values
//! (BEAD_DISABLE, BEAD_NO_PERL_DOWNLOAD, BEAD_COOLDOWN, BEAD_COOLDOWN_EXEMPT), and for a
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

    /// A main CLI project's: its bead.toml under the command line and the environment
    pub fn project(file: Arc<Config>) -> Settings {
        Settings::new(Some(file))
    }

    fn new(file: Option<Arc<Config>>) -> Settings {
        Settings(Arc::new(Inner { file, disable: OnceLock::new(), perl_download: OnceLock::new(), cooldown: OnceLock::new() }))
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

    /// BEAD_DISABLE=static,make-j,split-deps,cc-probe,par-rollout,config-first,mm-shell,quiet-cc
    /// (or all), or bead.toml's `disable`: turn off one of bead's departures from cpanm's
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

    /// The cooldown in effect: an error when it doesn't parse (`check_cooldown` says so at
    /// startup; this is for a caller that didn't)
    pub fn cooldown(&self) -> &crate::cooldown::Policy {
        self.0.cooldown.get_or_init(|| {
            crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref()).unwrap_or_else(|e| {
                eprintln!("error: {e}");
                std::process::exit(2)
            })
        })
    }

    /// Check the cooldown in effect, at startup: a bad BEAD_COOLDOWN, or a bad bead.toml
    /// `cooldown`, fails the command before it does anything, not when the first release is
    /// looked up (PER-202)
    pub fn check_cooldown(&self) -> Result<(), String> {
        crate::cooldown::current(self.file().map(Config::cooldown_policy).as_ref()).map(|_| ())
    }

    /// BEAD_TRACE: the settings in effect and where each came from, as a project command
    /// starts (`enter_project`)
    pub fn trace(&self) {
        crate::trace::mark(|| self.cooldown().describe());
        self.disable();
        self.perl_download();
    }
}
