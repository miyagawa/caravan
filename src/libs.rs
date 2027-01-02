//! `caravan lib`: modules outside a project, installed into a perl's site library or a
//! local::lib. Builds come from the artifact repository through `install_with`; the
//! destination sets the policy: which perl, where the modules go, what counts as installed
//! already, and what happens when that place isn't writable.
//! `lib list` and `lib uninstall` read the .packlist and `.meta/<dist>/install.json` records
//! an install leaves in the destination.

use crate::perl::Perl;
use crate::store::{self, Layout};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

#[derive(clap::Subcommand)]
pub(crate) enum LibCommand {
    /// Install modules and their dependencies into a perl's site library or a local::lib
    #[command(long_about = crate::help::LIB_INSTALL_LONG, after_long_help = crate::help::LIB_INSTALL_EXAMPLES)]
    Install(LibInstallArgs),
    /// Install a checkout's dependencies, from its cpanfile, or its Makefile.PL or Build.PL
    #[command(long_about = crate::help::LIB_INSTALLDEPS_LONG, after_long_help = crate::help::LIB_INSTALLDEPS_EXAMPLES)]
    Installdeps(LibInstalldepsArgs),
    /// Describe the release of a module that caravan lib install would pick, and what's installed
    #[command(long_about = crate::help::LIB_INFO_LONG, after_long_help = crate::help::LIB_INFO_EXAMPLES)]
    Info(LibInfoArgs),
    /// List the distributions installed in a perl's site library or a local::lib
    #[command(long_about = crate::help::LIB_LIST_LONG)]
    List(LibWhere),
    /// Unpack a module's latest release in a work directory and open a shell there
    #[command(long_about = crate::help::LIB_LOOK_LONG, after_long_help = crate::help::LIB_LOOK_EXAMPLES)]
    Look(LibLookArgs),
    /// Remove distributions from a perl's site library or a local::lib
    #[command(long_about = crate::help::LIB_UNINSTALL_LONG, after_long_help = crate::help::LIB_UNINSTALL_EXAMPLES)]
    Uninstall {
        #[command(flatten)]
        at: LibWhere,
        /// List the files that would be removed, and remove nothing
        #[arg(short = 'n', long)]
        dry_run: bool,
        /// Modules (Plack::Request) or distributions (Plack) to remove
        #[arg(required = true, value_name = "MODULE")]
        modules: Vec<String>,
    },
}

#[derive(clap::Args)]
pub(crate) struct LibWhere {
    /// The local::lib DIR, instead of the perl's site library
    #[arg(short = 'l', long = "local-lib", visible_short_alias = 'L', alias = "local-lib-contained", value_name = "DIR")]
    local_lib: Option<String>,
    /// perl whose site library to use (with -l, its archname): a version or a path
    #[arg(long, value_name = "VERSION|PATH")]
    perl: Option<String>,
}

#[derive(clap::Args)]
pub(crate) struct LibInstallArgs {
    /// Modules (Foo::Bar or Foo/Bar.pm, Foo@1.2, 'Foo>=1.0,<2') or sources: a path (./x, ../x, /x, ~/x), dist:AUTHOR/FILE, an http(s) archive URL, git+URL[#REF]; MODULE@SOURCE takes the module from one
    #[arg(required = true, value_name = "MODULE")]
    targets: Vec<String>,
    /// Install into the local::lib DIR; the perl's site library counts as installed too
    #[arg(short = 'l', long = "local-lib", value_name = "DIR", conflicts_with = "contained")]
    local_lib: Option<String>,
    /// Install into DIR with every non-core dependency; only core modules count as installed
    #[arg(short = 'L', long = "local-lib-contained", value_name = "DIR")]
    contained: Option<String>,
    /// perl to install for: a version (downloaded if needed) or a path
    #[arg(long, value_name = "VERSION|PATH")]
    perl: Option<String>,
    /// Rebuild and reinstall the targets even if they're up to date
    #[arg(long)]
    reinstall: bool,
    /// Run tests for distributions built during this install
    #[arg(long = "test", short = 't')]
    test: bool,
    /// With -t, install even if tests fail
    #[arg(short = 'f', long, requires = "test")]
    force: bool,
    /// Build this many distributions at once (default is CPU count)
    #[arg(short = 'j', long)]
    jobs: Option<usize>,
    /// Also install recommended modules
    #[arg(long)]
    with_recommends: bool,
    /// Also install suggested modules
    #[arg(long, hide_short_help = true)]
    with_suggests: bool,
    /// Enable an optional feature of the targets (repeat for more)
    #[arg(long = "feature", value_name = "NAME")]
    features: Vec<String>,
    /// Enable all optional features of the targets
    #[arg(long)]
    all_features: bool,
    /// Run each distribution's own `make install` / `./Build install`, as cpanm does, instead of copying its build
    #[arg(long, hide_short_help = true)]
    use_install_command: bool,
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
    /// Build pure-Perl, without compiled XS where a dist can, for hosts without a compiler
    #[arg(long)]
    pure_perl: bool,
    /// Take developer (TRIAL) releases too, where one is newer
    #[arg(long, hide_short_help = true)]
    dev: bool,
    /// Print what would be installed, as a tree of distributions, and install nothing (-v: with each one's requirements)
    #[arg(short = 'n', long)]
    dry_run: bool,
    #[command(flatten)]
    cooldown: crate::help::CooldownOpts,
    #[command(flatten)]
    index: crate::help::IndexOpts,
}

