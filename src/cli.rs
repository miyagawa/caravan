//! The main CLI: from the command line to what each command runs.

mod args;
mod argv;
mod debug;
mod install;
mod run;
mod start;

pub(crate) use args::{cli_command, fix_usage, Cli};
pub(crate) use argv::arg_to_os;

use crate::context::Ctx;
use crate::errors::{exit_with, UsageError};
use crate::event::Verbosity;
use crate::locate::{enter_project, find_project};
use crate::project::{self, ProjectCommand};
use crate::{alias, help, indexes, libs, perls, project_state, runner, script, settings, sources, tool, trace, NAME};
use args::{AuditCommand, Command, ProjectInstallArgs};
use argv::{absolute_diff_files, args_from_os, checks_cooldown, hoist_verbosity, is_help, refuse_test, run_is_help, take_cooldown, take_cpanfile, take_indexes, take_pure_perl, wants_help};
use std::process::ExitCode;
use std::sync::atomic::Ordering;

/// Run a main CLI command in the project, from its root
fn in_project(name: &str, cmd: ProjectCommand) -> Result<ExitCode, ExitCode> {
    Ok(project::run(enter_project(name, true)?, cmd))
}

/// `caravan add`, `remove`, `update` or `prune` in the project, with the arguments `parse` reads
fn in_project_with(name: &str, args: Vec<String>, parse: project::ParseArgs) -> Result<ExitCode, ExitCode> {
    // `caravan add --test` names the cpanfile's test section
    refuse_test(name, &args, name != "add")?;
    let (args, pure_perl) = take_pure_perl(args);
    let (args, level) = project::take_level(args);
    let mut ctx = enter_project(name, true)?;
    ctx.opts.pure_perl = pure_perl;
    let cmd = parse(&ctx, &args);
    Ok(project::run_at(ctx, level, cmd))
}

/// Why a main CLI project command doesn't take the test options it used to: project
/// installs don't run dependencies' tests
pub(crate) fn no_install_tests(cmd: &str) -> String {
    format!("caravan {cmd} doesn't run dependencies' tests: caravan test-deps runs their suites (caravan lib install -t tests outside a project)")
}

/// The index or cooldown option of `cmd` that clap parsed, as a usage error: they're taken
/// out of the arguments before clap sees them (`take_indexes`, `take_cooldown`), so one
/// left is in a form those don't read, such as `-vi URL`
fn stripped_left(cmd: &Command) -> Option<UsageError> {
    let (path, index, cooldown): (&[&str], Option<&help::IndexOpts>, Option<&help::CooldownOpts>) = match cmd {
        Command::Install(a) => (&["install"], Some(&a.index), Some(&a.cooldown)),
        Command::List { index, cooldown, .. } => (&["list"], Some(index), Some(cooldown)),
        Command::Audit { cmd: Some(AuditCommand::Fix { index, cooldown, .. }), .. } => (&["audit", "fix"], Some(index), Some(cooldown)),
        Command::Audit { index, cooldown, .. } => (&["audit"], Some(index), Some(cooldown)),
        Command::Info { index, cooldown, .. } => (&["info"], Some(index), Some(cooldown)),
        Command::Lib { cmd: libs::LibCommand::Info(a) } => (&["lib", "info"], Some(a.index()), Some(a.cooldown())),
        Command::Package { index, .. } => (&["package"], Some(index), None),
        Command::Lib { cmd: libs::LibCommand::Install(a) } => (&["lib", "install"], Some(a.index()), Some(a.cooldown())),
        Command::Lib { cmd: libs::LibCommand::Look(a) } => (&["lib", "look"], Some(a.index()), Some(a.cooldown())),
        Command::Tool { cmd: tool::ToolCommand::Install { index, .. } } => (&["tool", "install"], Some(index), None),
        Command::Tool { cmd: tool::ToolCommand::Upgrade { index, .. } } => (&["tool", "upgrade"], Some(index), None),
        _ => return None,
    };
    let opt = index.and_then(|i| i.given()).or_else(|| cooldown.and_then(|c| c.given()))?;
    Some(UsageError(format!("error: give {opt} as an argument of its own ({opt} VALUE or {opt}=VALUE), not in a cluster of short options\n\n{}\n\nFor more information, try '--help'.\n", help::usage(path))))
}

/// The command line with an alias (`caravan cpanm`, or a program named `cpanm`) as the
/// main CLI's; and whether it was one
fn translate_alias(argv: Vec<String>) -> Result<(Vec<String>, bool), ExitCode> {
    let prog = argv.first().map(|a| a.rsplit('/').next().unwrap_or(a).to_string()).unwrap_or_default();
    let Some((tool, args)) = alias::named(&prog, &argv) else { return Ok((argv, false)) };
    let args = alias::translate(tool, args).map_err(|stop| stop.exit(tool))?;
    Ok((std::iter::once(NAME.to_string()).chain(args).collect(), true))
}

