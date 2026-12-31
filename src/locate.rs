//! Finding the project a main CLI command acts on, and reading its caravan.toml.

use crate::context::Ctx;
use crate::errors::print_error;
use crate::{caravan_toml, project_state, trace};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The project a directory above this one is (as `find_project` finds it from here, a
/// cpanfile up to the Git root, not $HOME's), whatever --cpanfile names
pub(crate) fn parent_project() -> Option<PathBuf> {
    let start = std::env::current_dir().ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in start.ancestors() {
        if dir != start && dir.join("cpanfile").is_file() && home.as_deref() != Some(dir) {
            return Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            return None;
        }
    }
    None
}

/// The project the main CLI acts on: the nearest directory with a cpanfile, from
/// here up, stopping at a git checkout's root. A cpanfile in $HOME counts only when run in
/// $HOME itself (a stray one there shouldn't capture every directory below it).
/// `--cpanfile FILE` names the cpanfile instead: its directory is the root.
pub(crate) fn find_project() -> Option<PathBuf> {
    if let Some(p) = project_state::named() {
        return p.is_file().then(|| p.parent().map(PathBuf::from)).flatten();
    }
    let start = std::env::current_dir().ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for dir in start.ancestors() {
        if dir.join("cpanfile").is_file() && (dir == start || home.as_deref() != Some(dir)) {
            return Some(dir.to_path_buf());
        }
        if dir.join(".git").exists() {
            return None;
        }
    }
    None
}

/// Find the project for a main CLI command, or say there's none. `chdir`: run from its root,
/// so the snapshot, .caravan/, local/ and vendor/cache are the project's wherever caravan was
/// started; exec and run stay in the invocation directory (relative paths in their argv).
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
    // the project's caravan.toml, next to its cpanfile: before anything resolves
    let ctx = match caravan_toml::load(&root) {
        Ok(c) => {
            if let Some(c) = &c {
                trace::mark(|| format!("read {}", c.path.display()));
            }
            Ctx::project_at(&root, project_state::named().map(Path::to_path_buf), c)
        }
        Err(e) => {
            print_error(&e);
            return Err(ExitCode::from(2));
        }
    };
    // the cooldown in effect, caravan.toml's included, before anything runs; not for the
    // commands that never pick a version
    if !matches!(cmd, "exec" | "tree" | "diff" | "audit ack")
        && let Err(e) = ctx.settings.check()
    {
        print_error(&e);
        return Err(ExitCode::from(2));
    }
    ctx.settings.trace();
    if chdir && let Err(e) = std::env::set_current_dir(&root) {
        print_error(format!("{}: {e}", root.display()));
        return Err(ExitCode::from(1));
    }
    Ok(ctx)
}
