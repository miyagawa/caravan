//! caravan: a fast CPAN installer and project manager ("uv for Perl").
//!
//!   caravan <subcommand> ...      the main CLI
//!   caravan cpanm / cpm / carton / carmel ...   aliases (also by argv[0]): `alias.rs` turns
//!                                            them into main-CLI command lines

// built as a library by fuzz/: `main` and what only it reaches aren't used there
#![cfg_attr(fuzzing, allow(dead_code))]

mod alias;
mod atomic;
mod audit;
mod caravan_toml;
mod clock;
mod context;
mod cooldown;
mod cpanfile;
mod cpanfile_edit;
mod dist;
mod distroprefs;
mod engine;
mod event;
#[cfg(fuzzing)]
pub mod fuzz;
mod help;
mod http;
mod index;
mod indexes;
mod info;
mod lib_info;
mod lib_install;
mod libs;
mod log;
mod make;
mod meta;
mod module_name;
mod netrc;
mod options;
mod pause;
mod pause_keys;
mod perl;
mod perls;
mod platform;
mod pmfile;
mod project;
mod project_state;
mod reference;
mod requirements;
mod resolve;
mod runner;
mod scan;
mod script;
mod settings;
mod snapshot;
mod sources;
mod static_install;
mod static_guess;
mod store;
mod sync;
mod target;
mod tool;
mod trace;
mod unpack;
mod version;

use clap::{Parser, Subcommand};
use context::Ctx;
use project::ProjectCommand;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The program name, in one place so a rename is cheap (the Cargo package/binary name).
#[cfg(not(fuzzing))]
pub const NAME: &str = env!("CARGO_BIN_NAME");
/// The fuzz crate builds this file as a library, which has no binary name
#[cfg(fuzzing)]
pub const NAME: &str = "caravan";

#[derive(Parser)]
#[command(
    name = NAME,
    version,
    about = "Install CPAN modules and manage Perl projects and perl versions",
    long_about = help::CARAVAN_LONG,
    after_long_help = help::CARAVAN_EXAMPLES
)]
struct Cli {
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

fn home_dir() -> PathBuf {
    PathBuf::from(platform::home().unwrap_or_else(|| ".".into()))
}

/// The candidate a mistyped command or option most likely meant: the nearest within two
/// edits (a swap of two neighbours is one), none when two are as near
pub(crate) fn did_you_mean<'a>(word: &str, candidates: &[&'a str]) -> Option<&'a str> {
    // optimal string alignment distance
    fn distance(a: &[char], b: &[char]) -> usize {
        let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for (i, row) in d.iter_mut().enumerate() {
            row[0] = i;
        }
        for (j, c) in d[0].iter_mut().enumerate() {
            *c = j;
        }
        for i in 1..=a.len() {
            for j in 1..=b.len() {
                let cost = usize::from(a[i - 1] != b[j - 1]);
                d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
                }
            }
        }
        d[a.len()][b.len()]
    }
    let w: Vec<char> = word.chars().collect();
    let mut scored: Vec<(usize, &str)> = candidates.iter().filter(|c| **c != word).map(|c| (distance(&w, &c.chars().collect::<Vec<_>>()), *c)).filter(|(d, c)| *d <= 2 && *d < c.chars().count()).collect();
    scored.sort();
    match scored.as_slice() {
        [(d, c), rest @ ..] if rest.first().is_none_or(|(d2, _)| d2 > d) => Some(c),
        _ => None,
    }
}