#[derive(clap::Args)]
pub(crate) struct LibInstalldepsArgs {
    /// The checkout, written as a path (./x, ../x, /x, ~/x)
    #[arg(value_name = "DIR", default_value = ".")]
    dir: String,
    /// Read the requirements from FILE, not from the checkout's cpanfile, Makefile.PL or Build.PL
    #[arg(long, value_name = "FILE")]
    cpanfile: Option<String>,
    /// Install into the local::lib DIR; the perl's site library counts as installed too
    #[arg(short = 'l', long = "local-lib", value_name = "DIR", conflicts_with = "contained")]
    local_lib: Option<String>,
    /// Install into DIR with every non-core dependency; only core modules count as installed
    #[arg(short = 'L', long = "local-lib-contained", value_name = "DIR")]
    contained: Option<String>,
    /// perl to install for, and to run Makefile.PL or Build.PL with: a version (downloaded if needed) or a path
    #[arg(long, value_name = "VERSION|PATH")]
    perl: Option<String>,
    /// Also install the develop requirements
    #[arg(long)]
    with_develop: bool,
    /// Run the tests of the dependencies built (the checkout's test requirements are installed either way)
    #[arg(long = "test", short = 't')]
    test: bool,
    /// With -t, install even if tests fail
    #[arg(short = 'f', long, requires = "test")]
    force: bool,
    /// Build this many distributions at once (default is CPU count)
    #[arg(short = 'j', long)]
    jobs: Option<usize>,
    /// Also install recommended modules
    #[arg(long)]
    with_recommends: bool,
    /// Also install suggested modules
    #[arg(long, hide_short_help = true)]
    with_suggests: bool,
    /// Enable an optional feature of the checkout (repeat for more)
    #[arg(long = "feature", value_name = "NAME")]
    features: Vec<String>,
    /// Enable all optional features of the checkout
    #[arg(long)]
    all_features: bool,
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
    /// Build pure-Perl, without compiled XS where a dist can, for hosts without a compiler
    #[arg(long)]
    pure_perl: bool,
    /// Take developer (TRIAL) releases too, where one is newer
    #[arg(long, hide_short_help = true)]
    dev: bool,
    #[command(flatten)]
    cooldown: crate::help::CooldownOpts,
    #[command(flatten)]
    index: crate::help::IndexOpts,
}

impl LibInstalldepsArgs {
    pub(crate) fn index(&self) -> &crate::help::IndexOpts {
        &self.index
    }

    pub(crate) fn cooldown(&self) -> &crate::help::CooldownOpts {
        &self.cooldown
    }
}

#[derive(clap::Args)]
pub(crate) struct LibLookArgs {
    /// A module (Foo::Bar or Foo/Bar.pm, Foo@1.2, 'Foo>=1.0,<2') or a source: a path (./x, ../x, /x, ~/x), dist:AUTHOR/FILE, an http(s) archive URL, git+URL[#REF]; MODULE@SOURCE takes the module from one
    #[arg(value_name = "MODULE")]
    target: String,
    /// perl to look up the release for (its version decides which releases fit)
    #[arg(long, value_name = "VERSION|PATH")]
    perl: Option<String>,
    /// Take developer (TRIAL) releases too, where one is newer
    #[arg(long)]
    dev: bool,
    /// Show each step
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(flatten)]
    cooldown: crate::help::CooldownOpts,
    #[command(flatten)]
    index: crate::help::IndexOpts,
}

#[derive(clap::Args)]
pub(crate) struct LibInfoArgs {
    /// A module (Foo::Bar or Foo/Bar.pm), with a version (Foo@1.2) or a range ('Foo>=1.0,<2')
    #[arg(value_name = "MODULE")]
    target: String,
    /// Say what the local::lib DIR has; the perl's site library counts as installed too
    #[arg(short = 'l', long = "local-lib", value_name = "DIR", conflicts_with = "contained")]
    local_lib: Option<String>,
    /// Say what DIR has, counting only DIR and core modules as installed
    #[arg(short = 'L', long = "local-lib-contained", value_name = "DIR")]
    contained: Option<String>,
    /// perl whose site library to look in (with -l or -L, its archname): a version or a path
    #[arg(long, value_name = "VERSION|PATH")]
    perl: Option<String>,
    /// Take developer (TRIAL) releases too, where one is newer
    #[arg(long, hide_short_help = true)]
    dev: bool,
    /// Read the cached index and ask no server: no release date, no cooldown
    #[arg(long, conflicts_with = "dev")]
    offline: bool,
    /// List the requirements of every phase and every package of the distribution
    #[arg(long)]
    all: bool,
    /// Print the description as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    cooldown: crate::help::CooldownOpts,
    #[command(flatten)]
    index: crate::help::IndexOpts,
}

impl LibInfoArgs {
    pub(crate) fn index(&self) -> &crate::help::IndexOpts {
        &self.index
    }

    pub(crate) fn cooldown(&self) -> &crate::help::CooldownOpts {
        &self.cooldown
    }
}

impl LibLookArgs {
    pub(crate) fn index(&self) -> &crate::help::IndexOpts {
        &self.index
    }

