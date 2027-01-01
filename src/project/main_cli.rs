//! The main CLI's project commands (caravan install, add, remove, update, prune, list, tree, info,
//! look, audit, diff, package, test-deps, exec): the output level, the project lock, their errors
//! and exit codes, on [`App`]'s operations.

use super::command::Access;
use super::*;
use crate::event::Verbosity;

pub(crate) fn run(ctx: Ctx, cmd: ProjectCommand) -> ExitCode {
    run_at(ctx, Verbosity::Normal, Ok(cmd))
}

/// Run a main CLI project command, printing as much as `level` says. `cmd` is Err when its
/// arguments are wrong: reported here, after the notice of the cpanfile they're for.
pub(crate) fn run_at(mut ctx: Ctx, level: Verbosity, cmd: Result<ProjectCommand>) -> ExitCode {
    // caravan test-deps with lock-test-deps runs with the locked set: an install that's out of
    // date (the cpanfile changed, the setting was just turned on) is made first, as caravan
    // run makes it, and pins what's missing; --frozen installs the snapshot as it is.
    // A usage error is reported below, and installs nothing
    if let Ok(ProjectCommand::TestDeps(args)) = &cmd
        && ctx.lock_test_deps()
    {
        crate::event::set_verbosity(level);
        if let Err(code) = crate::project_state::install_if_stale(&ctx, args.frozen, "caravan test-deps") {
            return code;
        }
    }
    // again: the install above set its own
    crate::event::set_verbosity(level);
    // a cpanfile from CARAVAN_CPANFILE, which a shell profile can leave set: the commands that
    // change or report on the project say so (not exec, run, or what's piped, as list's output)
    // its name when it's in the directory caravan started in, else its path
    if let Some(shown) = crate::project_state::notice_cpanfile()
        && level != Verbosity::Quiet
    {
        eprintln!("Using {shown} (from CARAVAN_CPANFILE)");
    }
    let cmd = match cmd {
        Ok(c) => c,
        Err(e) => return die(e),
    };
    let access = cmd.access();
    // what reads the installed project reads the builds it was installed with
    ctx.as_installed = access.as_installed;
    if access.installs {
        ctx.warn_caravan_test();
    }
    // CARAVAN_TRACE: the commands that install say how they install, and why, up front (and
    // so do audit and audit ack)
    if access.installs || matches!(cmd, ProjectCommand::Audit { .. } | ProjectCommand::AuditAck { .. }) {
        let _ = (ctx.distroprefs(), ctx.show_logs(), ctx.lock_test_deps());
    }
    execute(ctx, cmd, access).unwrap_or_else(die)
}

/// `caravan add`'s arguments checked before it starts a project for them, so that a bad one
/// leaves nothing behind; Err is the exit code, its message printed
pub(crate) fn check_add_args(args: &[String]) -> Result<(), ExitCode> {
    let root = cwd();
    let a = AddArgs::parse(args, &root.join("cpanfile")).map_err(die)?;
    // a name no index has starts no project either; looked up as the project to be started
    // here would: with its caravan.toml (its indexes, a default that replaces CPAN)
    let toml = crate::caravan_toml::load(&root).map_err(|e| {
        crate::print_error(&e);
        ExitCode::from(2)
    })?;
    App::new(Ctx::project_at(&root, None, toml)).check_add_names(&a.specs).map_err(die)
}

/// A command, for the project `ctx` names
fn execute(ctx: Ctx, cmd: ProjectCommand, access: Access) -> Result<ExitCode> {
    if let ProjectCommand::Exec { argv } = &cmd {
        return Ok(ExitCode::from(Runner::new(&ctx)?.execute(argv)?));
    }
    let app = App::new(ctx);
    // caravan add's names, before the lock: a bad one leaves nothing behind, not
    // even .caravan/lock. By an App of its own: this one reads the cpanfile after the edit
    if let ProjectCommand::Add(a) = &cmd {
        App::new(app.ctx.clone()).check_add_names(&a.specs)?;
    }
    let _lock = if access.locks {
        Some(crate::project_state::lock(&app.ctx).map_err(|e| anyhow!("{}: {e}\n", app.ctx.in_root(PROJECT_STATE_DIR).join("lock").display()))?)
    } else {
        None
    };
    // a recipe file that doesn't parse: stop, rather than build without its recipes
    let prefs = if access.installs || matches!(cmd, ProjectCommand::TestDeps(_)) { app.check_prefs() } else { Ok(()) };
    let done = prefs.and_then(|()| match cmd {
        ProjectCommand::Install { frozen } => {
            app.frozen.set(frozen);
            app.cmd_install()?;
            app.note_optional()
        }
        ProjectCommand::Add(a) => app.cmd_add(a),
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
    });
    // an error is printed with the lock still held, before what waits for it starts
    Ok(done.map_or_else(die, |()| ExitCode::SUCCESS))
}

/// A command's error: exit 1, with one `error: ` before the message; a usage error as
/// clap's, exit 2
fn die(e: anyhow::Error) -> ExitCode {
    if let Some(u) = e.downcast_ref::<crate::UsageError>() {
        return u.print();
    }
    let msg = e.to_string();
    if !msg.trim().is_empty() {
        crate::print_error(&msg);
    } else if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    ExitCode::from(1)
}