/// The main CLI's clap command, as it parses the arguments (`help::command` has the help of
/// the commands that parse their own)
fn cli_command() -> clap::Command {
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

/// A usage error of the main CLI's own argument parsers (add, remove, update, diff, perl ...),
/// said as clap says its own: the argument, the one it most likely meant, the command's usage
/// line, and exit status 2
#[derive(Debug)]
pub(crate) struct UsageError(String);

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

impl UsageError {
    /// `arg` isn't an option of the command whose help starts with the `usage` line
    /// (`Usage: caravan add [OPTIONS] MODULE...`); `known`: its options, for the tip
    pub(crate) fn unexpected(arg: &str, known: &[&str], usage: &str) -> UsageError {
        let name = arg.split('=').next().unwrap_or(arg);
        let tip = did_you_mean(name, known).map(|g| format!("  tip: a similar argument exists: '{g}'\n\n")).unwrap_or_default();
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: unexpected argument '{arg}' found\n\n{tip}{usage}\n\nFor more information, try '--help'.\n"))
    }

    /// `opt` (as its help names it: `--phase <NAME>`) was given no value
    pub(crate) fn missing_value(opt: &str) -> UsageError {
        UsageError(format!("error: a value is required for '{opt}' but none was supplied\n\nFor more information, try '--help'.\n"))
    }

    /// `value` isn't one `opt` takes (`why`: what it takes)
    pub(crate) fn invalid_value(value: &str, opt: &str, why: &str) -> UsageError {
        UsageError(format!("error: invalid value '{value}' for '{opt}': {why}\n\nFor more information, try '--help'.\n"))
    }

    /// The command whose usage line is `usage` was given none of the arguments it needs
    /// (`what`: as the usage names them, `<MODULE>...`)
    pub(crate) fn missing_required(what: &str, usage: &str) -> UsageError {
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: the following required arguments were not provided:\n  {what}\n\n{usage}\n\nFor more information, try '--help'.\n"))
    }

    /// `word` isn't one of the `commands` of the command whose help starts with `usage`
    pub(crate) fn unrecognized_subcommand(word: &str, commands: &[&str], usage: &str) -> UsageError {
        let tip = did_you_mean(word, commands).map(|g| format!("  tip: a similar subcommand exists: '{g}'\n\n")).unwrap_or_default();
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: unrecognized subcommand '{word}'\n\n{tip}{usage}\n\nFor more information, try '--help'.\n"))
    }

    /// A usage error in its own words
    pub(crate) fn message(msg: &str) -> UsageError {
        UsageError(format!("error: {msg}\n"))
    }

    /// Print it, for the status to exit with
    pub(crate) fn print(&self) -> ExitCode {
        eprint!("{}", self.0);
        ExitCode::from(2)
    }
}

/// CARAVAN_HOME, CARAVAN_CACHE_DIR and CARAVAN_LOG_DIR made absolute against the directory caravan was started in
/// (caravan and its builds change directory, and the builds get them too), and an empty one
/// taken for unset
fn absolute_home_vars() {
    let cwd = std::env::current_dir().ok();
    for k in ["CARAVAN_HOME", "CARAVAN_CACHE_DIR", "CARAVAN_LOG_DIR"] {
        let Some(v) = std::env::var_os(k) else { continue };
        let fixed = home_var_value(&v, cwd.as_deref());
        if fixed.as_deref() == Some(v.as_os_str()) {
            continue;
        }
        // SAFETY: called first in main, before any thread starts
        unsafe {
            match fixed {
                Some(f) => std::env::set_var(k, f),
                None => std::env::remove_var(k),
            }
        }
    }
}

/// What a CARAVAN_HOME-like variable set to `v` means: None for empty, else an absolute path
fn home_var_value(v: &std::ffi::OsStr, cwd: Option<&std::path::Path>) -> Option<std::ffi::OsString> {
    if v.is_empty() {
        return None;
    }
    let p = std::path::Path::new(v);
    Some(match cwd {
        Some(c) if p.is_relative() => c.join(p).into_os_string(),
        _ => v.to_os_string(),
    })
}

pub(crate) fn caravan_home() -> PathBuf {
    std::env::var_os("CARAVAN_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(format!(".{NAME}")))
}

/// CARAVAN_LOG_DIR: where the runs' logs go instead of their work directories, each run's in
/// a directory of its own
pub(crate) fn log_dir() -> Option<PathBuf> {
    std::env::var_os("CARAVAN_LOG_DIR").map(PathBuf::from)
}

pub(crate) fn cache_dir() -> PathBuf {
    std::env::var_os("CARAVAN_CACHE_DIR").map(PathBuf::from).unwrap_or_else(|| caravan_home().join("cache"))
}

/// The first line of a cpanfile caravan creates
const NEW_CPANFILE: &str = "# Dependencies: `caravan add Module` adds them, `caravan install` installs them.\n";

fn init_main(perl: Option<&str>, force: bool) -> anyhow::Result<()> {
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
fn add_main(args: Vec<String>, pp: Option<bool>) -> ExitCode {
    // `caravan add --version` is a usage error with no project too, and starts none
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--version") {
        let (args, level) = project::take_level(args);
        return project::run_at(Ctx::default(), level, project::parse_add(&Ctx::default(), &args));
    }
    // local SOURCEs are where caravan was started from; the add runs from the project's root
    let args = absolute_sources(args);
    // -q and -v first: what starting a project says follows them
    let (args, level) = project::take_level(args);
    event::set_verbosity(level);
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
    let code = in_project("add", true, |c| {
        let cmd = project::parse_add(&c, &args);
        project::run_at(with_pure_perl(c, pp), level, cmd)
    });
    drop(guard);
    if let Some(s) = started
        && code != ExitCode::SUCCESS
    {
        s.undo();
    }
    code
}

/// `caravan add`'s local sources (`Foo@./Foo-1.0.tar.gz`, `Foo@../fork`) made
/// absolute against the working directory, which they're given from: the add then runs from
/// the project's root and writes them relative to its cpanfile.
fn absolute_sources(args: Vec<String>) -> Vec<String> {
    let Ok(cwd) = std::env::current_dir() else { return args };
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--phase" {
            out.push(a);
            out.extend(it.next());
            continue;
        }
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        // Foo/Bar.pm@./x: the module as perl names its file
        let a = target::module_file(&a).into_owned();
        let (named, src) = match a.split_once('@') {
            Some((m, s)) if module_name::is_package(m) => (format!("{m}@"), s),
            _ => (String::new(), a.as_str()),
        };
        // a relative path written as one (., .., ./x, ../x)
        let relative = matches!(src, "." | "..") || src.starts_with("./") || src.starts_with("../") || (cfg!(windows) && (src.starts_with(".\\") || src.starts_with("..\\")));
        if relative && !a.starts_with('-') {
            let abs = match src {
                "." => cwd.display().to_string(),
                ".." => cwd.parent().unwrap_or(&cwd).display().to_string(),
                _ => cwd.join(src.strip_prefix("./").unwrap_or(src)).display().to_string(),
            };
            out.push(format!("{named}{abs}"));
        } else {
            out.push(a);
        }
    }
    out
}

/// `caravan diff OLD NEW`'s two snapshot files made absolute against the working directory,
/// which they're given from: the diff runs from the project's root. (One argument is a git
/// ref, and stays.)
fn absolute_diff_files(args: Vec<String>) -> Vec<String> {
    let files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
    let Ok(cwd) = std::env::current_dir() else { return args };
    args.into_iter().map(|a| if files && !a.starts_with('-') && std::path::Path::new(&a).is_relative() { cwd.join(&a).display().to_string() } else { a }).collect()
}

/// Run a main CLI command in the project (see `enter_project`)
fn in_project(cmd: &str, chdir: bool, f: impl FnOnce(Ctx) -> ExitCode) -> ExitCode {
    match enter_project(cmd, chdir) {
        Ok(ctx) => f(ctx),
        Err(code) => code,
    }
}

/// A command with no option of its own but -q, -v and --pure-perl, in the project
fn edit_project(name: &str, args: Vec<String>, parse: fn(&[String]) -> anyhow::Result<ProjectCommand>) -> ExitCode {
    if let Err(code) = refuse_test(name, &args, true) {
        return code;
    }
    let (args, pp) = take_pure_perl(args);
    let (args, level) = project::take_level(args);
    in_project(name, true, |c| project::run_at(with_pure_perl(c, pp), level, parse(&args)))
}

/// `caravan exec --help`: the command's own first argument (`caravan exec -- prog --help` runs prog)
fn is_help(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("-h" | "--help"))
}

/// `caravan run --help`, after caravan run's own options too (`caravan run -q --help`, `caravan -q run
/// --help`), up to what it runs: `caravan run prog --help` runs prog
fn run_is_help(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return true,
            "--with" => {
                it.next();
            }
            "-q" | "--quiet" | "-v" | "--verbose" | "-vv" | "--refresh" | "--script" | "--auto" | "--write" | "--dry-run" | "--frozen" | "--test" | "--no-test" => {}
            s if s.starts_with("--with=") => {}
            _ => return false,
        }
    }
    false
}

/// `--cpanfile FILE` / `--cpanfile=FILE` for the project commands that take their arguments
/// as they are (add, remove, update, diff, test-deps; exec and run before the command they
/// run), taken out before they're parsed. Nothing after `--` is looked at.
fn take_cpanfile(argv: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    let Some(cmd) = argv.get(1).cloned() else { return Ok((argv, None)) };
    let leading = matches!(cmd.as_str(), "exec" | "run");
    if !leading && !matches!(cmd.as_str(), "add" | "remove" | "rm" | "update" | "prune" | "diff" | "test-deps") {
        return Ok((argv, None));
    }
    let mut out: Vec<String> = argv[..2].to_vec();
    let mut named = None;
    let mut it = argv.into_iter().skip(2);
    while let Some(a) = it.next() {
        if a == "--cpanfile" {
            named = Some(it.next().ok_or("--cpanfile needs a file")?);
            continue;
        }
        if let Some(v) = a.strip_prefix("--cpanfile=") {
            named = Some(v.to_string());
            continue;
        }
        // exec: --cpanfile comes first; run: among its own options, before what it runs
        let run_opt = cmd == "run" && (matches!(a.as_str(), "--with" | "--refresh" | "--script" | "--auto" | "--write" | "--dry-run" | "--frozen" | "--test" | "--no-test" | "-q" | "--quiet" | "-v" | "--verbose" | "-vv") || a.starts_with("--with="));
        let done = a == "--" || (leading && !run_opt);
        let with = a == "--with" && run_opt;
        out.push(a);
        if with && let Some(v) = it.next() {
            out.push(v);
        }
        if done {
            break;
        }
    }
    out.extend(it);
    Ok((out, named))
}