    pub(crate) fn cooldown(&self) -> &crate::help::CooldownOpts {
        &self.cooldown
    }
}

impl LibInstallArgs {
    pub(crate) fn index(&self) -> &crate::help::IndexOpts {
        &self.index
    }

    pub(crate) fn cooldown(&self) -> &crate::help::CooldownOpts {
        &self.cooldown
    }
}

/// Where `caravan lib` puts modules, and what besides that counts as installed
#[derive(Clone, Debug)]
pub(crate) enum Dest {
    /// the perl's site library (installsitelib and friends)
    Site,
    /// a local::lib DIR (cpanm -l): DIR and the perl's @INC count as installed
    Local(PathBuf),
    /// a local::lib DIR (cpanm -L): only DIR and core count
    Contained(PathBuf),
}

impl Dest {
    fn dir(&self) -> Option<&Path> {
        match self {
            Dest::Site => None,
            Dest::Local(d) | Dest::Contained(d) => Some(d),
        }
    }

    pub fn contained(&self) -> bool {
        matches!(self, Dest::Contained(_))
    }

    /// Its directories, for `perl`
    pub fn layout(&self, perl: &Perl) -> Option<Layout> {
        match self.dir() {
            Some(d) => Some(Layout::base(d, &perl.archname)),
            None => store::Layout::site(perl),
        }
    }

    /// The local::lib base the engine counts as installed (final_lib): DIR, or the test
    /// override's directory standing in for the site library
    pub fn final_lib(&self) -> Option<String> {
        match self.dir() {
            Some(d) => Some(d.to_string_lossy().into_owned()),
            None => store::test_site_dir().map(|d| d.to_string_lossy().into_owned()),
        }
    }

    /// How it's named in messages
    pub fn describe(&self, layout: &Layout) -> String {
        match self.dir() {
            Some(d) => d.display().to_string(),
            None => layout.lib.display().to_string(),
        }
    }
}

/// The shell's values of the variables `caravan lib` ignores, as they were before it removed them
#[derive(Default)]
struct ShellEnv {
    perl5lib: Option<String>,
    local_lib_root: Option<String>,
    /// PUREPERL_ONLY=1 / --pureperl-only was in PERL_MM_OPT / PERL_MB_OPT: as --pure-perl
    pure_perl: bool,
}

static SHELL: std::sync::OnceLock<ShellEnv> = std::sync::OnceLock::new();

/// Take PERL5LIB, PERL_MM_OPT, PERL_MB_OPT and PERL_LOCAL_LIB_ROOT out of the environment, so
/// neither the installed-module checks, the perl's @INC as caravan reads it, nor the builds see
/// another library (or install into one). Must run before any thread starts.
fn isolate_env() {
    let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let _ = SHELL.set(ShellEnv { perl5lib: get("PERL5LIB"), local_lib_root: get("PERL_LOCAL_LIB_ROOT"), pure_perl: crate::context::shell_pure_perl().is_some() });
    for k in ["PERL5LIB", "PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT"] {
        // SAFETY: `caravan lib` calls this first, while caravan has a single thread.
        unsafe { std::env::remove_var(k) };
    }
}

fn shell() -> &'static ShellEnv {
    SHELL.get_or_init(ShellEnv::default)
}

fn absolute(dir: &str) -> PathBuf {
    let d = crate::options::expand_tilde(dir);
    std::path::absolute(&d).unwrap_or_else(|_| PathBuf::from(d))
}

pub(crate) fn main(cmd: LibCommand) -> ExitCode {
    isolate_env();
    match cmd {
        LibCommand::Install(a) => install(a),
        LibCommand::Installdeps(a) => installdeps(a),
        LibCommand::Look(a) => look(a),
        LibCommand::Info(a) => {
            crate::perls::READ_ONLY.store(true, std::sync::atomic::Ordering::Relaxed);
            let dest = match (&a.local_lib, &a.contained) {
                (Some(d), _) => Dest::Local(absolute(d)),
                (None, Some(d)) => Dest::Contained(absolute(d)),
                (None, None) => Dest::Site,
            };
            crate::lib_info::run(crate::lib_info::Args { target: a.target, perl: a.perl, dest, dev: a.dev, offline: a.offline, all: a.all, json: a.json })
        }
        LibCommand::List(w) => match where_(&w).and_then(|(dest, perl)| list(&dest, &perl)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => fail(e),
        },
        LibCommand::Uninstall { at, dry_run, modules } => match where_(&at).and_then(|(dest, perl)| uninstall(&dest, &perl, &modules, dry_run)) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(e) => fail(e),
        },
    }
}

fn fail(e: anyhow::Error) -> ExitCode {
    crate::print_error(format!("{e:#}"));
    ExitCode::from(1)
}

fn where_(w: &LibWhere) -> anyhow::Result<(Dest, Perl)> {
    let perl = Perl::find_unpinned(w.perl.as_deref())?;
    let dest = match &w.local_lib {
        // list and uninstall read the lib: one that isn't there is a mistyped path, not an
        // empty lib
        Some(d) => {
            let dir = absolute(d);
            if !dir.exists() {
                anyhow::bail!("{} doesn't exist", dir.display());
            }
            if !dir.is_dir() {
                anyhow::bail!("{} isn't a directory", dir.display());
            }
            Dest::Local(dir)
        }
        None => Dest::Site,
    };
    Ok((dest, perl))
}

