//! The main CLI: its clap commands, and what each one runs.

mod argv;
mod debug;
mod start;

pub(crate) use argv::arg_to_os;

use clap::{Parser, Subcommand};
use crate::context::Ctx;
use argv::{absolute_diff_files, args_from_os, checks_cooldown, hoist_verbosity, is_help, refuse_test, run_is_help, take_cooldown, take_cpanfile, take_indexes, take_pure_perl, wants_help};
use debug::{debug_main};
use start::{add_main, init_main};
use crate::errors::{UsageError, print_error};
use crate::locate::{enter_project, find_project};
use crate::{alias, help, indexes, libs, perls, project, project_state, runner, scan, script, settings, sources, tool, trace, NAME};

use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = NAME,
    version,
    about = "Install CPAN modules and manage Perl projects and perl versions",
    long_about = help::CARAVAN_LONG,
    after_long_help = help::CARAVAN_EXAMPLES
)]
pub(crate) struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a cpanfile in the current directory
    #[command(long_about = help::INIT_LONG, after_long_help = help::INIT_EXAMPLES)]
    Init {
        /// Pin a perl version in .perl-version, and download it if needed
        #[arg(long)]
        perl: Option<String>,
        /// Start a project here even inside another project's directory
        #[arg(short, long)]
        force: bool,
    },
    /// Install the modules in the cpanfile using the versions in cpanfile.snapshot
    #[command(long_about = help::INSTALL_LONG, after_long_help = help::INSTALL_EXAMPLES, alias = "i")]
    Install(ProjectInstallArgs),
    /// Add requirements to the cpanfile and reinstall the project
    #[command(disable_help_flag = true)]
    Add {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove requirements from the cpanfile and reinstall the project
    #[command(disable_help_flag = true, alias = "rm")]
    Remove {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Install newer versions allowed by the cpanfile and update the snapshot
    #[command(disable_help_flag = true)]
    Update {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Drop the pins in cpanfile.snapshot that this machine doesn't need
    #[command(disable_help_flag = true)]
    Prune {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Compare snapshots and read the changes in each release
    #[command(disable_help_flag = true)]
    Diff {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run the test suites of the project's dependencies
    #[command(name = "test-deps", disable_help_flag = true)]
    TestDeps {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// List the project's distributions by main module and version
    #[command(long_about = help::LIST_LONG)]
    List {
        /// Show newer CPAN releases and whether caravan update can install them
        #[arg(long)]
        outdated: bool,
        /// With --outdated, also show newer developer (TRIAL) releases on MetaCPAN
        #[arg(long, requires = "outdated")]
        dev: bool,
        #[command(flatten)]
        cooldown: help::CooldownOpts,
        #[command(flatten)]
        index: help::IndexOpts,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Check cpanfile.snapshot for known security issues
    #[command(long_about = help::AUDIT_LONG, after_long_help = help::AUDIT_EXAMPLES, args_conflicts_with_subcommands = true)]
    Audit {
        #[command(subcommand)]
        cmd: Option<AuditCommand>,
        /// Print affected distributions and advisories as JSON
        #[arg(long)]
        json: bool,
        /// Print one line for each affected distribution
        #[arg(long, conflicts_with = "json")]
        short: bool,
        /// Read advisories from the cache
        #[arg(long)]
        offline: bool,
        /// caravan audit fix, as 1.0 spelt it
        #[arg(long, hide = true)]
        fix: bool,
        /// caravan audit fix --force, as 1.0 spelt it
        #[arg(long, requires = "fix", hide = true)]
        force: bool,
        /// Not taken: caravan audit fix doesn't run dependencies' tests (caravan test-deps does)
        #[arg(long = "test", short = 't', hide = true)]
        test: bool,
        #[arg(long, hide = true)]
        no_test: bool,
        #[command(flatten)]
        cooldown: help::CooldownOpts,
        #[command(flatten)]
        index: help::IndexOpts,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Show which modules the project needs and what they depend on
    #[command(long_about = help::TREE_LONG, after_long_help = help::TREE_EXAMPLES)]
    Tree {
        /// Start at this module
        module: Option<String>,
        /// Follow each chain of requirements back to the cpanfile
        #[arg(short, long, requires = "module")]
        invert: bool,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Describe a module as the project has it: its pin, requirements and what requires it
    #[command(long_about = help::INFO_LONG, after_long_help = help::INFO_EXAMPLES)]
    Info {
        /// Module name, such as Plack::Request
        module: String,
        /// List the requirements of every phase and every package of the distribution
        #[arg(long)]
        all: bool,
        /// Ask the index for a newer release and whether caravan update can install it
        #[arg(long)]
        outdated: bool,
        /// With --outdated, also show a newer developer (TRIAL) release on MetaCPAN
        #[arg(long, requires = "outdated")]
        dev: bool,
        /// Print only the build directory
        #[arg(long, conflicts_with_all = ["all", "outdated", "json"])]
        path: bool,
        /// Print the description as JSON
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        cooldown: help::CooldownOpts,
        #[command(flatten)]
        index: help::IndexOpts,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Open a shell in the build directory of the distribution that provides a module
    #[command(long_about = help::LOOK_LONG)]
    Look {
        /// Module name, such as Plack::Request
        module: String,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Copy CPAN archives and an index into vendor/cache for use without CPAN access
    #[command(long_about = help::PACKAGE_LONG)]
    Package {
        #[command(flatten)]
        cf: CpanfileArg,
        /// Copy only what the download cache has: download no missing archive
        #[arg(long)]
        cached: bool,
        #[command(flatten)]
        index: help::IndexOpts,
    },
    /// Run a command with the project's perl and modules
    #[command(disable_help_flag = true)]
    Exec {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run a Perl script, a one-liner or a command
    #[command(disable_help_flag = true)]
    Run {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Manage CPAN modules outside a project, in a perl's site library or a local::lib
    #[command(subcommand_required = true, arg_required_else_help = true, long_about = help::LIB_LONG)]
    Lib {
        #[command(subcommand)]
        cmd: libs::LibCommand,
    },
    /// Install CPAN commands on your PATH, each in an environment of its own
    #[command(subcommand_required = true, arg_required_else_help = true, long_about = help::TOOL_LONG)]
    Tool {
        #[command(subcommand)]
        cmd: tool::ToolCommand,
    },
    /// List, download and choose perl versions
    #[command(disable_help_flag = true)]
    Perl {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print caravan's version, as caravan --version does
    #[command(long_about = help::VERSION_LONG)]
    Version,
    /// cpanm alias: common cpanm commands, run as caravan lib install or caravan install
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Cpanm {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Carmel alias: carmel install, exec and rollout, run as the main CLI's commands
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Carmel {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// cpm alias: cpm install, run as caravan lib install or caravan install --local
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Cpm {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Carton alias: carton install, exec, list and tree, run as the main CLI's commands
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Carton {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Write the man pages: caravan generate man DIR (into DIR/man1, man5 and man7)
    #[command(hide = true)]
    Generate {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Internal hooks used by the test suite
    #[command(hide = true)]
    Debug {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(clap::Args)]
pub(crate) struct ProjectInstallArgs {
    /// Not taken: caravan install installs the project (caravan add Foo adds a module to it;
    /// caravan lib install installs modules without one)
    #[arg(hide = true)]
    targets: Vec<String>,
    /// Replace local/ with a local::lib copy of the project modules
    #[arg(long)]
    local: bool,
    /// Not taken: a project's copy goes into local/ (--local)
    #[arg(short = 'L', long = "local-lib", alias = "rollout", value_name = "DIR", hide = true)]
    local_lib: Option<String>,
    /// Require the snapshot and leave it unchanged
    #[arg(long, alias = "deployment")]
    frozen: bool,
    /// Use vendor/cache for CPAN archives
    #[arg(long)]
    cached: bool,
    #[arg(short = 'g', long = "global", hide = true)]
    global: bool,
    /// Not taken: caravan install doesn't run dependencies' tests (caravan test-deps does)
    #[arg(long = "test", short = 't', hide = true)]
    test: bool,
    #[arg(long, hide = true)]
    no_test: bool,
    /// Build this many distributions at once (default is CPU count)
    #[arg(short = 'j', long)]
    jobs: Option<usize>,
    /// Not taken: it only meant installing despite failed tests
    #[arg(short = 'f', long, hide = true)]
    force: bool,
    /// Print the end of the build log on failure
    #[arg(long, overrides_with = "no_show_logs", hide_short_help = true)]
    show_logs: bool,
    /// Omit the build log on failure
    #[arg(long, hide_short_help = true)]
    no_show_logs: bool,
    /// Show each dist's steps; -vv also shows the build commands' output
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
    /// Print only errors
    #[arg(short, long)]
    quiet: bool,
    /// Include this cpanfile feature (repeat for more)
    #[arg(long = "feature", value_name = "NAME")]
    features: Vec<String>,
    /// Install every cpanfile feature
    #[arg(long)]
    all_features: bool,
    /// Install no cpanfile features, whatever caravan.toml says
    #[arg(long, conflicts_with_all = ["features", "all_features"], hide_short_help = true)]
    no_features: bool,
    /// With --local, also copy the test requirements into local/
    #[arg(long)]
    with_test: bool,
    /// With --local, also copy the develop requirements into local/
    #[arg(long, hide_short_help = true)]
    with_develop: bool,
    /// Build pure-Perl, without compiled XS where a dist can, for hosts without a compiler
    #[arg(long, overrides_with = "no_pure_perl")]
    pure_perl: bool,
    /// Build compiled XS as usual, whatever caravan.toml or CARAVAN_PURE_PERL say
    #[arg(long, hide_short_help = true)]
    no_pure_perl: bool,
    #[command(flatten)]
    cooldown: help::CooldownOpts,
    #[command(flatten)]
    index: help::IndexOpts,
    #[command(flatten)]
    cf: CpanfileArg,
}

/// `caravan audit fix` and `caravan audit ack`
#[derive(Subcommand)]
enum AuditCommand {
    /// Install the releases that fix the snapshot's advisories, as the cpanfile allows
    #[command(long_about = help::AUDIT_FIX_LONG, after_long_help = help::AUDIT_FIX_EXAMPLES)]
    Fix {
        /// Also change cpanfile requirements that block a fix
        #[arg(long)]
        force: bool,
        /// Not taken: caravan audit fix doesn't run dependencies' tests (caravan test-deps does)
        #[arg(long = "test", short = 't', hide = true)]
        test: bool,
        #[arg(long, hide = true)]
        no_test: bool,
        #[command(flatten)]
        cooldown: help::CooldownOpts,
        #[command(flatten)]
        index: help::IndexOpts,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Acknowledge advisories in caravan.toml, so caravan audit stops reporting them
    #[command(long_about = help::AUDIT_ACK_LONG, after_long_help = help::AUDIT_ACK_EXAMPLES)]
    Ack {
        /// The advisory: its id, a CVE, or a pattern where * matches any text
        #[arg(value_name = "ID")]
        id: String,
        /// Why the advisory doesn't apply
        #[arg(long, value_name = "TEXT", required = true)]
        reason: String,
        /// The date (YYYY-MM-DD, after today) to report the advisory again from
        #[arg(long, value_name = "DATE")]
        until: Option<String>,
        /// Read advisories from the cache
        #[arg(long)]
        offline: bool,
        #[command(flatten)]
        cf: CpanfileArg,
    },
}

/// `--cpanfile FILE`, for the project commands clap parses (the others take it out of their
/// arguments first: take_cpanfile)
#[derive(clap::Args, Default)]
pub(crate) struct CpanfileArg {
    /// Use FILE instead of the project's cpanfile (or set CARAVAN_CPANFILE)
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
}

/// The main CLI's clap command, as it parses the arguments (`help::command` has the help of
/// the commands that parse their own)
pub(crate) fn cli_command() -> clap::Command {
    fix_usage(<Cli as clap::CommandFactory>::command())
}

/// `cmd` with each subcommand's usage line fixed to its full form: clap's errors otherwise
/// build it from the arguments given (`Usage: caravan install --frozen` for a mistyped
/// `--frozne`), which reads as if those were required
pub(crate) fn fix_usage(mut cmd: clap::Command) -> clap::Command {
    fn fix(mut cmd: clap::Command) -> clap::Command {
        let names: Vec<String> = cmd.get_subcommands().map(|s| s.get_name().to_string()).collect();
        for n in names {
            cmd = cmd.mut_subcommand(&n, |mut sub| {
                if sub.get_overridden_usage().is_some() {
                    return fix(sub);
                }
                let usage = sub.render_usage().to_string();
                let usage = usage.strip_prefix("Usage: ").unwrap_or(&usage).to_string();
                fix(sub).override_usage(usage)
            });
        }
        cmd
    }
    cmd.build();
    fix(cmd)
}

/// Run a main CLI command in the project (see `enter_project`)
fn in_project(cmd: &str, chdir: bool, f: impl FnOnce(Ctx) -> ExitCode) -> ExitCode {
    match enter_project(cmd, chdir) {
        Ok(ctx) => f(ctx),
        Err(code) => code,
    }
}

/// Why a main CLI project command doesn't take the test options it used to: project
/// installs don't run dependencies' tests
pub(crate) fn no_install_tests(cmd: &str) -> String {
    format!("caravan {cmd} doesn't run dependencies' tests: caravan test-deps runs their suites (caravan lib install -t tests outside a project)")
}

/// A main CLI command that installs, with its --pure-perl / --no-pure-perl (`Ctx::pure_perl`)
fn with_pure_perl(mut ctx: Ctx, pure_perl: Option<bool>) -> Ctx {
    ctx.opts.pure_perl = pure_perl;
    ctx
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

/// `caravan install`: the project, Carmel-style (artifacts + snapshot), copied into local/ only with --local
fn install_main(a: ProjectInstallArgs) -> ExitCode {
    if !a.targets.is_empty() || a.global {
        // modules or -g (caravan install -L DIR Foo / -g Foo): refused, naming the commands that
        // install modules (caravan add, caravan lib install, caravan tool install)
        let names = if a.targets.is_empty() { "Foo".to_string() } else { a.targets.join(" ") };
        eprintln!("error: caravan install installs the project and takes no modules\n");
        let lines = [
            (format!("caravan add {names}"), "add to this project's cpanfile and install".to_string()),
            match &a.local_lib {
                Some(dir) => (format!("caravan lib install -l {dir} {names}"), format!("install into the local::lib {dir}")),
                None => (format!("caravan lib install {names}"), "install into the perl's site library, outside any project".to_string()),
            },
            (format!("caravan tool install {}", a.targets.first().map(String::as_str).unwrap_or("Foo")), "put its commands on your PATH, in an environment of their own".to_string()),
        ];
        let w = lines.iter().map(|(c, _)| c.len()).max().unwrap_or(0);
        for (c, what) in &lines {
            eprintln!("  {c:<w$}  {what}");
        }
        return ExitCode::from(2);
    }
    // project installs don't run dependencies' tests
    if a.test || a.no_test {
        print_error(no_install_tests("install"));
        return ExitCode::from(2);
    }
    if a.force {
        print_error("-f only meant installing despite failed tests, which caravan install doesn't run");
        return ExitCode::from(2);
    }
    // a project's copy only goes into its local/
    if let Some(dir) = &a.local_lib {
        eprintln!("error: caravan install doesn't take -L {dir}: a project's modules are copied only into its local/\n");
        eprintln!("  caravan install --local              copy this project's modules into local/");
        eprintln!("  caravan lib install -L {dir} MODULE  install modules into {dir}, outside the project");
        return ExitCode::from(2);
    }
    let mut ctx = match enter_project("install", true) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let show_logs = if a.show_logs {
        Some(true)
    } else if a.no_show_logs {
        Some(false)
    } else {
        None
    };
    // the command line, else caravan.toml (`[install] features`), else the default
    let features = if a.all_features {
        project::FeatureChoice::All
    } else if a.no_features {
        project::FeatureChoice::Explicit(vec![])
    } else if !a.features.is_empty() {
        project::FeatureChoice::Explicit(a.features.clone())
    } else {
        project::FeatureChoice::Default
    };
    let pure_perl = if a.pure_perl {
        Some(true)
    } else if a.no_pure_perl {
        Some(false)
    } else {
        None
    };
    ctx.opts = project::ProjectOpts { jobs: a.jobs, show_logs, features, with_test: a.with_test, with_develop: a.with_develop, pure_perl, choose_pure_perl: true };
    let mut args = vec!["install".to_string()];
    if a.quiet {
        args.push("-q".into());
    }
    for _ in 0..a.verbose {
        args.push("-v".into());
    }
    if a.frozen {
        args.push("--frozen".into());
    }
    if a.cached {
        if !std::path::Path::new("vendor/cache/modules/02packages.details.txt.gz").exists() {
            print_error("caravan install --cached needs vendor/cache; run `caravan package` where the project installs");
            return ExitCode::from(2);
        }
        ctx.cached = true;
        sources::restrict(&sources::Sources::new(sources::Mode::Offline, None));
    }
    if a.local {
        ctx.rollout_local = true;
    }
    project::run_from_main_cli(ctx, args)
}

pub(crate) fn real_main() -> ExitCode {
    trace::mark(|| "main".into());
    indexes::remember_cwd();
    runner::install_signal_handlers();
    let mut argv = args_from_os(std::env::args_os());
    let prog = argv.first().map(|a| a.rsplit('/').next().unwrap_or(a).to_string()).unwrap_or_default();
    // the front ends' names are aliases: their arguments become a main-CLI command line,
    // run as if it had been typed
    let aliased = alias::named(&prog, &argv).is_some();
    if let Some((tool, args)) = alias::named(&prog, &argv).map(|(t, a)| (t.to_string(), a.to_vec())) {
        match alias::translate(&tool, &args) {
            Ok(a) => argv = std::iter::once(NAME.to_string()).chain(a).collect(),
            Err(stop) => return stop.exit(&tool),
        }
    }
    // `caravan -q install`: the output level goes with the command, as `caravan install -q`
    let argv = hoist_verbosity(argv);
    // the index options first: `-i --cooldown 7d` is a missing index, not `-i --cooldown`'s
    // value taken away from under it
    let argv = match take_indexes(argv) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    let checks = checks_cooldown(&argv);
    let argv = match take_cooldown(argv) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    // a bad CARAVAN_COOLDOWN fails here, not when the first release is looked up;
    // caravan.toml's is checked once it's read (enter_project)
    if checks && let Err(e) = settings::Settings::env().check() {
        print_error(&e);
        return ExitCode::from(2);
    }
    // CARAVAN_MIRROR and CARAVAN_MIRROR_ONLY set nothing: set (and not empty, nor
    // CARAVAN_MIRROR_ONLY=0), they're an error naming what replaces them
    if (checks || argv.get(1).is_some_and(|c| matches!(c.as_str(), "package" | "diff")))
        && let Err(e) = indexes::removed_settings()
    {
        print_error(&e);
        return ExitCode::from(2);
    }
    let auto = |on: bool| perls::AUTO_INSTALL.store(on, std::sync::atomic::Ordering::Relaxed);
    auto(true);
    // `caravan help CMD`: its man page, else what `caravan CMD --help` says
    if argv.get(1).map(String::as_str) == Some("help") && !matches!(argv.get(2).map(String::as_str), Some("rollout" | "show")) {
        return help::help_main(&argv[2..]);
    }
    let (argv, named) = match take_cpanfile(argv) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    // not a main CLI command: the error names what does it (caravan carmel rollout is Carmel's)
    if argv.get(1).map(String::as_str) == Some("rollout") || argv.get(1).map(String::as_str) == Some("help") && argv.get(2).map(String::as_str) == Some("rollout") {
        eprintln!("error: caravan rollout is now `caravan install --frozen --local`");
        return ExitCode::from(2);
    }
    if argv.get(1).map(String::as_str) == Some("show") || argv.get(1).map(String::as_str) == Some("help") && argv.get(2).map(String::as_str) == Some("show") {
        eprintln!("error: caravan show is now `caravan info`: caravan info MODULE describes the module, and caravan info --path MODULE prints its build directory");
        return ExitCode::from(2);
    }
    let cli = match <Cli as clap::FromArgMatches>::from_arg_matches(&cli_command().get_matches_from(&argv)) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    // an index or cooldown option clap found is one the pre-parsers missed (`-vi URL`, with
    // -i in a cluster): an error, never a value that's then ignored
    if let Some(e) = stripped_left(&cli.command) {
        return e.print();
    }
    // the cpanfile a project command acts on, before anything looks the project up
    let named = named.or_else(|| match &cli.command {
        Command::Install(ProjectInstallArgs { cf, .. }) => cf.cpanfile.clone(),
        Command::Audit { cmd: Some(AuditCommand::Fix { cf, .. } | AuditCommand::Ack { cf, .. }), .. } => cf.cpanfile.clone(),
        Command::List { cf, .. } | Command::Audit { cf, .. } | Command::Tree { cf, .. } | Command::Info { cf, .. } | Command::Look { cf, .. } | Command::Package { cf, .. } => cf.cpanfile.clone(),
        _ => None,
    });
    // else CARAVAN_CPANFILE, for the main CLI's commands that take --cpanfile (not the aliases:
    // the tools they stand for don't read it), and not for a script's own environment
    let takes = !aliased
        && match &cli.command {
            Command::Run { args } => script::parse(args.clone()).map_or(true, |r| !r.script && r.rest.first().and_then(|t| script::caravan_shebang(std::path::Path::new(t))) != Some(true)),
            c => matches!(
                c,
                Command::Install(_) | Command::Add { .. } | Command::Remove { .. } | Command::Update { .. } | Command::Prune { .. } | Command::Diff { .. } | Command::TestDeps { .. } | Command::List { .. } | Command::Audit { .. } | Command::Tree { .. } | Command::Info { .. } | Command::Look { .. } | Command::Package { .. } | Command::Exec { .. }
            ),
        };
    // `caravan add --help`: its help, whatever the variable names (exec's and run's arguments
    // after the command are what they run)
    let asks_help = !matches!(&cli.command, Command::Exec { .. } | Command::Run { .. }) && argv.iter().skip(2).take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help");
    let takes = takes && !asks_help;
    let env = named.is_none() && takes;
    let named = named.or_else(|| project_state::env_cpanfile().filter(|_| takes));
    if let Err(e) = project_state::set_named(named.as_deref(), env) {
        print_error(&e);
        return ExitCode::from(2);
    }
    if env && matches!(&cli.command, Command::Install(_) | Command::Add { .. } | Command::Remove { .. } | Command::Update { .. } | Command::Prune { .. } | Command::Audit { .. } | Command::Package { .. }) {
        project_state::allow_notice();
    }
    if aliased {
        project_state::set_aliased();
    }
    if matches!(cli.command, Command::Debug { .. }) {
        auto(false);
    }
    match cli.command {
        Command::Install(a) => install_main(a),
        Command::Init { perl, force } => match init_main(perl.as_deref(), force) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                print_error(format!("{e:#}"));
                ExitCode::from(1)
            }
        },
        Command::Package { cached, .. } => in_project("package", true, |mut c| {
            if cached {
                c.package_cached = true;
                sources::restrict(&sources::Sources::new(sources::Mode::Offline, None));
            }
            project::run_from_main_cli(c, vec!["package".into()])
        }),
        Command::List { outdated, dev, .. } => in_project("list", true, |c| {
            let mut a = vec!["list".to_string()];
            if outdated {
                a.push("--outdated".into());
            }
            if dev {
                a.push("--dev".into());
            }
            project::run_from_main_cli(c, a)
        }),
        Command::Audit { test, no_test, .. } | Command::Audit { cmd: Some(AuditCommand::Fix { test, no_test, .. }), .. } if test || no_test => {
            print_error(no_install_tests("audit fix"));
            ExitCode::from(2)
        }
        // the project side takes them as arguments: --ack ID --reason TEXT [--until DATE]
        // first, or --fix [--force]
        Command::Audit { cmd: Some(AuditCommand::Ack { id, reason, until, offline, .. }), .. } => in_project("audit ack", true, |c| {
            let mut a: Vec<String> = ["audit", "--ack", &id, "--reason", &reason].map(String::from).to_vec();
            if let Some(u) = until {
                a.extend(["--until".to_string(), u]);
            }
            if offline {
                a.push("--offline".into());
            }
            project::run_from_main_cli(c, a)
        }),
        Command::Audit { cmd: Some(AuditCommand::Fix { force, .. }), .. } => in_project("audit fix", true, |c| {
            let mut a = vec!["audit".to_string(), "--fix".to_string()];
            if force {
                a.push("--force".into());
            }
            project::run_from_main_cli(c, a)
        }),
        Command::Audit { json, short, offline, fix, force, .. } => in_project("audit", true, |c| {
            let mut a = vec!["audit".to_string()];
            if fix {
                a.push("--fix".into());
            }
            if force {
                a.push("--force".into());
            }
            if json {
                a.push("--json".into());
            }
            if short {
                a.push("--short".into());
            }
            if offline {
                a.push("--offline".into());
            }
            project::run_from_main_cli(c, a)
        }),
        Command::TestDeps { args } if wants_help(&args) => help::print_for(&["test-deps"], &args),
        Command::Diff { args } if wants_help(&args) => help::print_for(&["diff"], &args),
        Command::TestDeps { args } => in_project("test-deps", true, |c| project::run_from_main_cli(c, std::iter::once("test-deps".to_string()).chain(args).collect())),
        Command::Diff { args } => {
            let two_files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
            let args = absolute_diff_files(args);
            let argv = std::iter::once("diff".to_string()).chain(args).collect();
            // two snapshot files need no project
            if two_files && find_project().is_none() {
                return project::run_from_main_cli(Ctx::default(), argv);
            }
            in_project("diff", true, |c| project::run_from_main_cli(c, argv))
        }
        Command::Tree { module, invert, .. } => in_project("tree", true, |c| {
            let mut a = vec!["tree".to_string()];
            a.extend(module);
            if invert {
                a.push("--invert".into());
            }
            project::run_from_main_cli(c, a)
        }),
        Command::Info { module, all, outdated, dev, path, json, .. } => {
            perls::READ_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
            in_project("info", true, |c| {
            let mut a = vec!["info".to_string()];
            for (on, flag) in [(all, "--all"), (outdated, "--outdated"), (dev, "--dev"), (path, "--path"), (json, "--json")] {
                if on {
                    a.push(flag.into());
                }
            }
            a.push(module);
            project::run_from_main_cli(c, a)
            })
        }
        Command::Look { module, .. } => in_project("look", true, |c| project::run_from_main_cli(c, vec!["look".into(), module])),
        Command::Add { args } if wants_help(&args) => help::print_for(&["add"], &args),
        Command::Remove { args } if wants_help(&args) => help::print_for(&["remove"], &args),
        Command::Update { args } if wants_help(&args) => help::print_for(&["update"], &args),
        Command::Prune { args } if wants_help(&args) => help::print_for(&["prune"], &args),
        Command::Add { args } => {
            if let Err(code) = refuse_test("add", &args, false) {
                return code;
            }
            let (args, pp) = take_pure_perl(args);
            add_main(args, pp)
        }
        Command::Remove { args } => {
            if let Err(code) = refuse_test("remove", &args, true) {
                return code;
            }
            let (args, pp) = take_pure_perl(args);
            in_project("remove", true, |c| project::run_from_main_cli(with_pure_perl(c, pp), std::iter::once("remove".to_string()).chain(args).collect()))
        }
        Command::Update { args } => {
            if let Err(code) = refuse_test("update", &args, true) {
                return code;
            }
            let (args, pp) = take_pure_perl(args);
            in_project("update", true, |c| project::run_from_main_cli(with_pure_perl(c, pp), std::iter::once("update".to_string()).chain(args).collect()))
        }
        Command::Prune { args } => {
            if let Err(code) = refuse_test("prune", &args, true) {
                return code;
            }
            let (args, pp) = take_pure_perl(args);
            in_project("prune", true, |c| project::run_from_main_cli(with_pure_perl(c, pp), std::iter::once("prune".to_string()).chain(args).collect()))
        }
        Command::Exec { args } if is_help(&args) => help::print_for(&["exec"], &args),
        Command::Run { args } if run_is_help(&args) => help::print_for(&["run"], &args),
        Command::Exec { args } if args.iter().all(|a| a == "--") => {
            print_error("caravan exec needs a command: caravan exec -- COMMAND [ARGS...]");
            ExitCode::from(2)
        }
        Command::Exec { args } => in_project("exec", false, |c| project::run_from_main_cli(c, std::iter::once("exec".to_string()).chain(args.into_iter().skip_while(|a| a == "--")).collect())),
        Command::Run { args } => {
            let r = match script::parse(args) {
                Ok(r) => r,
                Err(e) => {
                    print_error(&e);
                    return ExitCode::from(2);
                }
            };
            script::set_run_verbosity(&r);
            // the script's own environment, as uv run gives a script with inline metadata
            // with --auto, the script can come after perl's switches (-MFoo script.pl)
            let target = if r.auto { scan::command_line(&r.rest).script } else { r.rest.first().cloned() };
            let block = target.filter(|t| std::path::Path::new(t).is_file()).and_then(|t| std::fs::read(t).ok()).and_then(|b| script::inline_block(&String::from_utf8_lossy(&b)));
            // --cpanfile names the project's environment: a script's own isn't it (--with adds
            // to the project's)
            if project_state::named().is_some() && r.script {
                eprintln!("error: caravan run --cpanfile runs with a project's cpanfile; --script makes a script's own environment");
                return ExitCode::from(2);
            }
            let block = block.filter(|_| project_state::named().is_none());
            // `caravan run ./tool` for a `#!/usr/bin/env -S caravan run --script` tool: as its #! runs it
            let mut r = r;
            if project_state::named().is_none() && r.rest.first().and_then(|t| script::caravan_shebang(std::path::Path::new(t))) == Some(true) {
                r.script = true;
            }
            if r.write && !r.auto {
                print_error("caravan run --write writes what --auto finds: caravan run --auto --write SCRIPT");
                return ExitCode::from(2);
            }
            if r.dry_run && !r.auto {
                print_error("caravan run --dry-run prints what --auto finds: caravan run --auto --dry-run SCRIPT");
                return ExitCode::from(2);
            }
            if r.auto && project_state::named().is_some() {
                print_error("caravan run --auto gives a script its own environment; --cpanfile runs with a project's");
                return ExitCode::from(2);
            }
            if r.auto && r.frozen {
                print_error("caravan run --frozen is for a project's cpanfile.snapshot, not a script's own modules");
                return ExitCode::from(2);
            }
            // --write edits the script's block and stops: it doesn't run the script
            if r.write && !r.dry_run {
                return script::write(&r, block.as_deref());
            }
            if r.write
                && let Err(e) = script::write_target(&r)
            {
                print_error(&e);
                return ExitCode::from(2);
            }
            let (block, auto) = if r.auto {
                match script::auto(&r, block) {
                    Ok((b, a)) => (b, Some(a)),
                    Err(e) => {
                        print_error(&e);
                        return ExitCode::from(2);
                    }
                }
            } else {
                (block, None)
            };
            // --dry-run shows the guess on stdout (no script runs), and installs, runs and
            // writes nothing
            if let Some(a) = auto.as_ref().filter(|_| r.dry_run) {
                println!("{}", a.message(r.write));
                // --write --dry-run: the block as --write would leave it
                if r.write && !a.added.is_empty() {
                    match script::write_preview(&a.script, &a.added) {
                        Ok(b) => print!("{b}"),
                        Err(e) => {
                            print_error(&e);
                            return ExitCode::from(1);
                        }
                    }
                }
                return ExitCode::SUCCESS;
            }
            if auto.is_some() || script::wanted(&r, block.as_deref(), find_project().is_some()) {
                if r.frozen {
                    eprintln!("error: caravan run --frozen is for a project's cpanfile.snapshot, not a script's own modules");
                    return ExitCode::from(2);
                }
                project_state::ignore_named();
                return script::run(r, block, auto);
            }
            let ctx = match enter_project("run", false) {
                Ok(c) => c,
                Err(code) => return code,
            };
            // a pinned perl that isn't installed fails before the install, as exec does
            if let Err(e) = perls::check_pin(Some(&ctx)) {
                print_error(&e);
                return ExitCode::from(1);
            }
            // the project installed first when it's out of date; exec never installs
            if let Err(code) = project_state::prepare_run(&ctx, r.frozen) {
                return code;
            }
            let mut ctx = ctx;
            ctx.prepared = true;
            // --with: the extras on top of the project's modules, in an environment of their own
            if !r.with.is_empty() {
                return script::run_layered(&ctx, r);
            }
            let perl = r.rest.first().map(|t| script::perl_for(t, false)).unwrap_or_default();
            project::run_from_main_cli(ctx, ["exec".to_string()].into_iter().chain(perl).chain(r.rest).collect())
        }
        Command::Lib { cmd } => libs::main(cmd),
        Command::Tool { cmd } => tool::main(cmd),
        Command::Perl { args } => match perls::main(&args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                if let Some(u) = e.downcast_ref::<UsageError>() {
                    return u.print();
                }
                print_error(format!("{e:#}"));
                ExitCode::from(1)
            }
        },
        // translated before the arguments are parsed (alias::translate)
        Command::Cpanm { .. } | Command::Carmel { .. } | Command::Carton { .. } | Command::Cpm { .. } => unreachable!("the front ends are aliases"),
        Command::Version => {
            print!("{}", help::command().render_version());
            ExitCode::SUCCESS
        }
        Command::Generate { args } => help::generate_main(&args),
        Command::Debug { args } => debug_main(&args),
    }
}