/// `-q`, `-v`, `-vv`, `--quiet` and `--verbose` before the command (`caravan -q install`), moved
/// after the command's name, where the commands that take them read them (`caravan install -q`,
/// `caravan lib install -q`). Before a command that takes none they stay, and clap refuses them.
fn hoist_verbosity(argv: Vec<String>) -> Vec<String> {
    let is_level = |a: &str| matches!(a, "-q" | "--quiet" | "-v" | "--verbose" | "-vv");
    let n = argv.iter().skip(1).take_while(|a| is_level(a)).count();
    if n == 0 {
        return argv;
    }
    let cmd = &argv[1 + n..];
    let words = match cmd.first().map(String::as_str) {
        Some("install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "test-deps" | "run") => 1,
        Some("lib") if cmd.get(1).is_some_and(|c| c == "install" || c == "look") => 2,
        _ => return argv,
    };
    let mut out = vec![argv[0].clone()];
    out.extend(cmd[..words].iter().cloned());
    out.extend(argv[1..1 + n].iter().cloned());
    out.extend(cmd[words..].iter().cloned());
    out
}

/// The commands that pick versions and take `--cooldown`
fn takes_cooldown(argv: &[String]) -> bool {
    argv.get(1).is_some_and(|c| matches!(c.as_str(), "install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "list" | "info" | "lib" | "test-deps" | "audit")) && !audit_ack(argv)
}

/// `caravan audit ack`, which picks no versions: the pre-parsers leave an index or cooldown
/// option to clap, which refuses it, before `ack` or after
fn audit_ack(argv: &[String]) -> bool {
    argv.get(1).is_some_and(|c| c == "audit") && argv[2..].iter().take_while(|a| *a != "--").any(|a| a == "ack")
}

/// Whether the command may pick versions, so the cooldown in effect is checked at startup:
/// those that take `--cooldown`, and `caravan run` and `caravan tool`, which install with
/// CARAVAN_COOLDOWN or caravan.toml's. Not for --help.
fn checks_cooldown(argv: &[String]) -> bool {
    let help = argv.iter().skip(1).take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help");
    !help && (takes_cooldown(argv) || argv.get(1).is_some_and(|c| matches!(c.as_str(), "run" | "tool")))
}

/// `--cooldown 7d` / `--cooldown=7d` and `--cooldown-exempt Foo,Bar`, for the commands that
/// pick versions: taken out of the arguments before they're parsed, and set for the run.
/// Nothing after `--` is looked at.
fn take_cooldown(argv: Vec<String>) -> Result<Vec<String>, String> {
    if !takes_cooldown(&argv) {
        return Ok(argv);
    }
    let mut out = Vec::with_capacity(argv.len());
    let mut it = argv.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            out.extend(it.by_ref());
            break;
        }
        if a == "--cooldown-exempt" {
            cooldown::add_exempt(&it.next().ok_or("--cooldown-exempt needs module names (Foo,Bar)")?)?;
            continue;
        }
        if let Some(list) = a.strip_prefix("--cooldown-exempt=") {
            cooldown::add_exempt(list)?;
            continue;
        }
        let v = if a == "--cooldown" {
            Some(it.next().ok_or("--cooldown needs a duration (7d, 12h)")?)
        } else {
            a.strip_prefix("--cooldown=").map(String::from)
        };
        match v {
            Some(v) => cooldown::set(cooldown::parse(&v)?),
            None => out.push(a),
        }
    }
    Ok(out)
}

/// The main CLI commands that look modules up or download them, and take `-i` / `--index`
/// and `--default-index`: not `exec` and `run`, whose arguments are the command's
fn takes_indexes(argv: &[String]) -> bool {
    match argv.get(1).map(String::as_str) {
        Some("audit") => !audit_ack(argv),
        Some("install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "list" | "info" | "test-deps" | "package" | "diff") => true,
        Some("lib" | "tool") => argv.get(2).is_some_and(|c| matches!(c.as_str(), "install" | "upgrade" | "look" | "info")),
        _ => false,
    }
}

/// `-i URL` / `--index URL` (repeatable) and `--default-index URL`, for the commands that
/// take them (`takes_indexes`): taken out of the arguments before they're parsed, and set for
/// the run (`indexes::set_cli`). Nothing after `--` is looked at.
fn take_indexes(argv: Vec<String>) -> Result<Vec<String>, String> {
    if !takes_indexes(&argv) {
        return Ok(argv);
    }
    let (mut list, mut default) = (vec![], None);
    // `caravan lib install`, for the messages
    let words = if argv.get(1).is_some_and(|c| c == "lib" || c == "tool") || argv.get(1).is_some_and(|c| c == "audit") && argv.get(2).is_some_and(|c| c == "fix") { 2 } else { 1 };
    let argv_cmd = std::iter::once("caravan").chain(argv.iter().skip(1).take(words).map(String::as_str)).collect::<Vec<_>>().join(" ");
    let mut out = Vec::with_capacity(argv.len());
    let mut it = argv.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            out.extend(it.by_ref());
            break;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") || n == "-i" => (n.to_string(), Some(v.to_string())),
            // `-iURL`, as clap takes a short option's value
            _ if a.len() > 2 && a.starts_with("-i") => ("-i".to_string(), Some(a[2..].to_string())),
            _ => (a.clone(), None),
        };
        let mut value = |what: &str| -> Result<String, String> {
            let v = match &inline {
                Some(v) => Some(v.clone()),
                // `-i --frozen`: the next option isn't taken for the index
                None => match it.next() {
                    // the option's name only: an inline value may hold a login
                    Some(v) if v.starts_with('-') => {
                        let opt = v.split('=').next().unwrap_or(&v);
                        return Err(format!("{what} needs an index URL (or a directory), not the option {opt}; a directory whose name starts with - goes as {what}=DIR"));
                    }
                    v => v,
                },
            };
            v.filter(|v| !v.is_empty()).ok_or(format!("{what} needs an index URL (or a directory)"))
        };
        match name.as_str() {
            // not options of the main CLI: the error names the index options to use instead
            "--mirror" | "--mirror-only" => {
                let cmd = argv_cmd.clone();
                return Err(format!("{cmd} {name} is gone: -i URL (--index) asks an index before public CPAN, and --default-index URL replaces public CPAN with it"));
            }
            "-i" | "--index" => list.push(value(&name)?),
            "--default-index" => {
                let v = value("--default-index")?;
                if let Some(first) = default.replace(v.clone()) {
                    return Err(log::redact_uri(&format!("--default-index is given twice ({first}, {v}): one index replaces public CPAN; add the others with --index")));
                }
            }
            _ => out.push(a),
        }
    }
    indexes::set_cli(list, default);
    Ok(out)
}

