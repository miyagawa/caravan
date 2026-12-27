//! bead: a fast CPAN installer and project manager ("uv for Perl").
//!
//! Front ends:
//!   bead <subcommand> ...      main CLI
//!   bead cpanm [cpanm flags]   cpanm-compatible wrapper (also when invoked as `cpanm`)
//!   bead carmel / carton / cpm ...   Carmel / Carton / cpm-compatible wrappers (also by argv[0])

mod atomic;
mod audit;
mod bead_toml;
mod carmel;
mod context;
mod cooldown;
mod cpm;
mod cpanfile;
mod cpanfile_edit;
mod cpmfile;
mod dist;
mod distroprefs;
mod engine;
mod event;
mod http;
mod index;
mod indexes;
mod libs;
mod log;
mod meta;
mod module_name;
mod netrc;
mod options;
mod perl;
mod perls;
mod pmfile;
mod project_state;
mod requirements;
mod resolve;
mod runner;
mod script;
mod settings;
mod snapshot;
mod sources;
mod static_install;
mod store;
mod sync;
mod tool;
mod trace;
mod unpack;
mod version;

use clap::{Parser, Subcommand};
use context::Ctx;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The program name, in one place so a rename is cheap (the Cargo package/binary name).
pub const NAME: &str = env!("CARGO_BIN_NAME");

#[derive(Parser)]
#[command(
    name = NAME,
    version,
    about = "Install CPAN modules and manage Perl projects and perl versions",
    after_help = "Start a project
  bead add Plack              Install Plack and record exact versions in cpanfile.snapshot
                              (in a new Git checkout or empty directory, creates the cpanfile)
  bead init                   Create an empty cpanfile, or pin a perl with --perl
  bead run app.pl             Run a script with the project's perl and modules
  bead exec -- plackup        Run a command with the same perl and modules

Work on an existing project
  bead install                Install the versions in cpanfile.snapshot after a checkout
  bead update Plack           Get the newest Plack the cpanfile allows
  bead tree --invert URI      See which modules require URI
  bead install --frozen --local
                              Deploy: put the snapshot's versions into local/

Work without a project
  bead lib install Plack             Install Plack into the site library of the perl on PATH
  bead lib install -l ~/perl5 Plack  Install into the local::lib ~/perl5
  bead tool install App::Ack         Put ack on your PATH, in an environment of its own
  bead perl install 5.44             Download a ready-to-use perl
  bead cpanm -nL mylib Plack         Install with cpanm's options (bead cpm: cpm's)

A module for a project, or for a perl
  bead add Perl::Tidy                Use Perl::Tidy in this project
  bead lib install Perl::Tidy        `use Perl::Tidy` (and run perltidy) outside a project
  bead tool install Perl::Tidy       Run perltidy anywhere, with modules of its own

Each built distribution is an artifact. Projects share these builds in the
artifact repository, ~/.bead/builds/ by default.

Run bead help COMMAND for details. -q (quiet) and -v / -vv (verbose) for install, add,
remove, update, test-deps, run and lib install go before or after it: bead -q install. Project commands look for a cpanfile here or above;
--cpanfile FILE names another, with its own snapshot and install.
For existing scripts, you can symlink cpanm, cpm, carton or carmel to bead."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

pub(crate) const COMMAND_HELP: &str = "{usage-heading} {usage}\n\n{about}\n\n{all-args}{after-help}";

#[derive(Subcommand)]
enum Command {
    /// Create a cpanfile in the current directory
    #[command(help_template = COMMAND_HELP, after_help = "Without --perl, the project uses the perl on your PATH and no .perl-version is written.
bead init leaves an existing .perl-version alone. At the Git root it adds .bead/ and local/
to .gitignore. bead add also starts a project, at a Git root or in an empty directory.
In a directory of another project (a cpanfile above, up to the Git root), it refuses
unless --force: the new cpanfile would hide that one from bead commands run here.

  bead init
  bead init --perl 5.44   Also pin perl 5.44 in .perl-version, downloading it if needed")]
    Init {
        /// Pin a perl version in .perl-version, and download it if needed
        #[arg(long)]
        perl: Option<String>,
        /// Start a project here even inside another project's directory
        #[arg(short, long)]
        force: bool,
    },
    /// Install the modules in the cpanfile using the versions in cpanfile.snapshot
    #[command(help_template = COMMAND_HELP, after_help = "bead keeps versions that still fit the cpanfile and writes the snapshot as needed.
Use bead add to add a module or bead update to get newer versions.

  bead install --frozen                     Install from the snapshot in CI
  bead install --frozen --local             Deploy: replace local/ with the snapshot's versions
  bead install --frozen --cached --local    The same, with the archives from bead package

--frozen installs exactly the versions in cpanfile.snapshot and never resolves or writes
it. It fails if there's no snapshot or the cpanfile needs something the snapshot doesn't
have. Builds come from the artifact repository when they're there.

--local puts a local::lib copy of the project's modules into local/, next to the cpanfile:
the runtime requirements of the selected features and what they need at run time.
--with-test and --with-develop add the test and develop requirements, which bead install
builds either way, for bead exec. The two flags
aren't remembered: a later bead install copies the runtime requirements again.

bead replaces local/ as a whole when its modules change, one cpanm -L or Carton filled
too: only a local/ with files no installer put there is refused. It's bead's:
files you add there by hand are lost when it's replaced. A project has one local/, for one
of its cpanfiles. To install modules into another directory, use bead lib install -L DIR.

A cpanfile url to a local directory is built again when a file in it changes (touch one
to force it), and one to an archive file when the file changes. An HTTPS archive and a git
source are built once for each URL and ref: give a changed archive a new URL, and a git
source the new commit ID as its ref.

The snapshot covers all features. Only the ones you select go on @INC.
Tests are off by default. Use bead test-deps to test previously built distributions.
Later installs keep the project's local/ copy up to date.
A bead.toml next to the cpanfile can set defaults for the features, tests, cooldown and
other settings. Each has an environment variable (BEAD_FEATURES, BEAD_TEST, BEAD_COOLDOWN,
...) that overrides it, and --feature, --all-features, --no-features, --test, --no-test
and the cooldown options override both.

--pure-perl builds every distribution without a C compiler (PUREPERL_ONLY=1 for
Makefile.PL, --pureperl-only for Build.PL), for a deployment with no compiler or a
fatpacked script. Pure-Perl builds have an artifact repository of their own, so they
never stand in for compiled ones. A distribution that compiles XS anyway (it has no
pure-Perl fallback) installs as it is, and bead names it in a warning. bead add, update, remove and run keep the
choice; a plain bead install goes back to bead.toml's pure-perl (or BEAD_PURE_PERL).
PUREPERL_ONLY=1 in PERL_MM_OPT or --pureperl-only in PERL_MB_OPT is taken as --pure-perl,
unless BEAD_PURE_PERL=0.

Other options

