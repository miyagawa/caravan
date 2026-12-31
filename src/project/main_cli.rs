//! Running one of the main CLI's project commands: the project lock, and its errors and exit
//! codes, on [`App`]'s operations.

use super::*;
use crate::errors::{exit_with, UsageError};
use crate::event::Verbosity;

/// Run a project command at the default output level
pub(crate) fn run(ctx: Ctx, cmd: ProjectCommand) -> ExitCode {
    run_at(ctx, Verbosity::Normal, Ok(cmd))
}

/// Run a project command (Err: what's wrong with its arguments, reported as its error)
pub(crate) fn run_at(mut ctx: Ctx, level: Verbosity, cmd: Result<ProjectCommand>) -> ExitCode {
    // with lock-test-deps the suites run with the locked set: an install that's out of date is
    // made first, as caravan run makes it, and pins what's missing
    if let Ok(ProjectCommand::TestDeps(args)) = &cmd
        && ctx.lock_test_deps()
    {
        crate::event::set_verbosity(level);
        if let Err(code) = crate::project_state::install_if_stale(&ctx, args.frozen, "caravan test-deps") {
            return code;
        }
    }
    crate::event::set_verbosity(level);
    // a cpanfile from CARAVAN_CPANFILE, which a shell profile can leave set
    if let Some(shown) = crate::project_state::notice_cpanfile()
        && level != Verbosity::Quiet
    {
        eprintln!("Using {shown} (from CARAVAN_CPANFILE)");
    }
    let cmd = match cmd {
        Ok(c) => c,
        Err(e) => return die(e),
    };
    ctx.as_installed = cmd.reads_install();
    if cmd.installs() {
        ctx.warn_caravan_test();
        // CARAVAN_TRACE says how the install is made, and why, up front
        let _ = (ctx.distroprefs(), ctx.show_logs(), ctx.lock_test_deps());
    }
    execute(ctx, cmd).unwrap_or_else(die)
}

/// Check `caravan add`'s arguments before it starts a project here for them, so that a bad one
/// leaves nothing behind; Err is the exit code, its message printed
pub(crate) fn check_new_project(args: &[String]) -> Result<(), ExitCode> {
    let root = cwd();
    let ctx = Ctx::project_at(&root, None, None);
    let ProjectCommand::Add(add) = parse_add(&ctx, args).map_err(die)? else { unreachable!("parse_add reads an add") };
    // names are looked up as the project to be started here would look them up
    let toml = crate::caravan_toml::load(&root).map_err(|e| exit_with(2, e))?;
    App::new(Ctx::project_at(&root, None, toml)).check_add_names(&add.specs).map_err(die)
}

fn execute(ctx: Ctx, cmd: ProjectCommand) -> Result<ExitCode> {
    if let ProjectCommand::Exec { argv } = &cmd {
        return Ok(ExitCode::from(Runner::new(&ctx)?.execute(argv)?));
    }
    // before the lock: a name no index has leaves nothing behind, not even .caravan/lock. By an
    // App of its own: this one reads the cpanfile after the edit
    if let ProjectCommand::Add(add) = &cmd {
        App::new(ctx.clone()).check_add_names(&add.specs)?;
    }
    let app = App::new(ctx);
    let _lock = if cmd.locks() {
        let lock = crate::project_state::lock(&app.ctx).map_err(|e| anyhow!("{}: {e}\n", app.ctx.in_root(PROJECT_STATE_DIR).join("lock").display()))?;
        // a recipe file that doesn't parse: stop, rather than build without its recipes
        if !matches!(cmd, ProjectCommand::AuditAck { .. }) {
            app.check_prefs()?;
        }
        Some(lock)
    } else {
        None
    };
    match cmd {
        ProjectCommand::Install { frozen } => {
            app.state.frozen.set(frozen);
            app.cmd_install()?;
            app.note_optional()
        }
        // the command line's -i / --default-index go into caravan.toml: `caravan add`'s alone
        ProjectCommand::Add(add) => app.add_specs(add, true),
        ProjectCommand::Remove { modules } => app.cmd_remove(&modules),
        ProjectCommand::Update { modules } => app.cmd_update(&modules),
        ProjectCommand::Prune => app.cmd_prune(),
        ProjectCommand::List => app.cmd_list(),
        ProjectCommand::ListOutdated { dev } => app.cmd_list_outdated(dev),
        ProjectCommand::Tree { module: None, .. } => app.cmd_tree(),
        ProjectCommand::Tree { module: Some(m), invert: false } => app.cmd_subtree(&m),
        ProjectCommand::Tree { module: Some(m), invert: true } => app.cmd_tree_invert(&m),
        ProjectCommand::Info(args) => app.cmd_info(&args),
        ProjectCommand::Look { module } => app.cmd_look(&module),
        ProjectCommand::Package => app.cmd_package(),
        ProjectCommand::Audit { json, short, offline } => app.cmd_audit(json, short, offline),
        ProjectCommand::AuditFix { force } => app.cmd_audit_fix(force),
        ProjectCommand::AuditAck { id, reason, until, offline } => app.cmd_audit_ack(&id, &reason, until.as_deref(), offline),
        ProjectCommand::Diff(args) => app.cmd_diff(args),
        ProjectCommand::TestDeps(args) => app.cmd_test_deps(args),
        ProjectCommand::Exec { .. } => unreachable!("run above"),
    }?;
    Ok(ExitCode::SUCCESS)
}

/// A command's error: exit 1, with one `error: ` before the message; a usage error as
/// clap's, exit 2
fn die(e: anyhow::Error) -> ExitCode {
    if let Some(u) = e.downcast_ref::<UsageError>() {
        return u.print();
    }
    let msg = e.to_string();
    if !msg.trim().is_empty() {
        return exit_with(1, msg);
    }
    eprintln!("{}", msg.strip_suffix('\n').unwrap_or(&msg));
    ExitCode::from(1)
}