fn install(a: LibInstallArgs) -> ExitCode {
    let dest = match (&a.local_lib, &a.contained) {
        (Some(d), _) => Dest::Local(absolute(d)),
        (None, Some(d)) => Dest::Contained(absolute(d)),
        (None, None) => Dest::Site,
    };
    let ia = crate::lib_install::InstallArgs {
        targets: match typed_targets(&a.targets) {
            Ok(t) => t,
            Err(e) => return usage_error(&["lib", "install"], &e),
        },
        test: a.test,
        jobs: a.jobs,
        reinstall: a.reinstall,
        force: a.force,
        perl: a.perl,
        with_recommends: a.with_recommends,
        with_suggests: a.with_suggests,
        features: a.features,
        all_features: a.all_features,
        show_logs: a.show_logs,
        no_show_logs: a.no_show_logs,
        verbose: a.verbose >= 2 && !a.quiet,
        quiet: a.quiet,
        dry_run: a.dry_run,
        list_requirements: a.verbose >= 1,
        ..Default::default()
    };
    crate::event::set_verbosity(crate::event::Verbosity::from_flags(a.quiet, a.verbose));
    // none configured: www.cpan.org and the lookup services
    let indexes = Some(crate::indexes::outside_project()).filter(|s| s.is_custom());
    if let Some(s) = &indexes {
        s.trace();
    }
    warn_dev_unused(a.dev, indexes.as_ref());
    // --pure-perl, or the shell's PUREPERL_ONLY=1 / --pureperl-only, which the builds don't
    // see (isolate_env): pure-Perl builds, and a warning for one that compiled XS anyway
    let pure_perl = a.pure_perl || shell().pure_perl;
    crate::lib_install::install_with(ia, crate::lib_install::InstallExtra { dest, use_install_command: a.use_install_command, indexes, pure_perl, dev: a.dev })
}

/// What `caravan lib installdeps` installs from: the checkout, the cpanfile named, and the
/// cpanfile it reads (that one, or the checkout's). Err: a usage error's message
#[allow(clippy::type_complexity)]
fn installdeps_target(dir: &str, cpanfile: Option<&str>) -> Result<(crate::engine::Target, Option<PathBuf>, Option<PathBuf>), String> {
    let shown = dir;
    let dir = match crate::target::parse_lib(dir)? {
        crate::target::Target::Source(crate::target::Source::Dir(d)) => d,
        crate::target::Target::Module { .. } => return Err(format!("{shown} isn't a path: caravan lib installdeps takes a directory, so write it as a path, such as ./{shown} or a full path")),
        _ => return Err(format!("{shown} isn't a directory: caravan lib installdeps takes a checkout's directory, written as a path")),
    };
    let cpanfile = match cpanfile {
        Some("") => return Err("--cpanfile needs a file".into()),
        Some(f) => {
            let p = absolute(f);
            if !p.is_file() {
                return Err(format!("--cpanfile {f}: {}", if p.exists() { "it isn't a regular file" } else { "there's no such file" }));
            }
            Some(p)
        }
        None => None,
    };
    if cpanfile.is_none() && !["cpanfile", "Makefile.PL", "Build.PL"].iter().any(|f| dir.join(f).is_file()) {
        let dzil = if dir.join("dist.ini").is_file() {
            ". It's a Dist::Zilla checkout (dist.ini): run `dzil build`, then `caravan lib installdeps` in the directory it builds, or install what `dzil listdeps --missing` lists"
        } else {
            ""
        };
        return Err(format!("{shown} has no cpanfile, Makefile.PL or Build.PL{dzil}"));
    }
    let reads = cpanfile.clone().or_else(|| Some(dir.join("cpanfile")).filter(|p| p.is_file()));
    Ok((crate::engine::Target::typed(shown, crate::target::Target::Source(crate::target::Source::Dir(dir))), cpanfile, reads))
}

/// `caravan lib installdeps`: the checkout's requirements (its cpanfile, or the MYMETA its
/// Makefile.PL or Build.PL writes) installed into the lib, as `cpanm --installdeps .` does, and
/// not the checkout itself
fn installdeps(a: LibInstalldepsArgs) -> ExitCode {
    let (target, cpanfile, reads) = match installdeps_target(&a.dir, a.cpanfile.as_deref()) {
        Ok(t) => t,
        Err(e) => return usage_error(&["lib", "installdeps"], &e),
    };
    let dest = match (&a.local_lib, &a.contained) {
        (Some(d), _) => Dest::Local(absolute(d)),
        (None, Some(d)) => Dest::Contained(absolute(d)),
        (None, None) => Dest::Site,
    };
    let ia = crate::lib_install::InstallArgs {
        targets: vec![target],
        installdeps: true,
        cpanfile,
        with_develop: a.with_develop,
        test: a.test,
        jobs: a.jobs,
        force: a.force,
        perl: a.perl,
        with_recommends: a.with_recommends,
        with_suggests: a.with_suggests,
        features: a.features,
        all_features: a.all_features,
        show_logs: a.show_logs,
        no_show_logs: a.no_show_logs,
        verbose: a.verbose >= 2 && !a.quiet,
        quiet: a.quiet,
        ..Default::default()
    };
    crate::event::set_verbosity(crate::event::Verbosity::from_flags(a.quiet, a.verbose));
    // the command line's and the environment's indexes, then the cpanfile's `mirror` lines and
    // the indexes its modules name, as a project install takes them (but not caravan.toml's,
    // which no caravan lib command reads). A cpanfile that doesn't load fails in the install.
    let cf = reads.and_then(|p| crate::cpanfile::CpanFile::load(&p, None).ok().and_then(|mut cf| cf.absolute_mirrors(&p).ok().map(|()| cf)));
    let indexes = match cf {
        Some(cf) => match crate::indexes::for_run(Some(&cf), None) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => crate::indexes::outside_project(),
    };
    let indexes = Some(indexes).filter(|s| s.is_custom());
    if let Some(s) = &indexes {
        s.trace();
    }
    warn_dev_unused(a.dev, indexes.as_ref());
    let pure_perl = a.pure_perl || shell().pure_perl;
    crate::lib_install::install_with(ia, crate::lib_install::InstallExtra { dest, use_install_command: false, indexes, pure_perl, dev: a.dev })
}

