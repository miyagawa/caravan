//! The main CLI's project commands (caravan install, add, remove, update, prune, list, tree, info,
//! audit, diff, package, test-deps, exec): their options, the project lock, their errors
//! and exit codes, on [`App`]'s operations.

use super::*;

/// A main CLI project command: `args` is its name and its arguments
pub fn run_from_main_cli(mut ctx: Ctx, args: Vec<String>) -> ExitCode {
    // caravan test-deps with lock-test-deps runs with the locked set: an install that's out of
    // date (the cpanfile changed, the setting was just turned on) is made first, as caravan
    // run makes it, and pins what's missing; --frozen installs the snapshot as it is
    if args.first().is_some_and(|c| c == "test-deps") && ctx.lock_test_deps() {
        // its arguments as the command will read them. A usage error is the command's to
        // report, and installs nothing; nor does -h.
        let mut own = args[1..].to_vec();
        let (_, help) = take_options(&mut own, true);
        if help.is_none()
            && let Ok(parsed) = test_deps::TestDepsArgs::parse(&ctx, &own)
        {
            set_main_cli_verbosity(&args[1..]);
            if let Err(code) = crate::project_state::install_if_stale(&ctx, parsed.frozen, "caravan test-deps") {
                return code;
            }
        }
    }
    // what reads the installed project reads the builds it was installed with
    ctx.as_installed = args.first().is_some_and(|c| matches!(c.as_str(), "list" | "tree" | "info" | "find" | "look" | "rollout" | "package" | "test-deps"));
    match args.first() {
        Some(c) if takes_verbosity(c) => set_main_cli_verbosity(&args[1..]),
        // `caravan run` installs what's missing first: quietly, as it does
        _ => crate::event::set_verbosity(crate::event::Verbosity::Normal),
    }
    // a cpanfile from CARAVAN_CPANFILE, which a shell profile can leave set: the commands that
    // change or report on the project say so (not exec, run, or what's piped, as list's output)
    // its name when it's in the directory caravan started in, else its path
    if let Some(shown) = crate::project_state::notice_cpanfile()
        && crate::event::verbosity() != Some(crate::event::Verbosity::Quiet)
    {
        eprintln!("Using {shown} (from CARAVAN_CPANFILE)");
    }
    // CARAVAN_TRACE: the commands that install say how they install, and why, up front
    if args.first().is_some_and(|c| matches!(c.as_str(), "install" | "add" | "remove" | "update" | "prune" | "reinstall" | "audit")) {
        if args[0] != "audit" || args.iter().any(|a| a == "--fix") {
            ctx.warn_caravan_test();
        }
        let _ = (ctx.distroprefs(), ctx.show_logs(), ctx.lock_test_deps());
    }
    dispatch(ctx, args)
}

/// The commands that take caravan's -q, -v and -vv (the others' arguments are their own)
fn takes_verbosity(cmd: &str) -> bool {
    matches!(cmd, "install" | "add" | "remove" | "update" | "prune" | "reinstall" | "test-deps")
}

/// The main CLI's -q, -v and -vv in one of its commands' arguments (before any `--`), as its
/// output level ([`crate::event::Verbosity`]); unset, the default
pub fn set_main_cli_verbosity(args: &[String]) {
    let (mut quiet, mut verbose) = (false, 0u8);
    for a in args.iter().take_while(|a| *a != "--") {
        match a.as_str() {
            "-q" | "--quiet" => quiet = true,
            "-v" | "--verbose" => verbose += 1,
            "-vv" => verbose += 2,
            _ => {}
        }
    }
    crate::event::set_verbosity(crate::event::Verbosity::from_flags(quiet, verbose));
}

/// `caravan add`'s arguments checked before it starts a project for them, so that a bad one
/// leaves nothing behind; Err is the exit code, its message printed
pub fn check_add_args(args: &[String]) -> Result<(), ExitCode> {
    let args: Vec<String> = args.iter().filter(|a| !matches!(a.as_str(), "-v" | "-vv" | "-q" | "--quiet" | "--verbose" | "--no-verbose" | "--noverbose")).cloned().collect();
    let a = parse_add(&args, &cwd().join("cpanfile")).map_err(die)?;
    // a name no index has starts no project either; looked up as the project to be started
    // here would: with its caravan.toml (its indexes, a default that replaces CPAN)
    let root = cwd();
    let toml = crate::caravan_toml::load(&root).map_err(|e| {
        crate::errors::print_error(&e);
        ExitCode::from(2)
    })?;
    App::new(false, Ctx::project_at(&root, None, toml)).check_add_names(&a.specs).map_err(die)
}