/// The error for a command that has another name now
fn renamed(argv: &[String]) -> Result<(), ExitCode> {
    let word = |i: usize| argv.get(i).map(String::as_str);
    let msg = match if word(1) == Some("help") { word(2) } else { word(1) } {
        Some("rollout") => "caravan rollout is now `caravan install --frozen --local`",
        Some("show") => "caravan show is now `caravan info`: caravan info MODULE describes the module, and caravan info --path MODULE prints its build directory",
        _ => return Ok(()),
    };
    Err(exit_with(2, msg))
}

/// Settle the cpanfile the command acts on, before anything looks the project up: `named`
/// (--cpanfile, taken out before clap), the one clap read, else CARAVAN_CPANFILE
fn choose_cpanfile(cmd: &Command, named: Option<String>, argv: &[String], aliased: bool) -> Result<(), ExitCode> {
    let named = named.or_else(|| match cmd {
        Command::Install(ProjectInstallArgs { cf, .. }) => cf.cpanfile.clone(),
        Command::Audit { cmd: Some(AuditCommand::Fix { cf, .. } | AuditCommand::Ack { cf, .. }), .. } => cf.cpanfile.clone(),
        Command::List { cf, .. } | Command::Audit { cf, .. } | Command::Tree { cf, .. } | Command::Info { cf, .. } | Command::Look { cf, .. } | Command::Package { cf, .. } => cf.cpanfile.clone(),
        _ => None,
    });
    // CARAVAN_CPANFILE is for the main CLI's commands that take --cpanfile: the tools the
    // aliases stand for don't read it, and a script has an environment of its own
    let takes = !aliased
        && match cmd {
            Command::Run { args } => script::parse(args.clone()).map_or(true, |r| !r.script && r.rest.first().and_then(|t| script::caravan_shebang(std::path::Path::new(t))) != Some(true)),
            Command::Install(_) | Command::Add { .. } | Command::Remove { .. } | Command::Update { .. } | Command::Prune { .. } | Command::Diff { .. } | Command::TestDeps { .. } | Command::List { .. } | Command::Audit { .. } | Command::Tree { .. } | Command::Info { .. } | Command::Look { .. } | Command::Package { .. } | Command::Exec { .. } => true,
            _ => false,
        };
    // `caravan add --help` prints its help, whatever the variable names (what follows exec's
    // and run's command is that command's)
    let asks_help = !matches!(cmd, Command::Exec { .. } | Command::Run { .. }) && wants_help(argv.get(2..).unwrap_or_default());
    let from_env = named.is_none() && takes && !asks_help;
    let named = if from_env { project_state::env_cpanfile() } else { named };
    project_state::set_named(named.as_deref(), from_env).map_err(|e| exit_with(2, e))?;
    if from_env && matches!(cmd, Command::Install(_) | Command::Add { .. } | Command::Remove { .. } | Command::Update { .. } | Command::Prune { .. } | Command::Audit { .. } | Command::Package { .. }) {
        project_state::allow_notice();
    }
    if aliased {
        project_state::set_aliased();
    }
    Ok(())
}

pub(crate) fn real_main() -> ExitCode {
    main_checked().unwrap_or_else(|code| code)
}

/// Err: the status of a command that stopped before it ran
fn main_checked() -> Result<ExitCode, ExitCode> {
    trace::mark(|| "main".into());
    indexes::remember_cwd();
    runner::install_signal_handlers();
    let (argv, aliased) = translate_alias(args_from_os(std::env::args_os()))?;
    let argv = hoist_verbosity(argv);
    // the index options first: `-i --cooldown 7d` is a missing index, not `-i --cooldown`'s
    // value taken away from under it
    let argv = take_indexes(argv).map_err(|e| exit_with(2, e))?;
    let checks = checks_cooldown(&argv);
    let argv = take_cooldown(argv).map_err(|e| exit_with(2, e))?;
    // a bad CARAVAN_COOLDOWN fails here, not when the first release is looked up;
    // caravan.toml's is checked once it's read (enter_project)
    if checks {
        settings::Settings::env().check().map_err(|e| exit_with(2, e))?;
    }
    if checks || argv.get(1).is_some_and(|c| matches!(c.as_str(), "package" | "diff")) {
        indexes::removed_settings().map_err(|e| exit_with(2, e))?;
    }
    perls::AUTO_INSTALL.store(true, Ordering::Relaxed);
    if argv.get(1).is_some_and(|c| c == "help") && !matches!(argv.get(2).map(String::as_str), Some("rollout" | "show")) {
        return Ok(help::help_main(&argv[2..]));
    }
    let (argv, named) = take_cpanfile(argv).map_err(|e| exit_with(2, e))?;
    renamed(&argv)?;
    let cli = <Cli as clap::FromArgMatches>::from_arg_matches(&cli_command().get_matches_from(&argv)).unwrap_or_else(|e| e.exit());
    // an index or cooldown option clap found is one the pre-parsers missed (`-vi URL`, with
    // -i in a cluster): an error, never a value that's then ignored
    if let Some(e) = stripped_left(&cli.command) {
        return Err(e.print());
    }
    choose_cpanfile(&cli.command, named, &argv, aliased)?;
    dispatch(cli.command)
}