/// `caravan lib look`: the engine's look (cpanm --look) for one target, with the perl, the
/// indexes and --dev as `lib install` takes them
fn look(a: LibLookArgs) -> ExitCode {
    let ia = crate::lib_install::InstallArgs {
        targets: match typed_targets(std::slice::from_ref(&a.target)) {
            Ok(t) => t,
            Err(e) => return usage_error(&["lib", "look"], &e),
        },
        perl: a.perl,
        verbose: a.verbose >= 2,
        look: true,
        ..Default::default()
    };
    crate::event::set_verbosity(crate::event::Verbosity::from_flags(false, a.verbose));
    let indexes = Some(crate::indexes::outside_project()).filter(|s| s.is_custom());
    warn_dev_unused(a.dev, indexes.as_ref());
    crate::lib_install::install_with(ia, crate::lib_install::InstallExtra { dest: Dest::Site, use_install_command: false, indexes, pure_perl: false, dev: a.dev })
}

/// `--dev` takes developer releases from MetaCPAN, which a default index other than public
/// CPAN (`--default-index`, CARAVAN_DEFAULT_INDEX, caravan.toml) leaves out: say it does nothing,
/// as cpanm does for --mirror-only (cpanminus #340)
fn warn_dev_unused(dev: bool, indexes: Option<&crate::indexes::IndexSet>) {
    if dev && indexes.is_some_and(|s| s.replaces_cpan()) && !crate::event::errors_only() {
        eprintln!("! --dev has no effect with --default-index: developer releases are looked up on MetaCPAN, which the default index replaces");
    }
}

/// The arguments, read by the main CLI's grammar (`crate::target::parse_lib`): modules and
/// typed sources, each on its own
fn typed_targets(args: &[String]) -> Result<Vec<crate::engine::Target>, String> {
    args.iter().map(|a| crate::target::parse_lib(a).map(|t| crate::engine::Target::typed(a, t))).collect()
}

/// A usage error, as clap prints one (exit 2)
fn usage_error(path: &[&str], msg: &str) -> ExitCode {
    eprintln!("error: {msg}\n\n{}\n\nFor more information, try '--help'.", crate::help::usage(path));
    ExitCode::from(2)
}

/// Before building: say which perl and where, and refuse what caravan lib won't do. `Err`: the
/// exit code to stop with.
pub(crate) fn preflight(dest: &Dest, perl: &Perl, layout: &Layout, explicit_perl: bool, install_nothing: bool) -> Result<(), ExitCode> {
    let where_ = dest.describe(layout);
    if let Some(dir) = dest.dir() {
        for mark in [".caravan-rollout", ".carmel"] {
            if dir.join(mark).exists() {
                crate::print_error(format!("{} is a project's local::lib copy ({mark}): the project's next `caravan install` or rollout\nreplaces it, and what caravan lib adds would be lost. Pick another directory.", dir.display()));
                return Err(ExitCode::from(2));
            }
        }
    }
    if crate::platform::is_root() {
        let home = crate::caravan_home();
        let owner = std::fs::metadata(&home).ok().map(|m| crate::platform::owned_by_root(&m));
        if std::env::var_os("SUDO_USER").is_some() && owner.is_some_and(|root| !root) {
            crate::print_error(format!(
                "caravan lib is running under sudo, and {} belongs to another user:\nroot-owned builds would end up in their artifact repository. Run caravan as that user,\nwith -l DIR or a perl you can write to (caravan perl install), or set CARAVAN_HOME for root.",
                home.display()
            ));
            return Err(ExitCode::from(2));
        }
        eprintln!("! Running as root: modules installed into a system perl can change what its other programs load.");
    }
    if !layout.writable() && !install_nothing {
        crate::print_error(format!(
            "can't write to {} (the site library of {})\nInstall into a local::lib, or into a perl of your own:\n  caravan lib install -l ~/perl5 MODULE\n  caravan perl install 5.44 && caravan lib install --perl 5.44 MODULE",
            where_,
            perl.path.display()
        ));
        return Err(ExitCode::from(2));
    }
    // with -v, where and for which perl up front; else the summary names them
    if crate::event::verbose_steps() {
        crate::event::say(&format!("Installing into {} for perl {} ({})", crate::event::tilde(&where_), perl.cfg("version"), perl.path.display()));
        if !explicit_perl && let Some(note) = plenv_note() {
            crate::event::say(&format!("  {note}; use --perl to choose another"));
        }
    }
    if let Some(root) = shell().local_lib_root.as_deref().and_then(|r| r.split(crate::platform::PATH_SEP).find(|s| !s.is_empty()))
        && dest.dir() != Some(Path::new(root))
    {
        eprintln!("! Your shell's local::lib {root} (PERL_LOCAL_LIB_ROOT) isn't used: caravan lib installs into {where_}.");
        eprintln!("! To install there: caravan lib install -l {root} MODULE");
    }
    Ok(())
}

