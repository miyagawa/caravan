//! Which command line a run speaks for: the main CLI or one of the compatibility front ends.
//!
//! A front end keeps its tool's wording, defaults and exit codes; the main CLI has its own.
//! What differs between them is asked of a [`Front`], which the CLI layer hands down (to
//! the project operations, the resolver, the engine's options): nothing below it works out
//! which one is running.

use crate::event::Ui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Front {
    /// bead's own commands (bead install, add, run, lib, tool, perl, ...)
    Main,
    /// bead cpanm
    Cpanm,
    /// bead cpm
    Cpm,
    /// bead carmel
    Carmel,
    /// bead carton
    Carton,
}

impl Front {
    /// The front end a program name or a first argument names (`cpanm`, or `bead cpanm`)
    pub(crate) fn named(name: &str) -> Option<Front> {
        match name {
            "cpanm" => Some(Front::Cpanm),
            "cpm" => Some(Front::Cpm),
            "carmel" => Some(Front::Carmel),
            "carton" => Some(Front::Carton),
            _ => None,
        }
    }

    /// The option that installs only what the snapshot pins, as this command line names it:
    /// Carton's is --deployment
    pub(crate) fn frozen_flag(self) -> &'static str {
        if self == Front::Carton { "--deployment" } else { "--frozen" }
    }

    pub(crate) fn is_main(self) -> bool {
        self == Front::Main
    }

    /// One of the compatibility front ends, whose messages are its tool's
    pub(crate) fn is_compat(self) -> bool {
        self != Front::Main
    }

    /// The command the user ran, for the commands a message suggests (`bead install`,
    /// `carmel install`)
    pub(crate) fn prog(self) -> &'static str {
        match self {
            Front::Main => "bead",
            Front::Cpanm => "cpanm",
            Front::Cpm => "cpm",
            Front::Carmel => "carmel",
            Front::Carton => "carton",
        }
    }

    /// The full stop that ends an error message the main CLI shares with the front ends
    /// ([`Ui::full_stop`])
    pub(crate) fn full_stop(self) -> &'static str {
        self.ui().full_stop()
    }

    /// What starts a line of progress: cpanm's `---> ` in the front ends; nothing in the main
    /// CLI, whose progress lines are plain (warnings say `! `, errors `error: `)
    pub(crate) fn progress_prefix(self) -> &'static str {
        if self.is_compat() { "---> " } else { "" }
    }

    /// Whose renderers a project command's events go to
    pub(crate) fn ui(self) -> Ui {
        if self.is_main() { Ui::MainCli } else { Ui::Compat }
    }
}

static PROCESS: std::sync::OnceLock<Front> = std::sync::OnceLock::new();

/// The command line decided which front end this process is, once, before any work
pub(crate) fn set_process(front: Front) {
    let _ = PROCESS.set(front);
}

/// The process's front end, for the CLI layer and the few messages written where no
/// [`Front`] is handed down (a perl download's progress, a cpanfile's `require` hint)
///
/// A read before [`set_process`] is a bug in the order `main` does things: it panics in a
/// debug build (not in unit tests, which run no command line and get `Main`)
pub(crate) fn process() -> Front {
    debug_assert!(cfg!(test) || PROCESS.get().is_some(), "front::process() read before set_process()");
    PROCESS.get().copied().unwrap_or(Front::Main)
}