fn dispatch(cmd: Command) -> Result<ExitCode, ExitCode> {
    match cmd {
        Command::Add { args } if wants_help(&args) => Ok(help::print_for(&["add"], &args)),
        Command::Remove { args } if wants_help(&args) => Ok(help::print_for(&["remove"], &args)),
        Command::Update { args } if wants_help(&args) => Ok(help::print_for(&["update"], &args)),
        Command::Prune { args } if wants_help(&args) => Ok(help::print_for(&["prune"], &args)),
        Command::TestDeps { args } if wants_help(&args) => Ok(help::print_for(&["test-deps"], &args)),
        Command::Diff { args } if wants_help(&args) => Ok(help::print_for(&["diff"], &args)),
        Command::Exec { args } if is_help(&args) => Ok(help::print_for(&["exec"], &args)),
        Command::Run { args } if run_is_help(&args) => Ok(help::print_for(&["run"], &args)),

        Command::Init { perl, force } => match start::init_main(perl.as_deref(), force) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(e) => Err(exit_with(1, format!("{e:#}"))),
        },
        Command::Install(a) => install::install_main(a),
        Command::Add { args } => start::add_main(args),
        Command::Remove { args } => in_project_with("remove", args, project::parse_remove),
        Command::Update { args } => in_project_with("update", args, project::parse_update),
        Command::Prune { args } => in_project_with("prune", args, project::parse_prune),
        Command::Package { cached, .. } => {
            let mut ctx = enter_project("package", true)?;
            if cached {
                ctx.package_cached = true;
                sources::restrict(&sources::Sources::new(sources::Mode::Offline, None));
            }
            Ok(project::run(ctx, ProjectCommand::Package))
        }
        Command::List { outdated: true, dev, .. } => in_project("list", ProjectCommand::ListOutdated { dev }),
        Command::List { .. } => in_project("list", ProjectCommand::List),
        Command::Audit { test, no_test, .. } | Command::Audit { cmd: Some(AuditCommand::Fix { test, no_test, .. }), .. } if test || no_test => Err(exit_with(2, no_install_tests("audit fix"))),
        Command::Audit { cmd: Some(AuditCommand::Ack { id, reason, until, offline, .. }), .. } => in_project("audit ack", ProjectCommand::AuditAck { id, reason, until, offline }),
        Command::Audit { cmd: Some(AuditCommand::Fix { force, .. }), .. } => in_project("audit fix", ProjectCommand::AuditFix { force }),
        Command::Audit { fix: true, force, .. } => in_project("audit", ProjectCommand::AuditFix { force }),
        Command::Audit { json, short, offline, .. } => in_project("audit", ProjectCommand::Audit { json, short, offline }),
        Command::Tree { module, invert, .. } => in_project("tree", ProjectCommand::Tree { module, invert }),
        Command::Info { module, all, outdated, dev, path, json, .. } => {
            perls::READ_ONLY.store(true, Ordering::Relaxed);
            in_project("info", ProjectCommand::Info(project::InfoArgs { module, all, outdated, dev, path, json }))
        }
        Command::Look { module, .. } => in_project("look", ProjectCommand::Look { module }),
        Command::TestDeps { args } => {
            let (args, level) = project::take_level(args);
            let ctx = enter_project("test-deps", true)?;
            let cmd = project::parse_test_deps(&ctx, &args);
            Ok(project::run_at(ctx, level, cmd))
        }
        Command::Diff { args } => {
            let two_files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
            let args = absolute_diff_files(args);
            // two snapshot files need no project
            let ctx = if two_files && find_project().is_none() { Ctx::default() } else { enter_project("diff", true)? };
            Ok(project::run_at(ctx, Verbosity::Normal, project::parse_diff(&args)))
        }
        Command::Exec { args } => {
            let argv: Vec<String> = args.into_iter().skip_while(|a| a == "--").collect();
            if argv.is_empty() {
                return Err(exit_with(2, "caravan exec needs a command: caravan exec -- COMMAND [ARGS...]"));
            }
            Ok(project::run(enter_project("exec", false)?, ProjectCommand::Exec { argv }))
        }
        Command::Run { args } => run::run_main(args),
        Command::Lib { cmd } => Ok(libs::main(cmd)),
        Command::Tool { cmd } => Ok(tool::main(cmd)),
        Command::Perl { args } => match perls::main(&args) {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(e) => Err(match e.downcast_ref::<UsageError>() {
                Some(u) => u.print(),
                None => exit_with(1, format!("{e:#}")),
            }),
        },
        Command::Cpanm { .. } | Command::Carmel { .. } | Command::Carton { .. } | Command::Cpm { .. } => unreachable!("the front ends are aliases"),
        Command::Version => {
            print!("{}", help::command().render_version());
            Ok(ExitCode::SUCCESS)
        }
        Command::Generate { args } => Ok(help::generate_main(&args)),
        Command::Debug { args } => {
            perls::AUTO_INSTALL.store(false, Ordering::Relaxed);
            Ok(debug::debug_main(&args))
        }
    }
}