/// A command, for the project `ctx` names
fn dispatch(ctx: Ctx, mut args: Vec<String>) -> ExitCode {
    if args.first().map(|a| a.as_str()) == Some("exec") {
        return match Runner::new(&ctx).and_then(|r| r.execute(&args[1..])) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }
    let run_args = split_run_args(&mut args);
    // the commands' own options, and -q and -vv (set_main_cli_verbosity read them)
    let levels = args.first().is_none_or(|c| takes_verbosity(c));
    let (verbose, cmd_override) = take_options(&mut args, levels);
    if cmd_override == Some("help")
        && let Some(text) = args.first().map(|c| crate::help::render(&[c.as_str()], true)).filter(|t| !t.is_empty())
    {
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    if let Some(c) = cmd_override {
        args.insert(0, c.to_string());
    }
    let cmd = if args.is_empty() { "install".to_string() } else { args.remove(0) };
    let app = App::new(verbose, ctx);
    // one install at a time per project; `caravan run` waits on it too. Every
    // command that writes the snapshot takes it, and test-deps, which reads it and
    // builds what the suites need, so it never reads a half-written one;
    // audit fix updates; audit ack edits caravan.toml, which caravan add -i may put back
    let writes_snapshot = matches!(cmd.as_str(), "install" | "update" | "prune" | "reinstall" | "add" | "remove" | "test-deps") || cmd == "audit" && (args.iter().any(|a| a == "--fix") || args.first().is_some_and(|a| a == "--ack"));
    // caravan add's arguments and names, before the lock: a bad one leaves nothing behind, not
    // even .caravan/lock
    if cmd == "add"
        && let Err(e) = app.check_add(&args)
    {
        return die(e);
    }
    let _lock = if writes_snapshot {
        match crate::project_state::lock(&app.ctx) {
            Ok(l) => Some(l),
            Err(e) => return die(anyhow!("{}: {e}\n", app.ctx.in_root(PROJECT_STATE_DIR).join("lock").display())),
        }
    } else {
        None
    };
    // a recipe file that doesn't parse: stop, rather than build without its recipes
    // (audit ack builds nothing)
    if writes_snapshot && !(cmd == "audit" && args.first().is_some_and(|a| a == "--ack")) && let Err(e) = app.check_prefs() {
        return die(e);
    }
    if cmd == "run" {
        let args = run_args.unwrap_or(args);
        return match Runner::new(&app.ctx).and_then(|r| r.run(&args)) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }
    let res = match cmd.as_str() {
        "help" => return crate::help::print(&[], false),
        "list" if args.iter().any(|a| a == "--outdated") => app.cmd_list_outdated(args.iter().any(|a| a == "--dev")),
        "audit" => app.cmd_audit(&args),
        "tree" => app.cmd_tree_args(&args),
        "info" => app.cmd_info(&args),
        "add" => app.cmd_add(&args),
        "remove" => app.cmd_remove(&args),
        "diff" => app.cmd_diff(&args),
        "test-deps" => app.cmd_test_deps(&args),
        // the rest are the ones Carmel has too
        _ => match command(&app, &cmd, &args) {
            Some(res) => res,
            None => {
                eprintln!("error: unknown command: {cmd}. Run `caravan help` for the commands.");
                return ExitCode::from(2);
            }
        },
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => die(e),
    }
}

/// A command's error: exit 1, with one `error: ` before the message; a usage error as
/// clap's, exit 2
fn die(e: anyhow::Error) -> ExitCode {
    if let Some(u) = e.downcast_ref::<crate::errors::UsageError>() {
        return u.print();
    }
    let msg = e.to_string();
    if !msg.trim().is_empty() {
        crate::errors::print_error(&msg);
    } else if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    ExitCode::from(1)
}