/// The perl on PATH is a plenv shim that a .perl-version (or PLENV_VERSION) decides
fn plenv_note() -> Option<String> {
    let path = crate::perl::which("perl")?;
    if !crate::perl::is_plenv_shim(&path) {
        return None;
    }
    if std::env::var("PLENV_VERSION").is_ok_and(|v| !v.is_empty()) {
        return Some("plenv picked this perl from PLENV_VERSION".into());
    }
    let cwd = std::env::current_dir().ok()?;
    let file = cwd.ancestors().find_map(|d| [".perl-version", ".plenv-version"].iter().map(|n| d.join(n)).find(|f| f.exists()))?;
    Some(format!("plenv picked this perl from {}", file.display()))
}

/// After installing: drop install records the new releases replaced, and say how to use what's there
pub(crate) fn finish(dest: &Dest, perl: &Perl, layout: &Layout, installed: &[(&store::Artifact, Vec<PathBuf>)]) {
    if installed.is_empty() {
        return;
    }
    let recs = records(layout);
    for (a, _) in installed {
        let new = store::meta_dir(a, layout);
        for m in recs.iter().filter(|r| r.name == a.package()).flat_map(|r| &r.meta).filter(|m| **m != new) {
            let _ = std::fs::remove_dir_all(m);
        }
    }
    let scripts = installed.iter().flat_map(|(_, f)| f).any(|f| f.starts_with(&layout.bin) || f.starts_with(&layout.script));
    match dest.dir() {
        None => {
            if scripts && in_plenv(&perl.path) {
                crate::event::say("Run `plenv rehash` so plenv's shims find the new commands");
            }
        }
        Some(dir) => {
            let lib = dir.join("lib/perl5");
            let on = |var: Option<String>, p: &Path| var.is_some_and(|v| std::env::split_paths(&v).any(|d| d == p));
            let lib_on = on(shell().perl5lib.clone(), &lib);
            let bin_on = on(std::env::var("PATH").ok(), &layout.bin);
            if !lib_on || (scripts && !bin_on) {
                crate::event::say(&format!("To use {} in your shell:", crate::event::tilde(&dir.display().to_string())));
                if !lib_on {
                    crate::event::say(&format!("  export PERL5LIB=\"{}${{PERL5LIB:+:$PERL5LIB}}\"", lib.display()));
                }
                if scripts && !bin_on {
                    crate::event::say(&format!("  export PATH=\"{}:$PATH\"", layout.bin.display()));
                }
            }
        }
    }
}

/// `perl` lives in a plenv root's versions/
fn in_plenv(perl: &Path) -> bool {
    perl.ancestors().any(|d| d.file_name().is_some_and(|n| n == "versions") && d.parent().is_some_and(|r| r.join("shims").is_dir()))
}

/// A distribution installed in a destination, from its install records
#[derive(Debug)]
struct Record {
    /// main module (install.json's name, or the .packlist's directory)
    name: String,
    version: Option<String>,
    /// Dist-Name-1.0, from install.json
    dist: Option<String>,
    provides: Vec<String>,
    /// `<arch>/.meta/<dist>` directories (an older one can linger after an upgrade)
    meta: Vec<PathBuf>,
    packlist: Option<PathBuf>,
}