/// Why a main CLI project command doesn't take the test options it used to: project
/// installs don't run dependencies' tests
pub(crate) fn no_install_tests(cmd: &str) -> String {
    format!("caravan {cmd} doesn't run dependencies' tests: caravan test-deps runs their suites (caravan lib install -t tests outside a project)")
}

/// `--no-test` in the arguments of `caravan add`, `update` or `remove`, and `--test` in the
/// last two's (`caravan add --test` names the cpanfile's test section): refused, since a
/// project install runs no dependency tests. Nothing after `--` is looked at.
fn refuse_test(cmd: &str, args: &[String], test_too: bool) -> Result<(), ExitCode> {
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--no-test" || (test_too && a == "--test")) {
        print_error(no_install_tests(cmd));
        return Err(ExitCode::from(2));
    }
    Ok(())
}

/// A main CLI command that installs, with its --pure-perl / --no-pure-perl (`Ctx::pure_perl`)
fn with_pure_perl(mut ctx: Ctx, pure_perl: Option<bool>) -> Ctx {
    ctx.opts.pure_perl = pure_perl;
    ctx
}

/// `--pure-perl` / `--no-pure-perl` for `caravan add`, `update` and `remove`, taken out of the
/// arguments, so they're never read as module names: the last one given (None: neither). Nothing after `--` is
/// looked at.
fn take_pure_perl(args: Vec<String>) -> (Vec<String>, Option<bool>) {
    let mut on = None;
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                out.push(a);
                out.extend(it.by_ref());
            }
            "--pure-perl" => on = Some(true),
            "--no-pure-perl" => on = Some(false),
            _ => out.push(a),
        }
    }
    (out, on)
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

/// `caravan add --test --help`: -h or --help anywhere before `--`
fn wants_help(args: &[String]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help")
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
    project::run_at(ctx, event::Verbosity::from_flags(a.quiet, a.verbose), Ok(ProjectCommand::Install { frozen: a.frozen }))
}

/// The project this directory is in, by its parents alone, whatever --cpanfile names
fn parent_project() -> Option<PathBuf> {
    nearest_cpanfile(false)
}

/// The project the main CLI acts on: the nearest directory with a cpanfile, from
/// here up. `--cpanfile FILE` names the cpanfile instead: its directory is the root.
pub(crate) fn find_project() -> Option<PathBuf> {
    if let Some(p) = project_state::named() {
        return p.is_file().then(|| p.parent().map(PathBuf::from)).flatten();
    }
    nearest_cpanfile(true)
}

/// The nearest directory with a cpanfile, from the current directory (with `here`) or its
/// parent up, stopping at a git checkout's root. A cpanfile in $HOME counts only when run in
/// $HOME itself (a stray one there shouldn't capture every directory below it).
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

