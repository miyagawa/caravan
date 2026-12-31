//! The main CLI's clap commands and their options.

use crate::{help, libs, tool, NAME};
use clap::{Parser, Subcommand};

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
    pub(super) command: Command,
}

#[derive(Subcommand)]
pub(super) enum Command {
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
    pub(super) targets: Vec<String>,
    /// Replace local/ with a local::lib copy of the project modules
    #[arg(long)]
    pub(super) local: bool,
    /// Not taken: a project's copy goes into local/ (--local)
    #[arg(short = 'L', long = "local-lib", alias = "rollout", value_name = "DIR", hide = true)]
    pub(super) local_lib: Option<String>,
    /// Require the snapshot and leave it unchanged
    #[arg(long, alias = "deployment")]
    pub(super) frozen: bool,
    /// Use vendor/cache for CPAN archives
    #[arg(long)]
    pub(super) cached: bool,
    #[arg(short = 'g', long = "global", hide = true)]
    pub(super) global: bool,
    /// Not taken: caravan install doesn't run dependencies' tests (caravan test-deps does)
    #[arg(long = "test", short = 't', hide = true)]
    pub(super) test: bool,
    #[arg(long, hide = true)]
    pub(super) no_test: bool,
    /// Build this many distributions at once (default is CPU count)
    #[arg(short = 'j', long)]
    pub(super) jobs: Option<usize>,
    /// Not taken: it only meant installing despite failed tests
    #[arg(short = 'f', long, hide = true)]
    pub(super) force: bool,
    /// Print the end of the build log on failure
    #[arg(long, overrides_with = "no_show_logs", hide_short_help = true)]
    pub(super) show_logs: bool,
    /// Omit the build log on failure
    #[arg(long, hide_short_help = true)]
    pub(super) no_show_logs: bool,
    /// Show each dist's steps; -vv also shows the build commands' output
    #[arg(short, long, action = clap::ArgAction::Count)]
    pub(super) verbose: u8,
    /// Print only errors
    #[arg(short, long)]
    pub(super) quiet: bool,
    /// Include this cpanfile feature (repeat for more)
    #[arg(long = "feature", value_name = "NAME")]
    pub(super) features: Vec<String>,
    /// Install every cpanfile feature
    #[arg(long)]
    pub(super) all_features: bool,
    /// Install no cpanfile features, whatever caravan.toml says
    #[arg(long, conflicts_with_all = ["features", "all_features"], hide_short_help = true)]
    pub(super) no_features: bool,
    /// With --local, also copy the test requirements into local/
    #[arg(long)]
    pub(super) with_test: bool,
    /// With --local, also copy the develop requirements into local/
    #[arg(long, hide_short_help = true)]
    pub(super) with_develop: bool,
    /// Build pure-Perl, without compiled XS where a dist can, for hosts without a compiler
    #[arg(long, overrides_with = "no_pure_perl")]
    pub(super) pure_perl: bool,
    /// Build compiled XS as usual, whatever caravan.toml or CARAVAN_PURE_PERL say
    #[arg(long, hide_short_help = true)]
    pub(super) no_pure_perl: bool,
    #[command(flatten)]
    pub(super) cooldown: help::CooldownOpts,
    #[command(flatten)]
    pub(super) index: help::IndexOpts,
    #[command(flatten)]
    pub(super) cf: CpanfileArg,
}

/// `caravan audit fix` and `caravan audit ack`
#[derive(Subcommand)]
pub(super) enum AuditCommand {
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
    pub(super) cpanfile: Option<String>,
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