/// The destination's distributions: `.meta/*/install.json` (cpanm's and caravan's) and
/// `auto/**/.packlist` (ExtUtils::Install's) under its arch directory
fn records(layout: &Layout) -> Vec<Record> {
    let mut out: BTreeMap<String, Record> = BTreeMap::new();
    let mut metas: Vec<PathBuf> = std::fs::read_dir(layout.arch.join(".meta")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    metas.sort();
    for m in metas {
        let Ok(text) = std::fs::read_to_string(m.join("install.json")) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Some(name) = v["name"].as_str().filter(|n| !n.is_empty()) else { continue };
        let version = v["version"].as_str().map(String::from);
        let r = out.entry(name.to_string()).or_insert_with(|| Record { name: name.to_string(), version: None, dist: None, provides: vec![], meta: vec![], packlist: None });
        // the newest record's version and dist, when an upgrade left the old one behind
        let newer = match (&r.version, &version) {
            (None, _) => true,
            (Some(old), Some(new)) => crate::version::Version::parse(new) > crate::version::Version::parse(old),
            (Some(_), None) => false,
        };
        if newer {
            r.version = version;
            r.dist = v["dist"].as_str().map(String::from);
            r.provides = v["provides"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        }
        r.meta.push(m);
    }
    let auto = layout.arch.join("auto");
    for p in packlists(&auto) {
        let Some(rel) = p.parent().and_then(|d| d.strip_prefix(&auto).ok()) else { continue };
        let name = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("::");
        if name.is_empty() {
            continue;
        }
        let r = out.entry(name.clone()).or_insert_with(|| Record { name: name.clone(), version: None, dist: None, provides: vec![], meta: vec![], packlist: None });
        if r.version.is_none() {
            let file = format!("{}.pm", name.replace("::", "/"));
            r.version = [&layout.arch, &layout.lib].iter().map(|d| d.join(&file)).find(|f| f.is_file()).and_then(|f| match crate::pmfile::static_version(&f, &name) {
                crate::pmfile::StaticVersion::Found(v) => v,
                crate::pmfile::StaticVersion::Dynamic => None,
            });
        }
        r.packlist = Some(p);
    }
    out.into_values().collect()
}

/// The install record of the dist that provides `module` in a destination: its kind
/// (`install.json`, caravan's and cpanm's, or `packlist`) and its Dist-1.0 when the record says
pub(crate) fn record_of(layout: &Layout, module: &str) -> Option<(&'static str, Option<String>)> {
    let r = records(layout).into_iter().find(|r| r.name == module || r.provides.iter().any(|p| p == module))?;
    let kind = if !r.meta.is_empty() { "install.json" } else { "packlist" };
    Some((kind, r.dist))
}

pub(crate) fn packlists(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                todo.push(e.path());
            } else if e.file_name() == ".packlist" {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

/// The files a .packlist lists (ExtUtils::Packlist's format: a path, then optional
/// ` key=value` attributes). A perl built with -Duserelocatableinc writes
/// `relocate_as=<path relative to the .packlist's dir>` too; as ExtUtils::Packlist does,
/// that path wins, so the list stays right after the perl's directory has moved.
pub(crate) fn read_packlist(p: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new(""));
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut end = l.len();
            let mut relocate_as = None;
            // strip trailing " key=value" attributes, as ExtUtils::Packlist reads them
            loop {
                let head = &l[..end];
                let Some(sp) = head.rfind(' ') else { break };
                let attr = &head[sp + 1..];
                let Some((k, v)) = attr.split_once('=').filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) else {
                    break;
                };
                if k == "relocate_as" && !v.is_empty() {
                    relocate_as = Some(v);
                }
                end = sp;
            }
            match relocate_as {
                Some(rel) => crate::store::normalize_path(&dir.join(rel)),
                None => PathBuf::from(&l[..end]),
            }
        })
        .collect()
}

fn layout_or_err(dest: &Dest, perl: &Perl) -> anyhow::Result<Layout> {
    dest.layout(perl).ok_or_else(|| anyhow::anyhow!("{} doesn't say where its site library is", perl.path.display()))
}

fn list(dest: &Dest, perl: &Perl) -> anyhow::Result<()> {
    let layout = layout_or_err(dest, perl)?;
    let recs = records(&layout);
    if recs.is_empty() {
        eprintln!("No distributions installed in {}", dest.describe(&layout));
    }
    for r in recs {
        match &r.version {
            Some(v) => println!("{} ({v})", r.name),
            None => println!("{}", r.name),
        }
    }
    Ok(())
}

/// A path with no `..` under one of `roots`
fn inside(p: &Path, roots: &[&Path]) -> bool {
    p.is_absolute() && !p.components().any(|c| c == Component::ParentDir) && roots.iter().any(|r| p.starts_with(r))
}

