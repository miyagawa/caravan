//! Finding the project a main CLI command acts on, and reading its caravan.toml.

use crate::context::Ctx;
use crate::errors::exit_with;
use crate::{caravan_toml, project_state, trace};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The project above this directory, whatever --cpanfile names
pub(crate) fn parent_project() -> Option<PathBuf> {
    nearest_cpanfile(false)
}

/// `here`: start from the current directory, not its parent. Stops at a git checkout's root.
/// $HOME's counts only in $HOME itself: a stray one shouldn't capture every directory below it.
fn nearest_cpanfile(here: bool) -> Option<PathBuf> {
    let start = std::env::current_dir().ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in start.ancestors() {
        let counts = if dir == start { here } else { home.as_deref() != Some(dir) };
        if counts && dir.join("cpanfile").is_file() {
            return Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            return None;
        }
    }
    None
}

pub(crate) fn find_project() -> Option<PathBuf> {
    if let Some(p) = project_state::named() {
        return p.is_file().then(|| p.parent().map(PathBuf::from)).flatten();
    }
    nearest_cpanfile(true)
}

/// `chdir`: run from its root. exec and run stay in the invocation directory (relative paths in
/// their argv).
pub(crate) fn enter_project(cmd: &str, chdir: bool) -> Result<Ctx, ExitCode> {
    let Some(root) = find_project() else {
        eprintln!("error: caravan {cmd} needs a project, and there's no cpanfile here or above\n");
        if cmd == "add" {
            eprintln!("caravan add starts one only at a Git root or in an empty directory, and never in $HOME.\n");
        }
        eprintln!("  caravan init                start a project here");
        // caravan run needs none: a script or command gets an environment of its own
        if cmd == "exec" {
            eprintln!("  caravan run COMMAND         run it without a project (--with Foo adds modules)");
        }
        eprintln!("  caravan lib install Foo     install modules into a perl or a local::lib without a project");
        eprintln!("  caravan tool install Foo    put Foo's commands on your PATH");
        return Err(ExitCode::from(2));
    };
    let ctx = match caravan_toml::load(&root) {
        Ok(c) => {
            if let Some(c) = &c {
                trace::mark(|| format!("read {}", c.path.display()));
            }
            Ctx::project_at(&root, project_state::named().map(Path::to_path_buf), c)
        }
        Err(e) => {
            return Err(exit_with(2, &e));
        }
    };
    // a bad cooldown fails before anything runs; not for the commands that never pick a version
    if !matches!(cmd, "exec" | "tree" | "diff" | "audit ack")
        && let Err(e) = ctx.settings.check()
    {
        return Err(exit_with(2, &e));
    }
    ctx.settings.trace();
    if chdir && let Err(e) = std::env::set_current_dir(&root) {
        return Err(exit_with(1, format!("{}: {e}", root.display())));
    }
    Ok(ctx)
}
