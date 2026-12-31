//! Starting a project: `caravan init`, and `caravan add` where there's none yet.

use super::argv::absolute_sources;
use super::{in_project, with_pure_perl};
use crate::context::Ctx;
use crate::errors::print_error;
use crate::locate::{find_project, parent_project};
use crate::{event, perls, project, project_state, runner};
use std::process::ExitCode;

/// The first line of a cpanfile caravan creates
const NEW_CPANFILE: &str = "# Dependencies: `caravan add Module` adds them, `caravan install` installs them.\n";

pub(super) fn init_main(perl: Option<&str>, force: bool) -> anyhow::Result<()> {
    let cpanfile = std::path::Path::new("cpanfile");
    if cpanfile.exists() {
        anyhow::bail!("there's a cpanfile here already");
    }
    // a cpanfile here would hide the one above from every caravan command run below it
    if !force && let Some(dir) = parent_project() {
        anyhow::bail!("there's already a project at {}; pass --force to start a separate one here", dir.join("cpanfile").display());
    }
    let pin = match perl {
        Some(spec) => {
            let found = perls::resolve(spec, None)?.ok_or_else(|| anyhow::anyhow!("--perl system: nothing to pin"))?;
            Some((perls::pin_name(spec), found))
        }
        None => None,
    };
    std::fs::write(cpanfile, NEW_CPANFILE)?;
    event::say("Created cpanfile");
    if let Some((name, path)) = pin
        && !std::path::Path::new(".perl-version").exists()
    {
        std::fs::write(".perl-version", format!("{name}\n"))?;
        event::say(&format!("Pinned perl {name} ({}) in .perl-version", path.display()));
    }
    ignore_project_dirs()?;
    Ok(())
}

/// At a Git root (a `.git` here), list local/ and .caravan/ (.caravan/env.json holds this machine's
/// artifact paths) in .gitignore, adding only the lines it lacks. Returns what .gitignore held
/// before if it changed: `Some(None)` when there was none.
fn ignore_project_dirs() -> anyhow::Result<Option<Option<String>>> {
    if !std::path::Path::new(".git").exists() {
        return Ok(None);
    }
    let gi = std::path::Path::new(".gitignore");
    let old = match std::fs::read_to_string(gi) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => anyhow::bail!(".gitignore: {e}"),
    };
    let mut text = old.clone().unwrap_or_default();
    let mut added = vec![];
    for dir in ["local/", ".caravan/"] {
        if !text.lines().any(|l| l.trim() == dir || l.trim() == format!("/{dir}")) {
            let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            text = format!("{text}{sep}{dir}\n");
            added.push(dir);
        }
    }
    if added.is_empty() {
        return Ok(None);
    }
    std::fs::write(gi, &text)?;
    match old {
        None => event::say(&format!("Created .gitignore with {}", added.join(" and "))),
        Some(_) => event::say(&format!("Added {} to .gitignore", added.join(" and "))),
    }
    Ok(Some(old))
}

/// Whether `caravan add` may start a project in the current directory when there's none here or
/// above: at a Git root (`.git` here), or in an empty directory, one with no entry but `.git`
/// (dotfiles count). Never in $HOME.
fn can_start_project() -> bool {
    let Ok(cwd) = std::env::current_dir() else { return false };
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty())
        && std::fs::canonicalize(&home).ok().as_deref() == std::fs::canonicalize(&cwd).ok().as_deref()
    {
        return false;
    }
    if cwd.join(".git").exists() {
        return true;
    }
    std::fs::read_dir(&cwd).is_ok_and(|mut d| d.all(|e| e.is_ok_and(|e| e.file_name() == ".git")))
}

/// What `caravan add` created to start a project, so a failed add can take it back
struct Started {
    /// .gitignore's text before, if this run changed it (`None`: there was none)
    gitignore: Option<Option<String>>,
    /// .caravan/ didn't exist before this run
    caravan_dir: bool,
    snapshot: bool,
}