fn uninstall(dest: &Dest, perl: &Perl, modules: &[String], dry_run: bool) -> anyhow::Result<bool> {
    let layout = layout_or_err(dest, perl)?;
    let where_ = dest.describe(&layout);
    let mut roots: Vec<&Path> = vec![&layout.lib, &layout.arch, &layout.bin, &layout.script];
    roots.extend(layout.man1.as_deref());
    roots.extend(layout.man3.as_deref());
    let mut ok = true;
    for m in modules {
        let recs = records(&layout);
        let dash = m.replace("::", "-");
        let found = recs.iter().find(|r| r.name == *m || r.provides.iter().any(|p| p == m) || r.dist.as_deref().is_some_and(|d| d == m || crate::dist::DistnameInfo::new(&format!("{d}.tar.gz")).dist == dash));
        let Some(r) = found else {
            let file = format!("{}.pm", m.replace("::", "/"));
            let core = [perl.cfg("privlibexp"), perl.cfg("archlibexp")].iter().filter(|d| !d.is_empty()).any(|d| Path::new(d).join(&file).is_file());
            if core {
                crate::print_error(format!("{m} is part of perl itself (core): caravan lib uninstall removes only what was installed into {where_}"));
            } else if [&layout.arch, &layout.lib].iter().any(|d| d.join(&file).is_file()) {
                crate::print_error(format!("{m} is in {where_}, but with no .packlist: caravan can't tell which files are its"));
            } else {
                crate::print_error(format!("{m} isn't installed in {where_}"));
            }
            ok = false;
            continue;
        };
        let label = r.dist.clone().unwrap_or_else(|| r.name.clone());
        let Some(packlist) = &r.packlist else {
            crate::print_error(format!("{label} in {where_} has no .packlist: caravan can't tell which files are its"));
            ok = false;
            continue;
        };
        let files = read_packlist(packlist);
        let outside: Vec<&PathBuf> = files.iter().filter(|f| !inside(f, &roots)).collect();
        if !outside.is_empty() {
            let list: String = outside.iter().map(|f| format!("\n  {}", f.display())).collect();
            crate::print_error(format!("{label}'s .packlist lists files outside {where_}; nothing removed:{list}"));
            ok = false;
            continue;
        }
        // a file another distribution's .packlist also lists stays (it's theirs too), and so
        // does one perl's own .packlist lists: a dual-life module's script in the perl's bin/
        // (bin/corelist), which the core module still uses once the upgrade is gone
        let core = Path::new(&perl.cfg("archlibexp")).join(".packlist");
        let others: std::collections::HashSet<PathBuf> =
            recs.iter().filter(|o| o.name != r.name).filter_map(|o| o.packlist.as_deref()).chain(core.is_file().then_some(core.as_path())).flat_map(read_packlist).collect();
        let (shared, mine): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|f| others.contains(f));
        let mut gone: Vec<PathBuf> = mine.into_iter().filter(|f| f.symlink_metadata().is_ok()).collect();
        gone.push(packlist.clone());
        if dry_run {
            println!("Would remove {label} from {where_}:");
            for f in &gone {
                println!("  {}", f.display());
            }
            for d in &r.meta {
                println!("  {}/", d.display());
            }
            for f in &shared {
                println!("  (kept, also another distribution's: {})", f.display());
            }
            continue;
        }
        let mut failed = false;
        for f in gone.iter().filter(|f| *f != packlist) {
            if let Err(e) = std::fs::remove_file(f)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                crate::print_error(format!("{}: {e}", f.display()));
                failed = true;
            }
        }
        // a file that stayed: the .packlist and the record stay too, so the uninstall can
        // be run again once it's fixed
        if !failed {
            if let Err(e) = std::fs::remove_file(packlist)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                crate::print_error(format!("{}: {e}", packlist.display()));
                failed = true;
            }
            for d in &r.meta {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        // directories the removal left empty, up to the destination's own
        for f in &gone {
            let mut d = f.parent();
            while let Some(dir) = d {
                if roots.iter().any(|r| r.starts_with(dir)) || std::fs::remove_dir(dir).is_err() {
                    break;
                }
                d = dir.parent();
            }
        }
        if failed {
            ok = false;
            continue;
        }
        eprintln!("Removed {label} ({} files) from {where_}", gone.len());
        for f in &shared {
            eprintln!("  kept {}: another distribution's .packlist lists it", f.display());
        }
    }
    if !dry_run && ok {
        eprintln!("Dependencies stay installed: caravan lib uninstall doesn't check what else uses a distribution or remove what it needed.");
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_targets() {
        let t = super::typed_targets(&["Foo@1.2".into(), "dist:MIYAGAWA/Plack-1.0.tar.gz".into()]).unwrap();
        assert_eq!((t[0].spec.as_str(), t[0].version.as_deref()), ("Foo", Some("== 1.2")));
        assert_eq!(t[1].spec, "dist:MIYAGAWA/Plack-1.0.tar.gz");
        assert!(t[1].source.is_some());
        assert!(super::typed_targets(&["./x".into()]).is_err());
    }

    use super::*;

    #[test]
    fn packlist_attributes() {
        let dir = std::env::temp_dir().join(format!("caravan-packlist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(".packlist");
        std::fs::write(&p, "/a/b/Foo.pm\n/a/bin/foo type=file\n/a/b/with space.pm\n/a/lnk type=link from=/x\n\n").unwrap();
        assert_eq!(read_packlist(&p), vec![PathBuf::from("/a/b/Foo.pm"), PathBuf::from("/a/bin/foo"), PathBuf::from("/a/b/with space.pm"), PathBuf::from("/a/lnk")]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // a -Duserelocatableinc perl's packlist, read after the perl moved from /old to <root>/new
    #[test]
    fn packlist_relocate_as() {
        let root = std::env::temp_dir().join(format!("caravan-packlist-reloc-{}", std::process::id()));
        let p = root.join("new/lib/site_perl/5.36.0/darwin-2level/auto/Hash/MultiValue/.packlist");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            "/old/lib/site_perl/5.36.0/Hash/MultiValue.pm relocate_as=../../../../Hash/MultiValue.pm\n\
             /old/bin/foo relocate_as=../../../../../../../bin/foo type=file\n",
        )
        .unwrap();
        assert_eq!(read_packlist(&p), vec![root.join("new/lib/site_perl/5.36.0/Hash/MultiValue.pm"), root.join("new/bin/foo")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn inside_roots() {
        // an absolute path has a drive on Windows
        let abs = |p: &str| std::path::PathBuf::from(format!("{}{p}", if cfg!(windows) { "C:" } else { "" }));
        let (lib, bin) = (abs("/d/lib/perl5"), abs("/d/bin"));
        let (lib, bin) = (lib.as_path(), bin.as_path());
        assert!(inside(&abs("/d/lib/perl5/Foo.pm"), &[lib, bin]));
        assert!(inside(&abs("/d/bin/foo"), &[lib, bin]));
        assert!(!inside(&abs("/d/lib/perl5/../../etc/passwd"), &[lib, bin]));
        assert!(!inside(&abs("/usr/lib/Foo.pm"), &[lib, bin]));
        assert!(!inside(Path::new("d/lib/perl5/Foo.pm"), &[lib, bin]));
    }
}