  --cooldown TIME            Skip releases younger than TIME (for example 12h, up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN
  --deployment               Same as --frozen")]
    Install(ProjectInstallArgs),
    /// Add requirements to the cpanfile and reinstall the project
    #[command(disable_help_flag = true)]
    Add {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Remove requirements from the cpanfile and reinstall the project
    #[command(disable_help_flag = true)]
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
    #[command(help_template = COMMAND_HELP, after_help = "bead list --outdated exits with status 1 if a newer release is available.
It shows which requirements or release dates prevent an update.
--dev adds newer developer releases, which don't change the exit status.

  --cooldown TIME            Check updates with a minimum release age (up to 7d)
  --cooldown-exempt Foo,Bar  Ignore that limit for these modules
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN")]
    List {
        /// Show newer CPAN releases and whether bead update can install them
        #[arg(long)]
        outdated: bool,
        /// With --outdated, also show newer developer (TRIAL) releases on MetaCPAN
        #[arg(long, requires = "outdated")]
        dev: bool,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Check cpanfile.snapshot for known security issues
    #[command(help_template = COMMAND_HELP, after_help = "bead checks the CPAN Security Group's advisories, downloading them again when they've changed.
It exits with status 1 if any issues remain. --fix ignores --json and --offline.
bead update and bead list --outdated check them too, and bead diff reads the cached copy.
Set BEAD_NO_AUDIT=1 to turn those checks off. bead audit still runs.
An [[audit.ignore]] entry in bead.toml (id, reason, until) acknowledges one advisory.

  bead audit --fix           Apply fixes and report what still needs attention

Other options for --fix
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN")]
    Audit {
        /// Print affected distributions and advisories as JSON
        #[arg(long)]
        json: bool,
        /// Read advisories from the cache
        #[arg(long)]
        offline: bool,
        /// Install fixes allowed by the cpanfile
        #[arg(long)]
        fix: bool,
        /// With --fix, also change cpanfile requirements that block a fix
        #[arg(long, requires = "fix")]
        force: bool,
        /// With --fix, run tests for the upgrades it builds
        #[arg(long = "test", requires = "fix", overrides_with = "no_test")]
        test: bool,
        /// With --fix, don't run tests, whatever bead.toml says
        #[arg(long, requires = "fix")]
        no_test: bool,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Show which modules the project needs and what they depend on
    #[command(help_template = COMMAND_HELP, after_help = "  bead tree Plack         What does Plack need?
  bead tree --invert URI  Why is URI in this project?

The tree starts with the cpanfile's requirements and shows each distribution once.
[configure], [build] or [test] marks one needed only to configure, build or test the
one above it.")]
    Tree {
        /// Start at this module
        module: Option<String>,
        /// Follow each chain of requirements back to the cpanfile
        #[arg(short, long, requires = "module")]
        invert: bool,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Show which distribution provides a module, its version and where bead built it
    #[command(help_template = COMMAND_HELP)]
    Show {
        /// Module name, such as Plack::Request
        module: String,
        #[command(flatten)]
        cf: CpanfileArg,
    },
    /// Copy CPAN archives and an index into vendor/cache for use without CPAN access
    #[command(help_template = COMMAND_HELP, after_help = "Run bead install first. Ship vendor/cache with the project, then run
bead install --frozen --cached on the target machine.
Provide any local, URL or Git sources separately.")]
    Package {
        #[command(flatten)]
        cf: CpanfileArg,
        /// Copy only what the download cache has: download no missing archive
        #[arg(long)]
        cached: bool,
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
    #[command(subcommand_required = true, arg_required_else_help = true)]
    Lib {
        #[command(subcommand)]
        cmd: libs::LibCommand,
    },
    /// Install CPAN commands on your PATH, each in an environment of its own
    #[command(subcommand_required = true, arg_required_else_help = true)]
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
    /// cpanm-compatible interface: takes cpanm's options verbatim
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Cpanm {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run Carmel commands with shared builds, cpanfile.snapshot and optional local/ copies
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Carmel {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// cpm-compatible interface: `cpm install` and its common options
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Cpm {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Carton-compatible interface: install into local/, cpanfile.snapshot, exec
    #[command(disable_help_flag = true, disable_version_flag = true)]
    Carton {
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
    /// Not taken: bead install installs the project (bead add Foo adds a module to it;
    /// bead lib install installs modules without one)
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
    /// Run tests for distributions built during this install
    #[arg(long = "test", short = 't', overrides_with = "no_test")]
    test: bool,
    /// Don't run tests, whatever bead.toml says
    #[arg(long)]
    no_test: bool,
    /// Build this many distributions at once (default is CPU count)
    #[arg(short = 'j', long)]
    jobs: Option<usize>,
    /// With -t, install even if tests fail
    #[arg(short = 'f', long)]
    force: bool,
    /// Print the end of the build log on failure
    #[arg(long, overrides_with = "no_show_logs")]
    show_logs: bool,
    /// Omit the build log on failure
    #[arg(long)]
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
    /// Install no cpanfile features, whatever bead.toml says
    #[arg(long, conflicts_with_all = ["features", "all_features"])]
    no_features: bool,
    /// With --local, also copy the test requirements into local/
    #[arg(long)]
    with_test: bool,
    /// With --local, also copy the develop requirements into local/
    #[arg(long)]
    with_develop: bool,
    /// Build pure-Perl, without compiled XS where a dist can, for hosts without a compiler
    #[arg(long, overrides_with = "no_pure_perl")]
    pure_perl: bool,
    /// Build compiled XS as usual, whatever bead.toml or BEAD_PURE_PERL say
    #[arg(long)]
    no_pure_perl: bool,
    #[command(flatten)]
    cf: CpanfileArg,
}

/// `--cpanfile FILE`, for the project commands clap parses (the others take it out of their
/// arguments first: take_cpanfile)
#[derive(clap::Args, Default)]
pub(crate) struct CpanfileArg {
    /// Use FILE instead of the project's cpanfile
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
}

/// What `bead cpm install` (and cpm's other front ends) install modules with
#[derive(Default)]
pub(crate) struct InstallArgs {
    /// None: install the project (cpanfile -> artifacts + cpanfile.snapshot). With -L DIR or -g,
    /// in a project or not: modules (Foo::Bar, Foo@1.2, 'Foo>=1.0,<2'), PAUSE paths, URLs,
    /// tarballs or directories. This never changes a cpanfile: `bead add` does
    targets: Vec<String>,
    /// Library directory to install into (self-contained, like cpanm -L); in a project, the
    /// project's modules are copied into it
    local_lib: Option<String>,
    /// Install into the perl's site library, or an active local::lib's install base, like cpm -g
    global: bool,
    /// Run each distribution's tests while installing (off by default; see `bead test-deps`)
    test: bool,
    /// Don't run tests (the default; kept for compatibility)
    no_test: bool,
    /// Number of parallel build jobs (default: CPU count)
    jobs: Option<usize>,
    /// Reinstall even if the module is already up to date
    reinstall: bool,
    /// Install even if tests fail
    force: bool,
    /// CPAN mirror URL (repeatable)
    mirror: Vec<String>,
    /// Only use the mirror(s), not cpanmetadb/MetaCPAN
    mirror_only: bool,
    /// Where to look modules up, in order (repeatable, like cpm): 02packages[,URL],
    /// metadb, metacpan. Default: MetaDB, MetaCPAN, then the mirrors' 02packages
    resolver: Vec<String>,
    /// perl to build with, a version or a path (default: $BEAD_PERL, .perl-version, a perl
    /// satisfying the cpanfile's `requires 'perl'`, then the perl in PATH)
    perl: Option<String>,
    /// Also install the targets' and dependencies' recommended modules
    with_recommends: bool,
    /// Also install suggested modules
    with_suggests: bool,
    /// Enable an optional feature of the targets (repeatable)
    features: Vec<String>,
    /// Enable all optional features of the targets
    all_features: bool,
    /// Print the failing steps' build log tails (default when stderr isn't a terminal)
    show_logs: bool,
    /// Don't print build log tails on failure
    no_show_logs: bool,
    /// Show each build's output
    verbose: bool,
    /// Print only errors
    quiet: bool,
}

fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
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

/// The main CLI's clap command, each subcommand's usage line fixed to its full form: clap's
/// errors otherwise build it from the arguments given (`Usage: bead install --frozen` for a
/// mistyped `--frozne`), which reads as if those were required
fn cli_command() -> clap::Command {
    fn fix(mut cmd: clap::Command) -> clap::Command {
        let names: Vec<String> = cmd.get_subcommands().map(|s| s.get_name().to_string()).collect();
        for n in names {
            cmd = cmd.mut_subcommand(&n, |mut sub| {
                let usage = sub.render_usage().to_string();
                let usage = usage.strip_prefix("Usage: ").unwrap_or(&usage).to_string();
                fix(sub).override_usage(usage)
            });
        }
        cmd
    }
    let mut cmd = <Cli as clap::CommandFactory>::command();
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
    /// (`Usage: bead add [OPTIONS] MODULE...`); `known`: its options, for the tip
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

    /// `word` isn't one of the `commands` of the command whose help starts with `usage`
    pub(crate) fn unrecognized_subcommand(word: &str, commands: &[&str], usage: &str) -> UsageError {
        let tip = did_you_mean(word, commands).map(|g| format!("  tip: a similar subcommand exists: '{g}'\n\n")).unwrap_or_default();
        let usage = usage.lines().next().unwrap_or(usage);
        UsageError(format!("error: unrecognized subcommand '{word}'\n\n{tip}{usage}\n\nFor more information, try '--help'.\n"))
    }

    /// Print it, for the status to exit with
    pub(crate) fn print(&self) -> ExitCode {
        eprint!("{}", self.0);
        ExitCode::from(2)
    }
}

/// BEAD_HOME and BEAD_CACHE_DIR made absolute against the directory bead was started in
/// (bead and its builds change directory, and the builds get them too), and an empty one
/// taken for unset
fn absolute_home_vars() {
    let cwd = std::env::current_dir().ok();
    for k in ["BEAD_HOME", "BEAD_CACHE_DIR"] {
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

/// What a BEAD_HOME-like variable set to `v` means: None for empty, else an absolute path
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

pub(crate) fn bead_home() -> PathBuf {
    std::env::var_os("BEAD_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(format!(".{NAME}")))
}

pub(crate) fn cache_dir() -> PathBuf {
    std::env::var_os("BEAD_CACHE_DIR").map(PathBuf::from).unwrap_or_else(|| bead_home().join("cache"))
}

fn run_engine(opts: options::Options, home: PathBuf) -> ExitCode {
    let settings = opts.settings.clone();
    let engine = match engine::Engine::new(opts, engine::Paths { home, cache_dir: cache_dir(), perl: None }) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let ok = engine.run();
    // cpanm's output says where build.log is; BEAD_SHOW_LOGS=1 adds the failed steps' log
    // tails, as for the other commands (cpanminus #552). Unset, the output stays cpanm's.
    if bead_toml::env_bool("BEAD_SHOW_LOGS") == Some(true) && !ok {
        log::print_failures(Some(true), &settings);
    } else {
        let _ = log::take_failures();
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn cpanm_main(args: &[String]) -> ExitCode {
    let mut opts = match options::Options::parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            eprintln!("Usage: cpanm [options] Module [...]\n\nTry `cpanm --help` for more options.");
            return ExitCode::from(1);
        }
    };
    match opts.action {
        Some(options::Action::Version) => {
            println!("cpanm ({}) version {}", NAME, env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(options::Action::Help) => {
            print!("{CPANM_HELP}");
            return ExitCode::SUCCESS;
        }
        Some(options::Action::SelfUpgrade) => {
            eprintln!("--self-upgrade is not supported by {NAME}");
            return ExitCode::from(1);
        }
        None => {}
    }
    // `cpan-outdated -p | cpanm`: with no targets, cpanm reads them from a stdin that isn't
    // a terminal, one or more a line, `#` starting a comment (cpanminus #506)
    if opts.argv.is_empty() && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        opts.argv = options::targets_from(std::io::stdin().lock());
    }
    if opts.argv.is_empty() && !opts.installdeps {
        print!("{CPANM_USAGE}");
        return ExitCode::from(1);
    }
    // dev releases are found on MetaCPAN, which a mirror-only run doesn't ask (cpanminus #340)
    if opts.dev_release && opts.mirror_only && opts.cmd != options::Cmd::Uninstall {
        eprintln!("! --dev has no effect with --mirror-only or --from: development releases are looked up on MetaCPAN, which they leave out");
    }
    let home = std::env::var_os("PERL_CPANM_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".cpanm"));
    opts.cpanm_log = true;
    run_engine(opts, home)
}

/// The first line of a cpanfile bead creates
const NEW_CPANFILE: &str = "# Dependencies: `bead add Module` adds them, `bead install` installs them.\n";

fn init_main(perl: Option<&str>, force: bool) -> anyhow::Result<()> {
    let cpanfile = std::path::Path::new("cpanfile");
    if cpanfile.exists() {
        anyhow::bail!("there's a cpanfile here already");
    }
    // a cpanfile here would hide the one above from every bead command run below it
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

/// At a Git root (a `.git` here), list local/ and .bead/ (.bead/env.json holds this machine's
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
    for dir in ["local/", ".bead/"] {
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

/// Whether `bead add` may start a project in the current directory when there's none here or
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

/// What `bead add` created to start a project, so a failed add can take it back
struct Started {
    /// .gitignore's text before, if this run changed it (`None`: there was none)
    gitignore: Option<Option<String>>,
    /// .bead/ didn't exist before this run
    bead_dir: bool,
    snapshot: bool,
}

fn start_project() -> anyhow::Result<Started> {
    let bead_dir = !std::path::Path::new(".bead").exists();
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
    Ok(Started { gitignore, bead_dir, snapshot })
}

impl Started {
    /// The same as `undo`, for the signal handler: an interrupted add takes back what it
    /// created too (PER-189)
    fn on_signal(&self) -> runner::UndoOnSignal {
        use runner::UndoStep;
        let cwd = std::env::current_dir().unwrap_or_default();
        let mut steps = vec![(UndoStep::Unlink(cwd.join("cpanfile")), "cpanfile".to_string())];
        if self.snapshot {
            for f in ["cpanfile.snapshot", "cpanfile.snapshot.sha256"] {
                steps.push((UndoStep::Unlink(cwd.join(f)), f.to_string()));
            }
        }
        if self.bead_dir {
            steps.push((UndoStep::RemoveTree(cwd.join(".bead")), ".bead/".to_string()));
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
        if self.bead_dir && std::fs::remove_dir_all(".bead").is_ok() {
            gone.push(".bead/");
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

/// `bead add` outside a project: start one here when the directory allows it (PER-137), and
/// take it back if the add fails
fn add_main(args: Vec<String>, test: Option<bool>, pp: Option<bool>) -> ExitCode {
    // `bead add --test --help`: the help, wherever the option is, and nothing started
    if args.iter().take_while(|a| *a != "--").any(|a| matches!(a.as_str(), "-h" | "--help" | "--version")) {
        return carmel::run_from_main_cli(Ctx::default(), std::iter::once("add".to_string()).chain(args).collect());
    }
    // local SOURCEs are where bead was started from; the add runs from the project's root
    let args = absolute_sources(args);
    // -q and -v first: what starting a project says follows them
    carmel::set_main_cli_verbosity(&args);
    let named = project_state::named().is_some();
    let started = if !named && find_project().is_none() && can_start_project() {
        // arguments that would fail the add leave no project behind
        if let Err(code) = carmel::check_add_args(&args) {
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
    let code = in_project("add", true, |c| carmel::run_from_main_cli(with_test(c, test, pp), std::iter::once("add".to_string()).chain(args).collect()));
    drop(guard);
    if let Some(s) = started
        && code != ExitCode::SUCCESS
    {
        s.undo();
    }
    code
}

/// `bead add`'s local SOURCE arguments (`./Foo-1.0.tar.gz`, `file:x`, `Foo=../dir`) made
/// absolute against the working directory, which they're given from: the add then runs from
/// the project's root and writes them relative to its cpanfile.
fn absolute_sources(args: Vec<String>) -> Vec<String> {
    use cpanfile_edit::Source;
    let Ok(cwd) = std::env::current_dir() else { return args };
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if matches!(a.as_str(), "--phase" | "--ref") {
            out.push(a);
            out.extend(it.next());
            continue;
        }
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        if a.starts_with('-') {
            out.push(a);
            continue;
        }
        let (named, src) = match cpanfile_edit::split_named(&a) {
            Some((m, s)) => (Some(m.to_string()), s.to_string()),
            None => (None, a.clone()),
        };
        let local = match cpanfile_edit::classify(&src) {
            Some(Source::Url(u)) if !(u.contains("://") && http::file_url_path(&u).is_none()) && !u.starts_with("~/") => match http::file_url_path(&u) {
                Some(Ok(p)) => Some(p),
                Some(Err(_)) => None,
                None => Some(PathBuf::from(&u)),
            },
            _ => None,
        };
        match local.filter(|p| p.is_relative()) {
            Some(p) => {
                let abs = cwd.join(p.strip_prefix("./").unwrap_or(&p)).display().to_string();
                out.push(match named {
                    Some(m) => format!("{m}={abs}"),
                    None => abs,
                });
            }
            None => out.push(a),
        }
    }
    out
}

/// `bead diff OLD NEW`'s two snapshot files made absolute against the working directory,
/// which they're given from: the diff runs from the project's root. (One argument is a git
/// ref, and stays.)
fn absolute_diff_files(args: Vec<String>) -> Vec<String> {
    let files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
    let Ok(cwd) = std::env::current_dir() else { return args };
    args.into_iter().map(|a| if files && !a.starts_with('-') && std::path::Path::new(&a).is_relative() { cwd.join(&a).display().to_string() } else { a }).collect()
}

/// What `bead lib install` and the cpm front end add to an install of modules
#[derive(Default)]
pub(crate) struct InstallExtra {
    /// `bead lib install`'s destination and its rules (refuse an unwritable site library, the
    /// perl outside any project, the shell's lib variables ignored); None: cpm's -L / -g
    pub lib_dest: Option<libs::Dest>,
    /// `bead lib install --use-install-command`: each dist's own `make install` / `./Build
    /// install` instead of copying its build
    pub use_install_command: bool,
    /// versions to prefer (cpm: cpanfile.snapshot), falling back to the usual lookups
    pub pins: Option<index::PackagesIndex>,
    /// `bead lib install`'s package indexes (`-i`, `--default-index`, BEAD_INDEX,
    /// BEAD_DEFAULT_INDEX: PER-239); None: cpm's mirrors
    pub indexes: Option<indexes::IndexSet>,
    pub cascade: bool,
    /// cpm's --reinstall: the targets are installed again from the builds there are, not
    /// built again (`InstallArgs::reinstall` rebuilds them)
    pub reinstall_from_builds: bool,
    pub dev: bool,
    pub pure_perl: bool,
    /// `bead lib install`'s pure-Perl check (PER-245): with `pure_perl`, a build that compiled
    /// XS anyway is said in a warning. Off: cpm's --pp, which says nothing.
    pub pure_perl_check: bool,
    pub man_pages: bool,
    pub configure_timeout: Option<u64>,
    pub build_timeout: Option<u64>,
    pub test_timeout: Option<u64>,
    /// the cpanfile the targets came from: its per-module dist/url/mirror options apply
    pub cpanfile: Option<cpanfile::CpanFile>,
    /// `requires 'perl', ...` of that cpanfile
    pub perl_req: Option<String>,
    /// cpm's `--resolver snapshot`: the snapshot's packages, for its Lookup::Pins
    pub resolver_pins: Option<index::PackagesIndex>,
    /// a cpanfile with nothing to install but its perl requirement: said once that's checked
    pub nothing_to_install: Option<String>,
    pub no_static_install: bool,
    /// cpm's --target-perl
    pub target_perl: Option<String>,
    pub keep_satisfying_targets: options::KeepSatisfying,
    /// install every artifact built or reused, not just the targets' runtime closure (cpm --final-install=all)
    pub final_install_all: bool,
    pub dev_modules: Vec<String>,
    /// a satisfied target says so in build.log only (cpm installing a project's requirements)
    pub quiet_satisfied_targets: bool,
}

/// Run a main CLI command in the project (see `enter_project`)
fn in_project(cmd: &str, chdir: bool, f: impl FnOnce(Ctx) -> ExitCode) -> ExitCode {
    match enter_project(cmd, chdir) {
        Ok(ctx) => f(ctx),
        Err(code) => code,
    }
}

/// `bead exec --help`: the command's own first argument (`bead exec -- prog --help` runs prog)
fn is_help(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("-h" | "--help"))
}

/// `bead run --help`, after bead run's own options too (`bead run -q --help`, `bead -q run
/// --help`), up to what it runs: `bead run prog --help` runs prog
fn run_is_help(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return true,
            "--with" => {
                it.next();
            }
            "-q" | "--quiet" | "-v" | "--verbose" | "-vv" | "--refresh" | "--script" | "--frozen" | "--test" | "--no-test" => {}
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
    if !leading && !matches!(cmd.as_str(), "add" | "remove" | "rm" | "update" | "diff" | "test-deps") {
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
        let run_opt = cmd == "run" && (matches!(a.as_str(), "--with" | "--refresh" | "--script" | "--frozen" | "--test" | "--no-test" | "-q" | "--quiet" | "-v" | "--verbose" | "-vv") || a.starts_with("--with="));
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

/// The run is a compatibility front end's (bead cpanm, cpm, carmel, carton, or a symlink by
/// one of those names), which keeps its tool's wording
static FRONT_END: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// What starts a line of progress: cpanm's `---> ` in the front ends; nothing in the main
/// CLI, whose progress lines are plain (warnings say `! `, errors `error: `)
pub(crate) fn progress_prefix() -> &'static str {
    if in_front_end() { "---> " } else { "" }
}

/// The run is a front end's: its messages are its tool's
pub(crate) fn in_front_end() -> bool {
    FRONT_END.load(std::sync::atomic::Ordering::Relaxed)
}

/// bead run as one of the front ends' names (a cpanm, cpm, carton or carmel symlink)
fn front_end_prog(prog: &str) -> bool {
    matches!(prog, "cpanm" | "cpm" | "carmel" | "carton")
}

/// `-q`, `-v`, `-vv`, `--quiet` and `--verbose` before the command (`bead -q install`), moved
/// after the command's name, where the commands that take them read them (`bead install -q`,
/// `bead lib install -q`). Before a command that takes none they stay, and clap refuses them.
fn hoist_verbosity(argv: Vec<String>) -> Vec<String> {
    let is_level = |a: &str| matches!(a, "-q" | "--quiet" | "-v" | "--verbose" | "-vv");
    let n = argv.iter().skip(1).take_while(|a| is_level(a)).count();
    if n == 0 {
        return argv;
    }
    let cmd = &argv[1 + n..];
    let words = match cmd.first().map(String::as_str) {
        Some("install" | "add" | "remove" | "rm" | "update" | "test-deps" | "run") => 1,
        Some("lib") if cmd.get(1).is_some_and(|c| c == "install") => 2,
        _ => return argv,
    };
    let mut out = vec![argv[0].clone()];
    out.extend(cmd[..words].iter().cloned());
    out.extend(argv[1..1 + n].iter().cloned());
    out.extend(cmd[words..].iter().cloned());
    out
}

/// The commands that pick versions and take `--cooldown`
fn takes_cooldown(argv: &[String], prog: &str) -> bool {
    let picks = matches!(prog, "cpanm" | "cpm" | "carmel" | "carton") || argv.get(1).is_some_and(|c| matches!(c.as_str(), "install" | "add" | "remove" | "update" | "list" | "lib" | "cpm" | "cpanm" | "carmel" | "carton" | "test-deps" | "audit"));
    // carmel/carton exec and run: what follows is the command's, --cooldown included (PER-116)
    let sub = if matches!(prog, "carmel" | "carton") { argv.get(1) } else { argv.get(1).filter(|c| matches!(c.as_str(), "carmel" | "carton")).and(argv.get(2)) };
    picks && !sub.is_some_and(|c| matches!(c.as_str(), "exec" | "run"))
}

/// Whether the command may pick versions, so the cooldown in effect is checked at startup
/// (PER-202): those that take `--cooldown`, and `bead run` and `bead tool`, which install
/// with BEAD_COOLDOWN or bead.toml's. Not for --help.
fn checks_cooldown(argv: &[String], prog: &str) -> bool {
    let help = argv.iter().skip(1).take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help");
    !help && (takes_cooldown(argv, prog) || !matches!(prog, "cpanm" | "cpm" | "carmel" | "carton") && argv.get(1).is_some_and(|c| matches!(c.as_str(), "run" | "tool")))
}

/// `--cooldown 7d` / `--cooldown=7d` (PER-91), for the commands that pick versions: taken out
/// of the arguments before they're parsed, and set for the run. Nothing after `--` is looked at.
fn take_cooldown(argv: Vec<String>, prog: &str) -> Result<Vec<String>, String> {
    if !takes_cooldown(&argv, prog) {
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
/// and `--default-index` (PER-239): not the front ends (their own `--mirror`), and not
/// `exec` and `run`, whose arguments are the command's
fn takes_indexes(argv: &[String], prog: &str) -> bool {
    if matches!(prog, "cpanm" | "cpm" | "carmel" | "carton") {
        return false;
    }
    match argv.get(1).map(String::as_str) {
        Some("install" | "add" | "remove" | "rm" | "update" | "list" | "test-deps" | "audit" | "package" | "diff") => true,
        Some("lib" | "tool") => argv.get(2).is_some_and(|c| matches!(c.as_str(), "install" | "upgrade")),
        _ => false,
    }
}

/// `-i URL` / `--index URL` (repeatable) and `--default-index URL`, for the commands that
/// take them (`takes_indexes`): taken out of the arguments before they're parsed, and set for
/// the run (`indexes::set_cli`). Nothing after `--` is looked at.
fn take_indexes(argv: Vec<String>, prog: &str) -> Result<Vec<String>, String> {
    if !takes_indexes(&argv, prog) {
        return Ok(argv);
    }
    let (mut list, mut default) = (vec![], None);
    // `bead lib install`, for the messages
    let words = if argv.get(1).is_some_and(|c| c == "lib" || c == "tool") { 2 } else { 1 };
    let argv_cmd = std::iter::once("bead").chain(argv.iter().skip(1).take(words).map(String::as_str)).collect::<Vec<_>>().join(" ");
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
            // the main CLI's old mirror options: what replaces them (PER-239)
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

/// `--test` / `--no-test` for `bead update` and `bead remove` (`bead audit` takes them
/// through clap), and `--no-test` for `bead add`
/// (whose `--test` writes in the test section): taken out of the arguments, so they're never
/// read as module names, and returned as whether the install they make runs tests (None:
/// bead.toml's `test`, else off). The last one given wins. Nothing after `--` is looked at.
fn take_test(args: Vec<String>, takes_test: bool) -> (Vec<String>, Option<bool>) {
    let mut test = None;
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => {
                out.push(a);
                out.extend(it.by_ref());
            }
            "--no-test" => test = Some(false),
            "--test" if takes_test => test = Some(true),
            _ => out.push(a),
        }
    }
    (out, test)
}

/// A main CLI command that installs, with its test setting (`Ctx::tests_on`) and its
/// --pure-perl / --no-pure-perl (`Ctx::pure_perl`)
fn with_test(mut ctx: Ctx, test: Option<bool>, pure_perl: Option<bool>) -> Ctx {
    ctx.opts.test = test;
    ctx.opts.pure_perl = pure_perl;
    ctx
}

/// `--pure-perl` / `--no-pure-perl` for `bead add`, `update` and `remove`, taken out of the
/// arguments as `take_test` does: the last one given (None: neither). Nothing after `--` is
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

fn print_help(cmd: &str) -> ExitCode {
    print!("{}", carmel::command_help(cmd).unwrap_or_default());
    ExitCode::SUCCESS
}

/// `bead install`: the project, Carmel-style (artifacts + snapshot), copied into local/ only with --local
fn install_main(a: ProjectInstallArgs) -> ExitCode {
    if !a.targets.is_empty() || a.global {
        // the old shape (bead install -L DIR Foo / -g Foo): modules go through the cpanm and
        // cpm commands, or into the project with bead add
        let names = if a.targets.is_empty() { "Foo".to_string() } else { a.targets.join(" ") };
        eprintln!("error: bead install installs the project and takes no modules\n");
        let lines = [
            (format!("bead add {names}"), "add to this project's cpanfile and install".to_string()),
            match &a.local_lib {
                Some(dir) => (format!("bead lib install -l {dir} {names}"), format!("install into the local::lib {dir}")),
                None => (format!("bead lib install {names}"), "install into the perl's site library, outside any project".to_string()),
            },
            (format!("bead tool install {}", a.targets.first().map(String::as_str).unwrap_or("Foo")), "put its commands on your PATH, in an environment of their own".to_string()),
        ];
        let w = lines.iter().map(|(c, _)| c.len()).max().unwrap_or(0);
        for (c, what) in &lines {
            eprintln!("  {c:<w$}  {what}");
        }
        return ExitCode::from(2);
    }
    // a project's copy only goes into its local/ (PER-207)
    if let Some(dir) = &a.local_lib {
        eprintln!("error: bead install doesn't take -L {dir}: a project's modules are copied only into its local/\n");
        eprintln!("  bead install --local              copy this project's modules into local/");
        eprintln!("  bead lib install -L {dir} MODULE  install modules into {dir}, outside the project");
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
    // the command line, else bead.toml (`[install] features`, `test`), else the default
    let features = if a.all_features {
        carmel::FeatureChoice::All
    } else if a.no_features {
        carmel::FeatureChoice::Explicit(vec![])
    } else if !a.features.is_empty() {
        carmel::FeatureChoice::Explicit(a.features.clone())
    } else {
        carmel::FeatureChoice::Default
    };
    let test = if a.test {
        Some(true)
    } else if a.no_test {
        Some(false)
    } else {
        None
    };
    let pure_perl = if a.pure_perl {
        Some(true)
    } else if a.no_pure_perl {
        Some(false)
    } else {
        None
    };
    ctx.opts = carmel::ProjectOpts { jobs: a.jobs, test, force: a.force, force_flag: true, show_logs, features, with_test: a.with_test, with_develop: a.with_develop, pure_perl, choose_pure_perl: true };
    if a.force && !ctx.tests_on() {
        eprintln!("error: -f/--force installs a distribution whose tests fail, and tests are off: add --test (-t)");
        return ExitCode::from(2);
    }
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
            print_error("bead install --cached needs vendor/cache; run `bead package` where the project installs");
            return ExitCode::from(2);
        }
        ctx.cached = true;
        sources::restrict(&sources::Sources::new(sources::Mode::Offline, None));
    }
    if a.local {
        ctx.rollout_local = true;
    }
    carmel::run_from_main_cli(ctx, args)
}

/// The project the main CLI acts on: the nearest directory with a cpanfile, from
/// here up, stopping at a git checkout's root. A cpanfile in $HOME counts only when run in
/// $HOME itself (a stray one there shouldn't capture every directory below it).
/// `--cpanfile FILE` or PERL_CARMEL_CPANFILE names the cpanfile instead: its directory is the root.
/// The project a directory above this one is (as `find_project` finds it from here, a
/// cpanfile up to the Git root, not $HOME's), whatever --cpanfile or BEAD_CPANFILE name
fn parent_project() -> Option<PathBuf> {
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
/// so the snapshot, .bead/, local/ and vendor/cache are the project's wherever bead was
/// started; exec and run stay in the invocation directory (relative paths in their argv).
pub(crate) fn enter_project(cmd: &str, chdir: bool) -> Result<Ctx, ExitCode> {
    let Some(root) = find_project() else {
        eprintln!("error: bead {cmd} needs a project, and there's no cpanfile here or above\n");
        if cmd == "add" {
            eprintln!("bead add starts one only at a Git root or in an empty directory, and never in $HOME.\n");
        }
        eprintln!("  bead init                start a project here");
        // bead run needs none: a script or command gets an environment of its own
        if cmd == "exec" {
            eprintln!("  bead run COMMAND         run it without a project (--with Foo adds modules)");
        }
        eprintln!("  bead lib install Foo     install modules into a perl or a local::lib without a project");
        eprintln!("  bead tool install Foo    put Foo's commands on your PATH");
        return Err(ExitCode::from(2));
    };
    // the project's bead.toml, next to its cpanfile: before anything resolves
    let ctx = match bead_toml::load(&root) {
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
    // the cooldown in effect, bead.toml's included, before anything runs; not for the
    // commands that never pick a version
    if !matches!(cmd, "exec" | "tree" | "show" | "diff")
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

pub(crate) fn install_with(a: InstallArgs, mut x: InstallExtra) -> ExitCode {
    let lib_dest = x.lib_dest.take();
    // bead lib install's fatal errors say `error: `; cpm's keep its `! `
    let lib_install = lib_dest.is_some();
    let fatal = |msg: String| if lib_install { print_error(msg) } else { eprintln!("! {msg}") };
    let Some(local_lib) = a.local_lib.clone().or_else(|| (a.global || lib_dest.is_some()).then(String::new)) else {
        eprintln!("! Outside a project (no cpanfile here or above), bead install with modules needs");
        eprintln!("! -L DIR (a lib to install into) or -g (global). To start a project: bead init");
        return ExitCode::from(2);
    };
    // Like `carmel rollout`: build everything into the artifact repository through a staging lib,
    // then install only the targets' runtime closure into the lib. Configure/build-only
    // dependencies (and test modules some dists misdeclare as build requires) stay out.
    let default_mirror = a.mirror.first().cloned().unwrap_or_else(|| "https://www.cpan.org/".to_string());
    let mut resolvers = vec![];
    for spec in &a.resolver {
        match engine::Lookup::parse(spec, &default_mirror) {
            Ok(l) => resolvers.push(l),
            Err(e) => {
                eprintln!("! {e}");
                return ExitCode::from(2);
            }
        }
    }
    let mut rels = vec!["requires"];
    if a.with_recommends {
        rels.push("recommends");
    }
    if a.with_suggests {
        rels.push("suggests");
    }
    let home = bead_home();
    let staging = home.join("tmp").join(format!("install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    // where the closure goes: bead lib's destination; for cpm, -L DIR (self-contained), or
    // the site lib / ~/perl5 for -g. Outside cpm's -L, the perl is never a project's pin.
    let mut found_perl = None;
    let find_perl = |explicit: Option<&str>| {
        perl::Perl::find_unpinned(explicit)
            .map(|mut p| {
                // BEAD_TEST_SITE_DIR stands in for the site library: the real one isn't installed
                if store::test_site_dir().is_some() {
                    let site = [p.cfg("sitelibexp").to_string(), p.cfg("sitearchexp").to_string()];
                    p.inc.retain(|d| !site.iter().any(|s| !s.is_empty() && d.starts_with(s.as_str())));
                }
                p
            })
            .map_err(|e| {
                fatal(format!("{e:#}"));
                ExitCode::from(1)
            })
    };
    // (layout, the lib that counts as installed, its name, self-contained, the layout's
    // archname is only known once the engine has its perl)
    let (layout, final_lib, where_, self_contained, rebase) = if let Some(dest) = &lib_dest {
        let perl = match find_perl(a.perl.as_deref()) {
            Ok(p) => p,
            Err(code) => return code,
        };
        let Some(layout) = dest.layout(&perl) else {
            print_error(format!("{} doesn't say where its site library is: use -l DIR", perl.path.display()));
            return ExitCode::from(1);
        };
        if let Err(code) = libs::preflight(dest, &perl, &layout, a.perl.is_some() || std::env::var("BEAD_PERL").is_ok_and(|v| !v.is_empty())) {
            return code;
        }
        let where_ = dest.describe(&layout);
        found_perl = Some(perl);
        (layout, dest.final_lib(), where_, dest.contained(), false)
    } else if a.global {
        let perl = match find_perl(a.perl.as_deref()) {
            Ok(p) => p,
            Err(code) => return code,
        };
        // as cpm -g: into an active local::lib's install base (PERL_MM_OPT / PERL_MB_OPT),
        // else into the perl's site library. Unlike cpanm, cpm has no ~/perl5 fallback.
        let base = cpm::implicit_install_base(std::env::var("PERL_MM_OPT").ok().as_deref(), std::env::var("PERL_MB_OPT").ok().as_deref());
        let r = if let Some(base) = base {
            let base = std::path::absolute(options::expand_tilde(&base)).map(|p| p.to_string_lossy().into_owned()).unwrap_or(base);
            let l = store::Layout::base(std::path::Path::new(&base), &perl.archname);
            if !l.writable() {
                eprintln!("! Can't write to {base} (the install base PERL_MM_OPT / PERL_MB_OPT give).");
                return ExitCode::from(1);
            }
            (l, Some(base.clone()), base, false, false)
        } else {
            match store::Layout::site(&perl) {
                Some(l) if l.writable() => {
                    let w = l.lib.display().to_string();
                    (l, store::test_site_dir().map(|d| d.to_string_lossy().into_owned()), w, false, false)
                }
                l => {
                    let site = l.map(|l| l.lib.display().to_string()).unwrap_or_else(|| perl.cfg("installsitelib").to_string());
                    eprintln!(
                        "! Can't write to {site} (the site library of {}).\n! Install into a directory, into a local::lib (PERL_MM_OPT), or into a perl of your own:\n!   cpm install -L DIR MODULE\n!   bead perl install 5.44 && cpm install -g --perl 5.44 MODULE",
                        perl.path.display()
                    );
                    return ExitCode::from(1);
                }
            }
        };
        found_perl = Some(perl);
        r
    } else {
        let lib = std::path::absolute(&local_lib).map(|p| p.to_string_lossy().into_owned()).unwrap_or(local_lib.clone());
        (store::Layout::base(std::path::Path::new(&lib), ""), Some(lib.clone()), lib, true, true)
    };
    let o = options::Options {
        local_lib: Some(staging.to_string_lossy().into_owned()),
        final_lib: final_lib.clone(),
        store_install: true,
        self_contained,
        pod2man: false,
        notest: a.no_test || !a.test,
        force: a.force,
        // bead lib install takes -f too (cpm's front end prints cpm's own lines)
        force_flag: true,
        skip_installed: !(a.force || a.reinstall),
        rebuild: a.reinstall && !x.reinstall_from_builds,
        jobs: a.jobs.map(|j| j.max(1)).unwrap_or_else(|| options::Options::default().jobs),
        mirrors: a.mirror,
        mirror_only: a.mirror_only,
        indexes: x.indexes.take(),
        resolvers,
        install_types: rels.iter().map(|r| r.to_string()).collect(),
        features: a.features.iter().map(|f| (f.clone(), true)).chain(a.all_features.then(|| ("__all".to_string(), true))).collect(),
        // the perl found above is the one; the engine looks only for cpm's -L
        perl: if found_perl.is_some() { None } else { a.perl },
        verbose: a.verbose,
        quiet: a.quiet,
        // bead lib install: the main CLI's output (the status line, a summary)
        ui: if lib_dest.is_some() { event::Ui::MainCli } else { event::Ui::Compat },
        argv: a.targets,
        dev_release: x.dev,
        pure_perl: x.pure_perl,
        replace_compiled: x.pure_perl && x.pure_perl_check,
        cascade_search: x.cascade,
        metadb_newest_first: true,
        quiet_satisfied_targets: x.quiet_satisfied_targets,
        ..Default::default()
    };
    let mut o = o;
    o.configure_timeout = x.configure_timeout;
    o.build_timeout = x.build_timeout;
    o.test_timeout = x.test_timeout;
    if x.man_pages {
        o.pod2man = true;
    }
    o.keep_satisfying_targets = x.keep_satisfying_targets;
    o.dev_modules = x.dev_modules;
    let o_target = x.target_perl.clone();
    o.target_perl = x.target_perl;
    if x.no_static_install {
        o.static_install = false;
    }
    let settings = o.settings.clone();
    let engine = match engine::Engine::new(o, engine::Paths { home, cache_dir: cache_dir(), perl: found_perl }) {
        Ok(mut e) => {
            if let Some(idx) = x.pins {
                e.set_local_index("cpanfile.snapshot", idx);
            }
            if let Some(idx) = x.resolver_pins {
                e.set_pins_index(idx);
            }
            if let Some(cf) = x.cpanfile {
                e.set_cpanfile_options(cf);
            }
            e
        }
        Err(e) => {
            fatal(format!("{e:#}"));
            return ExitCode::from(1);
        }
    };
    // against the perl the dists are for: --target-perl's, else this one (PER-116)
    if let Some(want) = &x.perl_req
        && !engine::satisfy_version(engine.requirement_perl_version(), want)
    {
        match &o_target {
            Some(t) => fatal(format!("This needs perl {want}, but the target perl is {t}")),
            None => fatal(format!("This needs perl {}, but {} is {}", want, engine.perl().path.display(), engine.perl().version)),
        }
        return ExitCode::from(1);
    }
    if let Some(note) = &x.nothing_to_install {
        eprintln!("{note}");
        return ExitCode::SUCCESS;
    }
    let report = engine.execute();
    trace::mark(|| "engine done".into());
    let ok = report.ok();
    // cpm's output (src/event/cpm.rs): no log tails; after a failure, where build.log is
    let cpm = event::cpm::mode().is_some();
    if cpm {
        let _ = log::take_failures();
    } else if ok && !a.show_logs {
        // the targets installed: a failure on the way didn't matter, so its log tail isn't news
        let _ = log::take_failures();
    } else if !a.verbose {
        log::print_failures(if a.show_logs { Some(true) } else if a.no_show_logs { Some(false) } else { None }, &settings);
    }
    // bead lib install: after the steps' own lines, which targets the failure stopped
    if lib_install && !ok {
        let failed: Vec<&str> = report.roots.iter().filter(|(_, o)| !o.ok()).map(|(t, _)| t.as_str()).collect();
        print_error(format!("couldn't install {}", failed.join(", ")));
    }
    let mut loaded = vec![];
    for p in engine.artifacts() {
        match store::Artifact::load(&p) {
            Ok(a) => loaded.push(a),
            Err(e) => {
                fatal(format!("Can't read the artifact {}: {}", p.display(), e));
                return ExitCode::from(1);
            }
        }
    }
    // a pure-Perl `bead lib install`: a build that compiled XS anyway, built now or reused,
    // is said, and installs as it is
    if x.pure_perl && x.pure_perl_check {
        store::warn_compiled(&loaded.iter().collect::<Vec<_>>(), engine.perl().cfg("dlext"));
    }
    // what's installed is a closure of the run's graph: the targets and what they need at
    // run time. Configure/build-only (and misdeclared test) dependencies stay out; a
    // requirement no build of the run provides is satisfied elsewhere (core, or installed)
    let graph = engine.graph(&report);
    let by_path: std::collections::HashMap<&std::path::Path, &store::Artifact> = loaded.iter().map(|a| (a.path.as_path(), a)).collect();
    let node = |i: usize| by_path[graph.nodes[i].0.as_path()];
    let mut by_pkg: std::collections::HashMap<&str, usize> = Default::default();
    for i in 0..graph.nodes.len() {
        for k in node(i).provides().keys() {
            by_pkg.entry(k.as_str()).or_insert(i);
        }
    }
    let provider = |m: &str| by_pkg.get(m).copied();
    let nodes: Vec<usize> = if x.final_install_all { (0..graph.nodes.len()).collect() } else { graph.runtime_closure(|_| true, provider) };
    // the builds in an order that doesn't depend on which finished first: the first of two
    // dists that install the same file wins (Carton #293)
    let nodes = graph.walk_order(&nodes, provider);
    let closure: Vec<&store::Artifact> = nodes.iter().map(|&i| node(i)).collect();
    trace::mark(|| format!("closure: {} of {} dists ({} with edges)", closure.len(), loaded.len(), graph.edges.iter().filter(|e| !e.is_empty()).count()));
    let layout = if rebase { store::Layout::base(std::path::Path::new(final_lib.as_deref().unwrap_or_default()), &engine.perl().archname) } else { layout };
    let lib_perl = lib_dest.as_ref().map(|_| engine.perl().clone());
    let perl_path = engine.perl().path.clone();
    let job = |a: &store::Artifact, meta_only: bool| store::Rollout { dir: a.path.clone(), packlist: Some(store::packlist_path(a, &layout)), meta: Some(store::meta_dir(a, &layout)), meta_only };
    // bead lib install: what each dist's .packlist lists there now, for what its new install
    // leaves behind in the arch directory (`drop_left_behind`)
    let before: Vec<Vec<std::path::PathBuf>> = if lib_dest.is_some() { closure.iter().map(|a| libs::read_packlist(&store::packlist_path(a, &layout))).collect() } else { vec![] };
    let results: Vec<(&store::Artifact, anyhow::Result<Vec<std::path::PathBuf>>)> = if x.use_install_command {
        // one at a time, dependencies first, as cpanm installs; then the install record, as
        // cpm does after a real install. A build with no Makefile or Build (a static
        // install) is copied.
        let base = lib_dest.as_ref().and_then(|d| d.final_lib()).map(std::path::PathBuf::from);
        let order = graph.runtime_order(&nodes, provider);
        // each install overwrites what an earlier one wrote: the last one's copy is used
        let dirs: Vec<&std::path::Path> = order.iter().map(|&i| node(i).path.as_path()).collect();
        let manifests: Vec<store::Manifest> = dirs.iter().map(|d| store::Manifest::load(d).unwrap_or_default()).collect();
        store::warn_clashes(&dirs, &manifests, true);
        order
            .into_iter()
            .map(|i| {
                let a = node(i);
                let r = match engine.install_command(&a.path, base.as_deref()) {
                    Ok(true) => {
                        let files = libs::read_packlist(&store::packlist_path(a, &layout));
                        store::relink_installed(&a.path, &layout, &files);
                        store::rollout_all(&perl_path, &[job(a, true)], &layout, &settings).pop().unwrap_or_else(|| Ok(vec![])).map(|_| files)
                    }
                    Ok(false) => store::rollout_all(&perl_path, &[job(a, false)], &layout, &settings).pop().unwrap_or_else(|| Ok(vec![])),
                    Err(e) => Err(anyhow::anyhow!(e)),
                };
                (a, r)
            })
            .collect()
    } else {
        let jobs: Vec<store::Rollout> = closure.iter().map(|a| job(a, false)).collect();
        closure.iter().copied().zip(store::rollout_all(&perl_path, &jobs, &layout, &settings)).collect()
    };
    drop(engine);
    let _ = std::fs::remove_dir_all(&staging);
    let mut failed = 0;
    let mut installed = vec![];
    for (a, r) in results {
        match r {
            Ok(files) => {
                if let Some(i) = closure.iter().position(|c| std::ptr::eq(*c, a))
                    && let Some(old) = before.get(i)
                {
                    drop_left_behind(old, &files, &layout);
                }
                installed.push((a, files))
            }
            Err(e) => {
                if cpm {
                    event::cpm::install_failed(&a.distname());
                }
                fatal(format!("{} {} into {} failed: {}", if lib_install { "installing" } else { "Installing" }, a.distname(), where_, e));
                failed += 1;
            }
        }
    }
    let failed_any = failed > 0;
    trace::mark(|| "installed".into());
    let kept = loaded.len().saturating_sub(closure.len());
    if cpm {
        // cpm's: the install phase's lines, the failures again and the count; or that the
        // project's requirements were all there already
        if x.quiet_satisfied_targets && ok && !failed_any && closure.is_empty() && report.roots.iter().all(|(_, o)| matches!(o, engine::DepOutcome::Satisfied)) {
            eprintln!("All requirements are satisfied.");
            return ExitCode::SUCCESS;
        }
        if !installed.is_empty() {
            let dists: Vec<(String, Vec<std::path::PathBuf>)> = installed.iter().map(|(a, files)| (a.distname(), files.clone())).collect();
            event::report(false, event::Ui::Compat, &event::Event::RolledOut { into: std::path::Path::new(&where_), dists: &dists, lines: event::RolloutLines::Nothing });
        }
        event::report(false, event::Ui::Compat, &event::Event::Installed { n: installed.len(), into: &where_, kept, perl: None, pure_perl: false });
        if !ok || failed_any || event::cpm::any_failed() {
            event::cpm::after_failure(&bead_home().join("build.log"), a.show_logs);
        }
    } else {
        // the dists that went in, not those that were to (PER-205)
        if !installed.is_empty() {
            let version = lib_perl.as_ref().map(|p| p.cfg("version"));
            event::report(a.verbose, if lib_dest.is_some() { event::Ui::MainCli } else { event::Ui::Compat }, &event::Event::Installed { n: installed.len(), into: &where_, kept, perl: version, pure_perl: x.pure_perl && x.pure_perl_check });
        }
        if failed_any {
            fatal(format!("{} of {} failed to install into {}", failed, if closure.len() == 1 { "1 dist".to_string() } else { format!("{} dists", closure.len()) }, where_));
        }
    }
    if let (Some(dest), Some(perl)) = (&lib_dest, &lib_perl) {
        libs::finish(dest, perl, &layout, &installed);
    }
    if ok && !failed_any { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

/// After a dist's install into a lib: the files its earlier install there wrote in the arch
/// directory that this one didn't are removed. A compiled install's modules are there, and
/// they'd stand in front of a pure-Perl one's in lib/perl5 (and its extension with them).
fn drop_left_behind(old: &[std::path::PathBuf], new: &[std::path::PathBuf], layout: &store::Layout) {
    let new: std::collections::HashSet<&std::path::Path> = new.iter().map(|p| p.as_path()).collect();
    for f in old {
        if f.starts_with(&layout.arch) && !new.contains(f.as_path()) && f.file_name().is_some_and(|n| n != ".packlist") && f.is_file() {
            let _ = std::fs::remove_file(f);
        }
    }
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
/// them: only those starting with one of bead's own message openings, which no interpolated
/// value can look like (an apostrophe, or more than one word: a module may be named `Run` or
/// `No`). Their trailing full stop is dropped where they're written (`full_stop`): one here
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

/// The full stop that ends an error message the main CLI shares with the front ends: theirs
/// keep it, the main CLI's style has none
pub(crate) fn full_stop() -> &'static str {
    if in_front_end() { "." } else { "" }
}

/// Print a fatal error of the main CLI ([`error_text`]) on stderr
pub(crate) fn print_error(msg: impl std::fmt::Display) {
    eprint!("{}", error_text(&msg.to_string()));
}

fn main() -> ExitCode {
    // `bead install | head` ends quietly, as a Unix tool does, instead of panicking on
    // a closed stdout. Sockets are unaffected: std sends with MSG_NOSIGNAL / SO_NOSIGPIPE.
    // SAFETY: called first, before any thread starts.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    absolute_home_vars();
    trace::start();
    let code = real_main();
    trace::report();
    code
}

fn real_main() -> ExitCode {
    trace::mark(|| "main".into());
    indexes::remember_cwd();
    runner::install_signal_handlers();
    let argv: Vec<String> = std::env::args().collect();
    let prog = argv.first().map(|a| a.rsplit('/').next().unwrap_or(a).to_string()).unwrap_or_default();
    // `bead -q install`: the output level goes with the command, as `bead install -q`
    let argv = if front_end_prog(&prog) { argv } else { hoist_verbosity(argv) };
    // the index options first: `-i --cooldown 7d` is a missing index, not `-i --cooldown`'s
    // value taken away from under it
    let argv = match take_indexes(argv, &prog) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    let checks = checks_cooldown(&argv, &prog);
    let argv = match take_cooldown(argv, &prog) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    // a bad BEAD_COOLDOWN fails here, not when the first release is looked up (PER-202);
    // bead.toml's is checked once it's read (enter_project)
    if checks && let Err(e) = settings::Settings::env().check() {
        print_error(&e);
        return ExitCode::from(2);
    }
    // BEAD_MIRROR and BEAD_MIRROR_ONLY: gone, said as such where they'd have counted (PER-239)
    let front_end = |p: &str| matches!(p, "cpanm" | "cpm" | "carmel" | "carton");
    let front_end = front_end(&prog) || argv.get(1).is_some_and(|c| front_end(c));
    FRONT_END.store(front_end, std::sync::atomic::Ordering::Relaxed);
    if (checks || front_end || argv.get(1).is_some_and(|c| matches!(c.as_str(), "package" | "diff")))
        && let Err(e) = indexes::removed_settings(front_end)
    {
        print_error(&e);
        return ExitCode::from(2);
    }
    let auto = |on: bool| perls::AUTO_INSTALL.store(on, std::sync::atomic::Ordering::Relaxed);
    auto(prog != "cpanm");
    match prog.as_str() {
        "cpanm" => return cpanm_main(&argv[1..]),
        "carmel" => return carmel::main(argv[1..].to_vec()),
        "carton" => return carmel::carton::main(argv[1..].to_vec()),
        "cpm" => return cpm::main(&argv[1..]),
        _ => {}
    }
    // `bead help CMD` says what `bead CMD --help` does, for the commands with hand-written help
    // (`bead help perl install`: that command's)
    if argv.get(1).map(String::as_str) == Some("help")
        && let Some(text) = argv.get(3).filter(|_| argv[2] == "perl").and_then(|c| perls::command_help(c)).or_else(|| argv.get(2).and_then(|c| carmel::command_help(c)))
    {
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    let (argv, named) = match take_cpanfile(argv) {
        Ok(a) => a,
        Err(e) => {
            print_error(&e);
            return ExitCode::from(2);
        }
    };
    // the old deploy command; bead carmel rollout is Carmel's and stays
    if argv.get(1).map(String::as_str) == Some("rollout") || argv.get(1).map(String::as_str) == Some("help") && argv.get(2).map(String::as_str) == Some("rollout") {
        eprintln!("error: bead rollout is now `bead install --frozen --local`");
        return ExitCode::from(2);
    }
    let cli = match <Cli as clap::FromArgMatches>::from_arg_matches(&cli_command().get_matches_from(&argv)) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    // the cpanfile a project command acts on, before anything looks the project up
    let named = named.or_else(|| match &cli.command {
        Command::Install(ProjectInstallArgs { cf, .. }) => cf.cpanfile.clone(),
        Command::List { cf, .. } | Command::Audit { cf, .. } | Command::Tree { cf, .. } | Command::Show { cf, .. } | Command::Package { cf, .. } => cf.cpanfile.clone(),
        _ => None,
    });
    if let Err(e) = project_state::set_named(named.as_deref()) {
        print_error(&e);
        return ExitCode::from(2);
    }
    if matches!(cli.command, Command::Cpanm { .. } | Command::Debug { .. }) {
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
            carmel::run_from_main_cli(c, vec!["package".into()])
        }),
        Command::List { outdated, dev, .. } => in_project("list", true, |c| {
            let mut a = vec!["list".to_string()];
            if outdated {
                a.push("--outdated".into());
            }
            if dev {
                a.push("--dev".into());
            }
            carmel::run_from_main_cli(c, a)
        }),
        Command::Audit { json, offline, fix, force, test, no_test, .. } => in_project("audit", true, |c| {
            let c = with_test(c, if test { Some(true) } else if no_test { Some(false) } else { None }, None);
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
            if offline {
                a.push("--offline".into());
            }
            carmel::run_from_main_cli(c, a)
        }),
        Command::TestDeps { args } if is_help(&args) => print_help("test-deps"),
        Command::Diff { args } if is_help(&args) => print_help("diff"),
        Command::TestDeps { args } => in_project("test-deps", true, |c| carmel::run_from_main_cli(c, std::iter::once("test-deps".to_string()).chain(args).collect())),
        Command::Diff { args } => {
            let two_files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
            let args = absolute_diff_files(args);
            let argv = std::iter::once("diff".to_string()).chain(args).collect();
            // two snapshot files need no project
            if two_files && find_project().is_none() {
                return carmel::run_from_main_cli(Ctx::default(), argv);
            }
            in_project("diff", true, |c| carmel::run_from_main_cli(c, argv))
        }
        Command::Tree { module, invert, .. } => in_project("tree", true, |c| {
            let mut a = vec!["tree".to_string()];
            a.extend(module);
            if invert {
                a.push("--invert".into());
            }
            carmel::run_from_main_cli(c, a)
        }),
        Command::Show { module, .. } => in_project("show", true, |c| carmel::run_from_main_cli(c, vec!["show".into(), module])),
        Command::Add { args } if is_help(&args) => carmel::run_from_main_cli(Ctx::default(), vec!["add".into(), "--help".into()]),
        Command::Remove { args } if is_help(&args) => carmel::run_from_main_cli(Ctx::default(), vec!["remove".into(), "--help".into()]),
        Command::Update { args } if is_help(&args) => carmel::run_from_main_cli(Ctx::default(), vec!["update".into(), "--help".into()]),
        Command::Add { args } => {
            let (args, test) = take_test(args, false);
            let (args, pp) = take_pure_perl(args);
            add_main(args, test, pp)
        }
        Command::Remove { args } => {
            let (args, test) = take_test(args, true);
            let (args, pp) = take_pure_perl(args);
            in_project("remove", true, |c| carmel::run_from_main_cli(with_test(c, test, pp), std::iter::once("remove".to_string()).chain(args).collect()))
        }
        Command::Update { args } => {
            let (args, test) = take_test(args, true);
            let (args, pp) = take_pure_perl(args);
            in_project("update", true, |c| carmel::run_from_main_cli(with_test(c, test, pp), std::iter::once("update".to_string()).chain(args).collect()))
        }
        Command::Exec { args } if is_help(&args) => print_help("exec"),
        Command::Run { args } if run_is_help(&args) => print_help("run"),
        Command::Exec { args } => in_project("exec", false, |c| carmel::run_from_main_cli(c, std::iter::once("exec".to_string()).chain(args.into_iter().skip_while(|a| a == "--")).collect())),
        Command::Run { args } => {
            let r = match script::parse(args) {
                Ok(r) => r,
                Err(e) => {
                    print_error(&e);
                    return ExitCode::from(2);
                }
            };
            script::set_run_verbosity(&r);
            // the script's own environment, as uv run gives a script with inline metadata (PER-72)
            let block = r.rest.first().filter(|t| std::path::Path::new(t).is_file()).and_then(|t| std::fs::read(t).ok()).and_then(|b| script::inline_block(&String::from_utf8_lossy(&b)));
            // --cpanfile names the project's environment: a script's own isn't it (--with adds
            // to the project's)
            if project_state::named_by_arg() && r.script {
                eprintln!("error: bead run --cpanfile runs with a project's cpanfile; --script makes a script's own environment");
                return ExitCode::from(2);
            }
            let block = block.filter(|_| !project_state::named_by_arg());
            // `bead run ./tool` for a `#!/usr/bin/env -S bead run --script` tool: as its #! runs it
            let mut r = r;
            if !project_state::named_by_arg() && r.rest.first().and_then(|t| script::bead_shebang(std::path::Path::new(t))) == Some(true) {
                r.script = true;
            }
            if script::wanted(&r, block.as_deref(), find_project().is_some()) {
                if r.frozen {
                    eprintln!("error: bead run --frozen is for a project's cpanfile.snapshot, not a script's own modules");
                    return ExitCode::from(2);
                }
                project_state::ignore_named();
                return script::run(r, block);
            }
            let ctx = match enter_project("run", false) {
                Ok(c) => with_test(c, r.test, None),
                Err(code) => return code,
            };
            // a pinned perl that isn't installed fails before the install, as exec does
            if let Err(e) = perls::check_pin(Some(&ctx)) {
                print_error(&e);
                return ExitCode::from(1);
            }
            // the project installed first when it's out of date; exec never installs (PER-136)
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
            carmel::run_from_main_cli(ctx, ["exec".to_string()].into_iter().chain(perl).chain(r.rest).collect())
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
        Command::Cpanm { args } => cpanm_main(&args),
        Command::Carmel { args } => carmel::main(args),
        Command::Carton { args } => carmel::carton::main(args),
        Command::Cpm { args } => cpm::main(&args),
        Command::Debug { args } => debug_main(&args),
    }
}

fn debug_main(args: &[String]) -> ExitCode {
    match args.first().map(|s| s.as_str()) {
        // bead debug cpanfile FILE: evaluate and dump as JSON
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
            if let Some(p) = carmel::find_build(module, req) {
                println!("{}", p.display());
            }
            ExitCode::SUCCESS
        }
        // bead debug provides DIR...: the provides bead records for a built dist dir, from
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
        // bead debug static-version: "FILE<TAB>PACKAGE" lines on stdin, each printed back with
        // how bead reads that package's $VERSION without perl: the version, "undef" (none set),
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
        // bead debug distname: PAUSE paths on stdin, each printed back with cpanid, filename,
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
        // bead debug meta FILE...: each META/MYMETA file as bead reads it, one JSON line (the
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
        // bead debug clean-req: each stdin line (a META prereq version) as CPAN::Meta's
        // Converter cleans it, for comparing with CPAN::Meta::Requirements
        Some("clean-req") => {
            for l in std::io::stdin().lines().map_while(Result::ok) {
                let mut p = meta::Prereqs::default();
                p.add_version_map("runtime", "requires", &serde_json::json!({"M": l}));
                println!("{}\t{}", l, p.get("runtime", "requires").and_then(|m| m.get("M")).cloned().unwrap_or_default());
            }
            ExitCode::SUCCESS
        }
        // bead debug yaml FILE...: each YAML file as bead reads it (META.yml), as one JSON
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
        // bead debug static-build DIR...: build blib in each dist dir as a static install
        // does, man pages included, with the perl on $PATH (tests/static-build-diff)
        // bead debug audit-match FILE: each release version of each dist in a CPANSA release
        // file, with the advisories bead finds for it (tests/audit-diff)
        Some("audit-match") => match args.get(1).map(|f| audit::debug_match(&std::path::PathBuf::from(f))) {
            Some(Ok(())) => ExitCode::SUCCESS,
            Some(Err(e)) => {
                eprintln!("{e:#}");
                ExitCode::from(1)
            }
            None => {
                eprintln!("Usage: bead debug audit-match FILE");
                ExitCode::from(2)
            }
        },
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
        Some("static") => {
            for d in &args[1..] {
                println!("{}\t{}", d, static_install::explain(std::path::Path::new(d)));
            }
            ExitCode::SUCCESS
        }
        // bead debug version [--accepts]: for tests/version-diff. Reads lines on stdin and
        // prints each with how bead reads it: a version's components ("1.2.3", trailing
        // zeros dropped) or "INVALID"; with --accepts, "REQ<TAB>VERSION" lines get 1, 0 or
        // "ERR" (a requirement bead can't parse)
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
        // bead debug snapshot FILE: parse and re-emit (round-trip check)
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

const CPANM_USAGE: &str = "Usage: cpanm [options] Module [...]\n\nTry `cpanm --help` or `man cpanm` for more options.\n";

const CPANM_HELP: &str = r#"Usage: cpanm [options] Module [...]

Options:
  -v,--verbose              Turns on chatty output
  -q,--quiet                Turns off the most output
  --interactive             Turns on interactive configure (required for Task:: modules)
  -f,--force                force install
  -n,--notest               Do not run unit tests
  --test-only               Run tests only, do not install
  -S,--sudo                 sudo to run install commands
  --installdeps             Only install dependencies (build, test and runtime; not develop)
  --showdeps                Only display direct dependencies
  --reinstall               Reinstall the distribution even if you already have the latest version installed
  --mirror                  Specify the base URL for the mirror (e.g. http://cpan.cpantesters.org/)
  --mirror-only             Use the mirror's index file instead of the CPAN Meta DB
  -M,--from                 Use only this mirror base URL and its index file
  --prompt                  Prompt when configure/build/test fails
  -l,--local-lib            Specify the install base to install modules
  -L,--local-lib-contained  Specify the install base to install all non-core modules
  --perl                    perl to install for: a path, or an installed perl's version (bead extension)
  --self-contained          Install all non-core modules, even if they're already installed.
  --auto-cleanup            Number of days that cpanm's work directories expire in. Defaults to 7
  -j,--jobs                 Number of parallel build jobs (bead extension)

Commands:
  --self-upgrade            upgrades itself
  --info                    Displays distribution info on CPAN
  --look                    Opens the distribution with your SHELL
  -U,--uninstall            Uninstalls the modules (EXPERIMENTAL)
  -V,--version              Displays software version

Examples:

  cpanm Test::More                                          # install Test::More
  cpanm MIYAGAWA/Plack-0.99_05.tar.gz                       # full distribution path
  cpanm http://example.org/LDS/CGI.pm-3.20.tar.gz           # install from URL
  cpanm ~/dists/MyCompany-Enterprise-1.00.tar.gz            # install from a local file
  cpanm --interactive Task::Kensho                          # Configure interactively
  cpanm .                                                   # install from local directory
  cpanm --installdeps .                                     # install the build/test/runtime deps for the current directory
  cpanm -L extlib Plack                                     # install Plack and all non-core deps into extlib
  cpanm --mirror http://cpan.cpantesters.org/ DBI           # use the fast-syncing mirror
  cpanm --from https://cpan.metacpan.org/ Plack             # use only the HTTPS mirror
"#;

/// `bead run X`: X goes to the project's perl when it's a perl switch (-e, -MFoo), a .pl or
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
        assert_eq!(error_text("! Can't write to x.\n! Install elsewhere:\n!   bead lib install -l ~/perl5 M"), "error: can't write to x.\nInstall elsewhere:\n  bead lib install -l ~/perl5 M\n");
        assert_eq!(error_text("needs a project.\n\n  bead init\n"), "error: needs a project.\n\n  bead init\n");
        // lower case after `error: `, for bead's own openings only: never a name
        assert_eq!(error_text("Can't find a module named 'Foo' in the cpanfile dependencies\n"), "error: can't find a module named 'Foo' in the cpanfile dependencies\n");
        assert_eq!(error_text("The cpanfile has no feature 'x'"), "error: the cpanfile has no feature 'x'\n");
        assert_eq!(error_text("Run is given more than once: give one requirement for it"), "error: Run is given more than once: give one requirement for it\n");
        assert_eq!(error_text("No isn't on CPAN"), "error: No isn't on CPAN\n");
        assert_eq!(error_text("No::Such isn't on CPAN"), "error: No::Such isn't on CPAN\n");
        // a full stop that may be a value's is kept
        assert_eq!(error_text("cpanfile: syntax error at cpanfile line 3."), "error: cpanfile: syntax error at cpanfile line 3.\n");
        assert_eq!(error_text("error: A failed\nerror: Can't B\n"), "error: A failed\nerror: can't B\n");
        assert_eq!(error_text("error: A failed\nerror: B failed\n"), "error: A failed\nerror: B failed\n");
        assert_eq!(error_text("Usage: bead remove MODULE...\n"), "Usage: bead remove MODULE...\n");
    }

    #[test]
    fn home_vars_absolute_and_empty_unset() {
        use std::ffi::OsStr;
        let cwd = std::path::Path::new("/start");
        assert_eq!(super::home_var_value(OsStr::new(""), Some(cwd)), None);
        assert_eq!(super::home_var_value(OsStr::new("relhome"), Some(cwd)).unwrap(), "/start/relhome");
        assert_eq!(super::home_var_value(OsStr::new("./a/../b"), Some(cwd)).unwrap(), "/start/./a/../b");
        assert_eq!(super::home_var_value(OsStr::new("/abs/home"), Some(cwd)).unwrap(), "/abs/home");
    }

    #[test]
    fn verbosity_before_the_command() {
        let h = |args: &[&str]| super::hoist_verbosity(std::iter::once("bead").chain(args.iter().copied()).map(String::from).collect())[1..].join(" ");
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
        let opts = ["--test", "--develop", "--dev", "--build", "--configure", "--phase", "--ref"];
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
        take_cpanfile(std::iter::once("bead").chain(args.iter().copied()).map(String::from).collect()).unwrap()
    }

    #[test]
    fn test_options_taken_out() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::take_test(v(&["--no-test", "Plack"]), true), (v(&["Plack"]), Some(false)));
        assert_eq!(super::take_test(v(&["Plack", "--test"]), true), (v(&["Plack"]), Some(true)));
        assert_eq!(super::take_test(v(&["--test", "--no-test"]), true), (v(&[]), Some(false)));
        assert_eq!(super::take_test(v(&["Plack"]), true), (v(&["Plack"]), None));
        // bead add's --test is the test phase
        assert_eq!(super::take_test(v(&["--test", "--no-test", "Test::Fatal"]), false), (v(&["--test", "Test::Fatal"]), Some(false)));
        // after --, they're not bead's
        assert_eq!(super::take_test(v(&["--", "--no-test"]), true), (v(&["--", "--no-test"]), None));
        // bead run's, among its own options, leave --cpanfile after them to bead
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
        assert_eq!(take(&["add", "Foo", "--cpanfile", "c.dev"]), (v(&["bead", "add", "Foo"]), Some("c.dev".into())));
        assert_eq!(take(&["update", "--cpanfile=c.dev"]), (v(&["bead", "update"]), Some("c.dev".into())));
        // after --, and after exec's command, it's the command's
        assert_eq!(take(&["diff", "--", "--cpanfile", "x"]), (v(&["bead", "diff", "--", "--cpanfile", "x"]), None));
        assert_eq!(take(&["exec", "--cpanfile", "c.dev", "perl", "--cpanfile", "x"]), (v(&["bead", "exec", "perl", "--cpanfile", "x"]), Some("c.dev".into())));
        assert_eq!(take(&["exec", "prove", "--cpanfile", "x"]).1, None);
        // run: among its own options, not after the script or perl's switches
        assert_eq!(take(&["run", "--with", "Foo", "--cpanfile", "c.dev", "x.pl"]), (v(&["bead", "run", "--with", "Foo", "x.pl"]), Some("c.dev".into())));
        assert_eq!(take(&["run", "-e", "1", "--cpanfile", "x"]).1, None);
        // the commands clap parses keep it
        assert_eq!(take(&["install", "--cpanfile", "c.dev"]).1, None);
        assert!(take_cpanfile(vec!["bead".into(), "add".into(), "--cpanfile".into()]).is_err());
    }
}