/// A fatal error of the main CLI, as printed: one `error: ` before its first line.
/// A prefix the message already has (`error: `, or the `! ` of a warning) is replaced, and
/// its other lines lose their `! `; it ends with one newline unless it ends with more
pub(crate) fn error_text(msg: &str) -> String {
    // a usage line is printed as it is
    if msg.starts_with("Usage: ") {
        return if msg.ends_with('\n') { msg.to_string() } else { format!("{msg}\n") };
    }
    let mut out = String::new();
    for (i, line) in msg.split('\n').enumerate() {
        if i == 0 {
            let mut l = line;
            while let Some(r) = l.strip_prefix("error: ").or_else(|| l.strip_prefix("! ")) {
                l = r;
            }
            out.push_str("error: ");
            out.push_str(&error_style(l));
        } else if let Some(l) = line.strip_prefix("error: ") {
            out.push_str("\nerror: ");
            out.push_str(&error_style(l));
        } else {
            out.push('\n');
            out.push_str(line.strip_prefix("! ").unwrap_or(line));
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// An `error: ` line in the main CLI's style, as clap and cargo write theirs: lower case after
/// `error: `. Many messages are shared with the front ends, which keep their tools' wording
/// (Carmel's "Can't find a module named ..."), so the main CLI lower-cases them as it prints
/// them: only those starting with one of caravan's own message openings, which no interpolated
/// value can look like (an apostrophe, or more than one word: a module may be named `Run` or
/// `No`). They're written without a trailing full stop: one here
/// could belong to a path or perl's own message.
fn error_style(line: &str) -> String {
    const OPENINGS: &[&str] = &[
        "Can't ", "Couldn't ", "There's ", "Cannot fetch ", "Could not parse ", "The cpanfile ", "The update for ", "No advisory data ", "No upgraded dist ", "No test suite ", "No cached copy ",
        "Installed version for ", "Requested version for ", "Found conflicting requirement ", "Failed to unpack ", "This needs perl ", "Installing the ",
    ];
    if OPENINGS.iter().any(|o| line.starts_with(o)) {
        let mut c = line.chars();
        return c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default();
    }
    line.to_string()
}

/// Print a fatal error of the main CLI ([`error_text`]) on stderr
pub(crate) fn print_error(msg: impl std::fmt::Display) {
    eprint!("{}", error_text(&msg.to_string()));
}

fn main() -> ExitCode {
    platform::init();
    // not a command of caravan's: the way the tests run a Makefile with the make that
    // Caravan's build steps use, by make's own command line
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "make") {
        if std::env::var_os("CARAVAN_MAKE_TESTING").is_none() {
            print_error("caravan make is for testing the make that Caravan's build steps use, and runs only with CARAVAN_MAKE_TESTING=1");
            return ExitCode::from(2);
        }
        return ExitCode::from(make::main(args.map(|a| a.to_string_lossy().into_owned()).collect()) as u8);
    }
    absolute_home_vars();
    trace::start();
    let code = platform::with_main_stack(real_main);
    trace::report();
    code
}

/// Set when an argument wasn't UTF-8, and `args_from_os` stood in for its other bytes
static ARGS_ESCAPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A byte 0x80..=0xFF that isn't part of a UTF-8 sequence is this private-use character plus
/// the byte, in the arguments caravan works on
const RAW_BYTE_BASE: u32 = 0xF700;

/// The command line as strings. When an argument isn't UTF-8 (a file name in Latin-1), it
/// keeps its valid parts and each other byte becomes a private-use character, which
/// `arg_to_os` turns back, so the command `caravan run` and `caravan exec` start gets the bytes
/// caravan was given. A character of that range that's really in an argument is then written
/// after `RAW_BYTE_BASE` itself, which stands for no byte, so it comes back as it was.
fn args_from_os(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<String> {
    let args: Vec<std::ffi::OsString> = args.collect();
    if args.iter().all(|a| a.to_str().is_some()) {
        return args.into_iter().filter_map(|a| a.into_string().ok()).collect();
    }
    ARGS_ESCAPED.store(true, std::sync::atomic::Ordering::Relaxed);
    args.iter().map(|a| escape_arg(platform::os_bytes(a))).collect()
}

fn escape_arg(bytes: &[u8]) -> String {
    let mut s = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if (RAW_BYTE_BASE..=RAW_BYTE_BASE + 0xFF).contains(&(c as u32)) {
                s.extend(char::from_u32(RAW_BYTE_BASE));
            }
            s.push(c);
        }
        s.extend(chunk.invalid().iter().filter_map(|&b| char::from_u32(RAW_BYTE_BASE + u32::from(b))));
    }
    s
}

/// An argument for a command caravan starts, with the bytes `args_from_os` stood in for
pub(crate) fn arg_to_os(arg: &str) -> std::ffi::OsString {
    if !ARGS_ESCAPED.load(std::sync::atomic::Ordering::Relaxed) {
        return arg.into();
    }
    unescape_arg(arg)
}

fn unescape_arg(arg: &str) -> std::ffi::OsString {
    let mut bytes = Vec::with_capacity(arg.len());
    let mut chars = arg.chars();
    while let Some(c) = chars.next() {
        // the next character is itself
        let (c, literal) = if c as u32 == RAW_BYTE_BASE { (chars.next().unwrap_or(c), true) } else { (c, false) };
        match u8::try_from((c as u32).wrapping_sub(RAW_BYTE_BASE)) {
            Ok(b) if b >= 0x80 && !literal => bytes.push(b),
            _ => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    platform::os_from_bytes(bytes)
}

// Unix only: an argument there is any bytes; on Windows one that isn't Unicode is rare
// (an unpaired surrogate) and comes back as U+FFFD
#[cfg(all(test, unix))]
mod arg_bytes_tests {

    /// bytes that aren't UTF-8 come back as they were, next to characters of the range
    /// that stands in for them
    #[test]
    fn arguments_round_trip() {
        for bytes in [&b"caf\xe9"[..], "\u{f7e9}".as_bytes(), b"\xe9\xef\x9f\xa9\xff", "\u{f700}\u{f780}x\u{f7ff}".as_bytes(), b"\xef\x9c\x80\x80", b"plain", b""] {
            let escaped = super::escape_arg(bytes);
            assert_eq!(crate::platform::os_bytes(&super::unescape_arg(&escaped)), bytes, "{bytes:?} as {escaped:?}");
        }
    }
}

fn real_main() -> ExitCode {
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
            project::run(c, ProjectCommand::Package)
        }),
        Command::List { outdated, dev, .. } => in_project("list", true, |c| project::run(c, if outdated { ProjectCommand::ListOutdated { dev } } else { ProjectCommand::List })),
        Command::Audit { test, no_test, .. } | Command::Audit { cmd: Some(AuditCommand::Fix { test, no_test, .. }), .. } if test || no_test => {
            print_error(no_install_tests("audit fix"));
            ExitCode::from(2)
        }
        Command::Audit { cmd: Some(AuditCommand::Ack { id, reason, until, offline, .. }), .. } => in_project("audit ack", true, |c| project::run(c, ProjectCommand::AuditAck { id, reason, until, offline })),
        Command::Audit { cmd: Some(AuditCommand::Fix { force, .. }), .. } => in_project("audit fix", true, |c| project::run(c, ProjectCommand::AuditFix { force })),
        Command::Audit { fix: true, force, .. } => in_project("audit", true, |c| project::run(c, ProjectCommand::AuditFix { force })),
        Command::Audit { json, short, offline, .. } => in_project("audit", true, |c| project::run(c, ProjectCommand::Audit { json, short, offline })),
        Command::TestDeps { args } if wants_help(&args) => help::print_for(&["test-deps"], &args),
        Command::Diff { args } if wants_help(&args) => help::print_for(&["diff"], &args),
        Command::TestDeps { args } => in_project("test-deps", true, |c| {
            let (args, level) = project::take_level(args);
            let cmd = project::TestDepsArgs::parse(&c, &args).map(ProjectCommand::TestDeps);
            project::run_at(c, level, cmd)
        }),
        Command::Diff { args } => {
            let two_files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
            let args = absolute_diff_files(args);
            let run = |c| project::run_at(c, event::Verbosity::Normal, project::DiffArgs::parse(&args).map(ProjectCommand::Diff));
            // two snapshot files need no project
            if two_files && find_project().is_none() {
                return run(Ctx::default());
            }
            in_project("diff", true, run)
        }
        Command::Tree { module, invert, .. } => in_project("tree", true, |c| project::run(c, ProjectCommand::Tree { module, invert })),
        Command::Info { module, all, outdated, dev, path, json, .. } => {
            perls::READ_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
            in_project("info", true, |c| project::run(c, ProjectCommand::Info(project::InfoArgs { module, all, outdated, dev, path, json })))
        }
        Command::Look { module, .. } => in_project("look", true, |c| project::run(c, ProjectCommand::Look { module })),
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
        Command::Remove { args } => edit_project("remove", args, project::parse_remove),
        Command::Update { args } => edit_project("update", args, project::parse_update),
        Command::Prune { args } => edit_project("prune", args, project::parse_prune),
        Command::Exec { args } if is_help(&args) => help::print_for(&["exec"], &args),
        Command::Run { args } if run_is_help(&args) => help::print_for(&["run"], &args),
        Command::Exec { args } if args.iter().all(|a| a == "--") => {
            print_error("caravan exec needs a command: caravan exec -- COMMAND [ARGS...]");
            ExitCode::from(2)
        }
        Command::Exec { args } => in_project("exec", false, |c| project::run(c, ProjectCommand::Exec { argv: args.into_iter().skip_while(|a| a == "--").collect() })),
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
            project::run(ctx, ProjectCommand::Exec { argv: perl.into_iter().chain(r.rest).collect() })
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

fn debug_main(args: &[String]) -> ExitCode {
    match args.first().map(|s| s.as_str()) {
        // caravan debug cpanfile FILE: evaluate and dump as JSON
        Some("cpanfile") => {
            let Some(file) = args.get(1) else { return ExitCode::from(2) };
            let perl = perl::Perl::find(None).ok();
            let res = cpanfile::CpanFile::load(std::path::Path::new(file), perl.as_ref().map(|p| p.path.as_path()));
            match res {
                Ok(cf) => {
                    let mut prereqs = serde_json::Map::new();
                    for ((phase, rel), mods) in &cf.prereqs.map {
                        let e = prereqs.entry(phase.clone()).or_insert_with(|| serde_json::json!({}));
                        e[rel.as_str()] = serde_json::to_value(mods).unwrap();
                    }
                    let feats: Vec<_> = cf.features.iter().map(|f| f.name.clone()).collect();
                    println!("{}", serde_json::json!({"prereqs": prereqs, "features": feats, "mirrors": cf.mirrors}));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("find-build") => {
            let module = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let req = args.get(2).map(|s| s.as_str()).unwrap_or("0");
            if let Some(p) = project::find_build(module, req) {
                println!("{}", p.display());
            }
            ExitCode::SUCCESS
        }
        // caravan debug provides DIR...: the provides caravan records for a built dist dir, from
        // META or (with none) Parse::PMFile, as JSON per line; perl from $PATH
        Some("provides") => {
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                let meta = meta::Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
                let p = if meta.provides.is_empty() {
                    pmfile::extract_packages(dir, &meta, std::path::Path::new("perl"))
                } else {
                    meta.provides.iter().map(|(k, (f, v))| (k.clone(), pmfile::Provided { file: f.clone(), version: v.clone() })).collect()
                };
                let o: serde_json::Map<String, serde_json::Value> = p.into_iter().map(|(k, p)| (k, serde_json::json!({"file": p.file, "version": p.version}))).collect();
                println!("{}\t{}", d, serde_json::Value::Object(o));
            }
            ExitCode::SUCCESS
        }
        // caravan debug static-version: "FILE<TAB>PACKAGE" lines on stdin, each printed back with
        // how caravan reads that package's $VERSION without perl: the version, "undef" (none set),
        // or "DYNAMIC" (asks Module::Metadata). For tests/static-version-diff.
        Some("static-version") => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let Some((f, pkg)) = line.split_once('\t') else { continue };
                let r = match pmfile::static_version(std::path::Path::new(f), pkg) {
                    pmfile::StaticVersion::Found(Some(v)) => v,
                    pmfile::StaticVersion::Found(None) => "undef".into(),
                    pmfile::StaticVersion::Dynamic => "DYNAMIC".into(),
                };
                println!("{line}\t{r}");
            }
            ExitCode::SUCCESS
        }
        // caravan debug distname: PAUSE paths on stdin, each printed back with cpanid, filename,
        // distvname, dist and version, tab-separated, as CPAN::DistnameInfo would give them
        // ("" for undef). For tests/distname-diff.
        Some("distname") => {
            use std::io::BufRead;
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let i = dist::DistnameInfo::new(&line);
                println!("{line}\t{}\t{}\t{}\t{}\t{}", i.cpanid, i.filename, i.distvname, i.dist, i.version);
            }
            ExitCode::SUCCESS
        }
        // caravan debug meta FILE...: each META/MYMETA file as caravan reads it, one JSON line (the
        // shape tests/meta-diff/run compares with CPAN::Meta->load_file)
        Some("meta") => {
            fn pj(p: &meta::Prereqs) -> serde_json::Value {
                let mut o = serde_json::Map::new();
                for ((phase, rel), mods) in &p.map {
                    let e = o.entry(phase.clone()).or_insert_with(|| serde_json::json!({}));
                    e[rel.as_str()] = serde_json::to_value(mods).unwrap_or_default();
                }
                serde_json::Value::Object(o)
            }
            for f in &args[1..] {
                match meta::Meta::load(std::path::Path::new(f)) {
                    Ok(m) => {
                        let feats: serde_json::Map<String, serde_json::Value> =
                            m.features.iter().map(|x| (x.name.clone(), serde_json::json!({"description": x.description, "prereqs": pj(&x.prereqs)}))).collect();
                        println!("{f}\t{}", serde_json::json!({"name": m.name, "version": m.version, "dynamic_config": m.dynamic_config, "prereqs": pj(&m.prereqs), "features": feats}));
                    }
                    Err(e) => println!("{f}\t{}", serde_json::json!({"error": e.to_string()})),
                }
            }
            ExitCode::SUCCESS
        }
        // caravan debug clean-req: each stdin line (a META prereq version) as CPAN::Meta's
        // Converter cleans it, for comparing with CPAN::Meta::Requirements
        Some("clean-req") => {
            for l in std::io::stdin().lines().map_while(Result::ok) {
                let mut p = meta::Prereqs::default();
                p.add_version_map("runtime", "requires", &serde_json::json!({"M": l}));
                println!("{}\t{}", l, p.get("runtime", "requires").and_then(|m| m.get("M")).cloned().unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        // caravan debug yaml FILE...: each YAML file as caravan reads it (META.yml), as one JSON
        // line, or "ERR: ..."; for comparing with CPAN::Meta::YAML
        Some("yaml") => {
            for f in &args[1..] {
                let text = std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
                match meta::yaml_to_json(&text) {
                    Ok(v) => println!("{f}\t{v}"),
                    Err(e) => println!("{f}\tERR: {e}"),
                }
            }
            ExitCode::SUCCESS
        }
        // caravan debug audit-match FILE: each release version of each dist in a CPANSA release
        // file, with the advisories caravan finds for it (tests/audit-diff)
        Some("audit-match") => match args.get(1).map(|f| audit::debug_match(&std::path::PathBuf::from(f))) {
            Some(Ok(())) => ExitCode::SUCCESS,
            Some(Err(e)) => {
                eprintln!("{e:#}");
                ExitCode::from(1)
            }
            None => {
                eprintln!("Usage: caravan debug audit-match FILE");
                ExitCode::from(2)
            }
        },
        // caravan debug static-build DIR...: build blib in each dist dir as a static install
        // does, man pages included, with the perl on $PATH (tests/static-build-diff)
        Some("static-build") => {
            let Ok(perl) = perl::Perl::detect_cached(std::path::Path::new("perl")) else { return ExitCode::from(1) };
            let startperl = perl.cfg("startperl").to_string();
            let mut ok = true;
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                let meta = meta::Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
                let r = static_install::build(dir, &meta, &perl.path, &startperl)
                    .and_then(|_| static_install::manify(dir, &perl.path, perl.cfg("man1ext"), perl.cfg("man3ext")));
                if let Err(e) = r {
                    eprintln!("{d}: {e}");
                    ok = false;
                }
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        // caravan debug static-guess-build DIR...: build blib and MYMETA.json in each dist
        // dir as CARAVAN_STATIC_GUESS=1 would, with the perl on $PATH (tests/static-guess-diff)
        Some("static-guess-build") => {
            let Ok(perl) = perl::Perl::detect_cached(std::path::Path::new("perl")) else { return ExitCode::from(1) };
            let mut ok = true;
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                let meta = meta::Meta::load_first(dir, &["META.json", "META.yml"]).map(|(_, m)| m).unwrap_or_default();
                let r = match static_guess::guess(dir, &meta) {
                    Err(e) => Err(std::io::Error::other(format!("no guess: {e}"))),
                    Ok(static_guess::Guess::Mbt) => {
                        static_guess::write_mymeta_mbt(dir);
                        static_install::build(dir, &meta, &perl.path, perl.cfg("startperl")).and_then(|_| static_guess::mbt_modes(dir))
                    }
                    Ok(static_guess::Guess::MakeMaker(plan)) => {
                        static_guess::write_mymeta_mm(dir, &plan);
                        let fixin = static_guess::Fixin { startperl: perl.cfg("startperl"), sharpbang: perl.cfg("sharpbang"), perlpath: perl.cfg("perlpath") };
                        let mut real = |files: &[std::path::PathBuf]| -> std::io::Result<()> {
                            let st = std::process::Command::new(&perl.path).args(["-MExtUtils::MY", "-e", "MY->fixin(@ARGV)"]).args(files).current_dir(dir).status()?;
                            if st.success() { Ok(()) } else { Err(std::io::Error::other("fixin failed")) }
                        };
                        static_guess::build_mm(dir, &plan, &fixin, &mut real)
                    }
                };
                if let Err(e) = r {
                    eprintln!("{d}: {e}");
                    ok = false;
                }
            }
            if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        Some("static") => {
            for d in &args[1..] {
                let dir = std::path::Path::new(d);
                if static_guess::enabled() {
                    println!("{}\t{}\t{}", d, static_install::explain(dir), static_guess::explain(dir));
                } else {
                    println!("{}\t{}", d, static_install::explain(dir));
                }
            }
            ExitCode::SUCCESS
        }
        // caravan debug version [--accepts]: for tests/version-diff. Reads lines on stdin and
        // prints each with how caravan reads it: a version's components ("1.2.3", trailing
        // zeros dropped) or "INVALID"; with --accepts, "REQ<TAB>VERSION" lines get 1, 0 or
        // "ERR" (a requirement caravan can't parse)
        Some("version") => {
            use std::io::BufRead;
            let accepts = args.iter().any(|a| a == "--accepts");
            if args.iter().any(|a| a == "--strings") {
                // lines: str REQ | add REQ... | tryadd REQ... | merge REQ...: the requirement
                // string for module M afterwards (tests/version-diff/strings)
                let mut out = String::new();
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let f: Vec<&str> = line.split('\t').collect();
                    let res = match f[0] {
                        "str" => requirements::Requirement::parse(f.get(1).copied().unwrap_or("")).map(|r| r.as_string()).unwrap_or_else(|_| "ERR".into()),
                        "add" | "tryadd" => {
                            let mut r = requirements::Requirements::default();
                            let mut e = "";
                            for x in &f[1..] {
                                if r.try_add("M", x).is_err() {
                                    e = "ERR:";
                                }
                            }
                            format!("{}{}", if f[0] == "tryadd" { e } else { "" }, r.get("M").unwrap_or(""))
                        }
                        "merge" => {
                            let mut a = requirements::Requirement::default();
                            let mut err = false;
                            for x in &f[1..] {
                                match requirements::Requirement::parse(x) {
                                    Ok(b) => err |= a.try_merge(&b).is_err(),
                                    Err(_) => err = true,
                                }
                            }
                            if err { "ERR".into() } else { a.as_string() }
                        }
                        _ => continue,
                    };
                    out.push_str(&format!("{line}\t=>\t{res}\n"));
                }
                print!("{out}");
                return ExitCode::SUCCESS;
            }
            let mut out = String::new();
            for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                let res = if accepts {
                    let Some((req, v)) = line.split_once('\t') else { continue };
                    match requirements::Requirement::parse(req) {
                        Ok(r) => if r.accepts_str(v) { "1" } else { "0" }.to_string(),
                        Err(_) => "ERR".into(),
                    }
                } else {
                    match version::Version::parse(&line) {
                        Some(v) => {
                            let mut p = v.parts().to_vec();
                            while p.len() > 1 && p.last() == Some(&0) {
                                p.pop();
                            }
                            p.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(".")
                        }
                        None => "INVALID".into(),
                    }
                };
                out.push_str(&format!("{line}\t{res}\n"));
            }
            print!("{out}");
            ExitCode::SUCCESS
        }
        // caravan debug snapshot FILE: parse and re-emit (round-trip check)
        Some("snapshot") => {
            let Some(file) = args.get(1) else { return ExitCode::from(2) };
            match snapshot::Snapshot::load(std::path::Path::new(file)) {
                Ok(s) => {
                    print!("{}", s.emit());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        _ => {
            eprintln!("{NAME}: unknown debug hook");
            ExitCode::from(1)
        }
    }
}




/// `caravan run X`: X goes to the project's perl when it's a perl switch (-e, -MFoo), a .pl or
/// .t file, or a file starting with a perl #! (which may name another perl); otherwise it's a
/// command, as with exec
fn runs_with_perl(arg: &str) -> bool {
    if arg.starts_with('-') {
        return true;
    }
    let path = std::path::Path::new(arg);
    if !path.is_file() {
        return false;
    }
    if matches!(path.extension().and_then(|e| e.to_str()), Some("pl" | "t")) {
        return true;
    }
    let mut head = [0u8; 128];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    let first = String::from_utf8_lossy(&head[..n]);
    first.starts_with("#!") && first.lines().next().is_some_and(|l| l.contains("perl"))
}

#[cfg(test)]
mod tests {
    use super::take_cpanfile;

    #[test]
    fn error_text_one_prefix() {
        use super::error_text;
        assert_eq!(error_text("no cpanfile"), "error: no cpanfile\n");
        assert_eq!(error_text("error: no cpanfile\n"), "error: no cpanfile\n");
        assert_eq!(error_text("error: error: doubled"), "error: doubled\n");
        assert_eq!(error_text("! a warning's prefix"), "error: a warning's prefix\n");
        assert_eq!(error_text("! Can't write to x.\n! Install elsewhere:\n!   caravan lib install -l ~/perl5 M"), "error: can't write to x.\nInstall elsewhere:\n  caravan lib install -l ~/perl5 M\n");
        assert_eq!(error_text("needs a project.\n\n  caravan init\n"), "error: needs a project.\n\n  caravan init\n");
        // lower case after `error: `, for caravan's own openings only: never a name
        assert_eq!(error_text("Can't find a module named 'Foo' in the cpanfile dependencies\n"), "error: can't find a module named 'Foo' in the cpanfile dependencies\n");
        assert_eq!(error_text("The cpanfile has no feature 'x'"), "error: the cpanfile has no feature 'x'\n");
        assert_eq!(error_text("Run is given more than once: give one requirement for it"), "error: Run is given more than once: give one requirement for it\n");
        assert_eq!(error_text("No isn't on CPAN"), "error: No isn't on CPAN\n");
        assert_eq!(error_text("No::Such isn't on CPAN"), "error: No::Such isn't on CPAN\n");
        // a full stop that may be a value's is kept
        assert_eq!(error_text("cpanfile: syntax error at cpanfile line 3."), "error: cpanfile: syntax error at cpanfile line 3.\n");
        assert_eq!(error_text("error: A failed\nerror: Can't B\n"), "error: A failed\nerror: can't B\n");
        assert_eq!(error_text("error: A failed\nerror: B failed\n"), "error: A failed\nerror: B failed\n");
        assert_eq!(error_text("Usage: caravan remove MODULE...\n"), "Usage: caravan remove MODULE...\n");
    }

    #[test]
    fn home_vars_absolute_and_empty_unset() {
        use std::ffi::OsStr;
        let cwd = std::path::Path::new("/start");
        assert_eq!(super::home_var_value(OsStr::new(""), Some(cwd)), None);
        assert_eq!(super::home_var_value(OsStr::new("relhome"), Some(cwd)).unwrap(), cwd.join("relhome"));
        assert_eq!(super::home_var_value(OsStr::new("./a/../b"), Some(cwd)).unwrap(), cwd.join("./a/../b"));
        assert_eq!(super::home_var_value(OsStr::new("/abs/home"), Some(cwd)).unwrap(), "/abs/home");
        #[cfg(unix)]
        assert_eq!(super::home_var_value(OsStr::new("./a/../b"), Some(cwd)).unwrap(), "/start/./a/../b");
    }

    #[test]
    fn verbosity_before_the_command() {
        let h = |args: &[&str]| super::hoist_verbosity(std::iter::once("caravan").chain(args.iter().copied()).map(String::from).collect())[1..].join(" ");
        assert_eq!(h(&["-q", "install"]), "install -q");
        assert_eq!(h(&["-v", "-v", "add", "Plack"]), "add -v -v Plack");
        assert_eq!(h(&["-vv", "lib", "install", "-l", "x", "Foo"]), "lib install -vv -l x Foo");
        assert_eq!(h(&["--quiet", "run", "app.pl", "-q"]), "run --quiet app.pl -q");
        // a command that takes none: left for clap to refuse
        assert_eq!(h(&["-q", "exec", "perl"]), "-q exec perl");
        assert_eq!(h(&["-q", "lib", "list"]), "-q lib list");
        assert_eq!(h(&["install", "-q"]), "install -q");
    }

    #[test]
    fn run_help_after_its_options() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(super::run_is_help(&v(&["--help"])));
        assert!(super::run_is_help(&v(&["-q", "--help"])));
        assert!(super::run_is_help(&v(&["--with", "Foo", "-h"])));
        assert!(!super::run_is_help(&v(&["prog", "--help"])));
        assert!(!super::run_is_help(&v(&["--", "--help"])));
    }

    #[test]
    fn did_you_mean_picks_the_one_nearest() {
        use super::did_you_mean;
        let opts = ["--test", "--develop", "--dev", "--build", "--configure", "--phase"];
        assert_eq!(did_you_mean("--tset", &opts), Some("--test"));
        assert_eq!(did_you_mean("--devlop", &opts), Some("--develop"));
        assert_eq!(did_you_mean("--phse", &opts), Some("--phase"));
        assert_eq!(did_you_mean("--frobnicate", &opts), None);
        let cmds = ["list", "ls", "install", "find", "which", "pin", "uninstall", "remove", "help"];
        assert_eq!(did_you_mean("lsit", &cmds), Some("list"));
        assert_eq!(did_you_mean("instal", &cmds), Some("install"));
        assert_eq!(did_you_mean("pni", &cmds), Some("pin"));
        // as near to two: no guess
        assert_eq!(did_you_mean("ab", &["ax", "ay"]), None);
        // a one-letter word isn't anything's typo
        assert_eq!(did_you_mean("x", &["ls"]), None);
    }

    fn take(args: &[&str]) -> (Vec<String>, Option<String>) {
        take_cpanfile(std::iter::once("caravan").chain(args.iter().copied()).map(String::from).collect()).unwrap()
    }

    #[test]
    fn test_options_refused() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(super::refuse_test("update", &v(&["--no-test", "Plack"]), true).is_err());
        assert!(super::refuse_test("update", &v(&["Plack", "--test"]), true).is_err());
        assert!(super::refuse_test("update", &v(&["Plack"]), true).is_ok());
        // caravan add's --test is the test phase
        assert!(super::refuse_test("add", &v(&["--test", "Test::Fatal"]), false).is_ok());
        assert!(super::refuse_test("add", &v(&["--test", "--no-test", "Test::Fatal"]), false).is_err());
        // after --, they're not caravan's
        assert!(super::refuse_test("remove", &v(&["--", "--no-test"]), true).is_ok());
        // caravan run's, among its own options, leave --cpanfile after them to caravan
        assert_eq!(take(&["run", "--no-test", "--cpanfile", "c.dev", "x.pl"]).1, Some("c.dev".into()));
    }

    #[test]
    fn pure_perl_options_taken_out() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::take_pure_perl(v(&["--pure-perl", "Plack"])), (v(&["Plack"]), Some(true)));
        assert_eq!(super::take_pure_perl(v(&["--pure-perl", "--no-pure-perl"])), (v(&[]), Some(false)));
        assert_eq!(super::take_pure_perl(v(&["Plack"])), (v(&["Plack"]), None));
        assert_eq!(super::take_pure_perl(v(&["--", "--pure-perl"])), (v(&["--", "--pure-perl"]), None));
    }

    #[test]
    fn cpanfile_taken_out() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(take(&["add", "Foo", "--cpanfile", "c.dev"]), (v(&["caravan", "add", "Foo"]), Some("c.dev".into())));
        assert_eq!(take(&["update", "--cpanfile=c.dev"]), (v(&["caravan", "update"]), Some("c.dev".into())));
        // after --, and after exec's command, it's the command's
        assert_eq!(take(&["diff", "--", "--cpanfile", "x"]), (v(&["caravan", "diff", "--", "--cpanfile", "x"]), None));
        assert_eq!(take(&["exec", "--cpanfile", "c.dev", "perl", "--cpanfile", "x"]), (v(&["caravan", "exec", "perl", "--cpanfile", "x"]), Some("c.dev".into())));
        assert_eq!(take(&["exec", "prove", "--cpanfile", "x"]).1, None);
        // run: among its own options, not after the script or perl's switches
        assert_eq!(take(&["run", "--with", "Foo", "--cpanfile", "c.dev", "x.pl"]), (v(&["caravan", "run", "--with", "Foo", "x.pl"]), Some("c.dev".into())));
        assert_eq!(take(&["run", "-e", "1", "--cpanfile", "x"]).1, None);
        // the commands clap parses keep it
        assert_eq!(take(&["install", "--cpanfile", "c.dev"]).1, None);
        assert!(take_cpanfile(vec!["caravan".into(), "add".into(), "--cpanfile".into()]).is_err());
    }
}