fn start_project() -> anyhow::Result<Started> {
    let caravan_dir = !std::path::Path::new(".caravan").exists();
    let snapshot = !std::path::Path::new("cpanfile.snapshot").exists();
    std::fs::write("cpanfile", NEW_CPANFILE)?;
    event::say("Created cpanfile");
    let gitignore = match ignore_project_dirs() {
        Ok(g) => g,
        Err(e) => {
            let _ = std::fs::remove_file("cpanfile");
            return Err(e);
        }
    };
    Ok(Started { gitignore, caravan_dir, snapshot })
}

impl Started {
    /// The same as `undo`, for the signal handler: an interrupted add takes back what it
    /// created too
    fn on_signal(&self) -> runner::UndoOnSignal {
        use runner::UndoStep;
        let cwd = std::env::current_dir().unwrap_or_default();
        let mut steps = vec![(UndoStep::Unlink(cwd.join("cpanfile")), "cpanfile".to_string())];
        if self.snapshot {
            for f in ["cpanfile.snapshot", "cpanfile.snapshot.sha256"] {
                steps.push((UndoStep::Unlink(cwd.join(f)), f.to_string()));
            }
        }
        if self.caravan_dir {
            steps.push((UndoStep::RemoveTree(cwd.join(".caravan")), ".caravan/".to_string()));
        }
        match &self.gitignore {
            Some(None) => steps.push((UndoStep::Unlink(cwd.join(".gitignore")), ".gitignore".to_string())),
            Some(Some(old)) => steps.push((UndoStep::Write(cwd.join(".gitignore"), old.clone().into_bytes()), ".gitignore".to_string())),
            None => {}
        }
        runner::undo_on_signal(steps)
    }

    /// Remove what this run created, from the project root (the current directory)
    fn undo(self) {
        let mut gone = vec![];
        if std::fs::remove_file("cpanfile").is_ok() {
            gone.push("cpanfile");
        }
        if self.snapshot {
            for f in ["cpanfile.snapshot", "cpanfile.snapshot.sha256"] {
                if std::fs::remove_file(f).is_ok() {
                    gone.push(f);
                }
            }
        }
        if self.caravan_dir && std::fs::remove_dir_all(".caravan").is_ok() {
            gone.push(".caravan/");
        }
        match self.gitignore {
            Some(None) if std::fs::remove_file(".gitignore").is_ok() => gone.push(".gitignore"),
            Some(Some(old)) if std::fs::write(".gitignore", &old).is_ok() => eprintln!("! Restored .gitignore"),
            _ => {}
        }
        if !gone.is_empty() {
            eprintln!("! Removed {}", gone.join(", "));
        }
    }
}

/// `caravan add` outside a project: start one here when the directory allows it, and take it
/// back if the add fails
pub(super) fn add_main(args: Vec<String>, pp: Option<bool>) -> ExitCode {
    // `caravan add --version`: the version, wherever the option is, and nothing started
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--version") {
        return project::run_from_main_cli(Ctx::default(), std::iter::once("add".to_string()).chain(args).collect());
    }
    // local SOURCEs are where caravan was started from; the add runs from the project's root
    let args = absolute_sources(args);
    // -q and -v first: what starting a project says follows them
    project::set_main_cli_verbosity(&args);
    let named = project_state::named().is_some();
    let started = if !named && find_project().is_none() && can_start_project() {
        // arguments that would fail the add leave no project behind
        if let Err(code) = project::check_add_args(&args) {
            return code;
        }
        match start_project() {
            Ok(s) => Some(s),
            Err(e) => {
                print_error(format!("{e:#}"));
                return ExitCode::from(1);
            }
        }
    } else {
        None
    };
    let guard = started.as_ref().map(Started::on_signal);
    let code = in_project("add", true, |c| project::run_from_main_cli(with_pure_perl(c, pp), std::iter::once("add".to_string()).chain(args).collect()));
    drop(guard);
    if let Some(s) = started
        && code != ExitCode::SUCCESS
    {
        s.undo();
    }
    code
}
