//! `bead carmel`: a port of Carmel (CPAN Artifact Repository Manager).
//!
//! Distributions are built into the artifact repository and never installed; a project's
//! cpanfile + cpanfile.snapshot select artifacts, `.carmel/MySetup.pm` records them, and
//! `exec` puts their blib directories into @INC (via Carmel::Setup) at runtime.

use crate::cpanfile::CpanFile;
use crate::http::Http;
use crate::perl::Perl;
use crate::requirements::{Requirement, Requirements};
use crate::snapshot::{Snapshot, SnapshotDist};
use crate::store::{Artifact, Repository};
use crate::version::Version;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

#[path = "carton.rs"]
pub mod carton;

const DEFAULT_MIRROR: &str = "https://cpan.metacpan.org/";

/// Help for bead's own commands, shared by `bead help CMD` and `bead CMD --help`.
pub fn command_help(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "add" => "Usage: bead add [OPTIONS] MODULE...

Add requirements to the cpanfile, then run bead install to update cpanfile.snapshot.

bead looks for the project's cpanfile here and in the directories above, up to the
Git root. With none, it starts a project here when this directory is a Git root or
empty (no entries but .git; dotfiles count), never in $HOME: it creates the cpanfile,
adds local/ and .bead/ to .gitignore at a Git root, and removes what it created again if
the add fails or is interrupted. Elsewhere, run bead init first.

  bead add Plack               Require any version
  bead add Try::Tiny@0.30      Require exactly 0.30
  bead add 'Plack>=1.0,<2'     Require at least 1.0 and less than 2
  bead add --test Test::Fatal  Add a test requirement

By default bead writes a top-level runtime requirement. Adding a module again
replaces its requirement in the same section. If installation fails, bead
restores the original cpanfile.

  --test, --develop          Write in the test or develop section (--dev also works)
  --build, --configure       Write in the build or configure section
  --phase NAME               For example, --phase test writes in on 'test' => sub { ... }
  --ref REF                  Choose a Git branch, tag or commit
  --no-test                  Don't run tests while installing, whatever bead.toml says
                             (here --test names the test section; bead.toml's test = true
                             turns tests on)
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  --cpanfile FILE            Use FILE instead of the project's cpanfile
  -q, --quiet                Print only errors
  -v, --verbose              Show each dist's steps; -vv also the build commands' output

Project installs use only runtime, test and develop requirements. A module
listed only under build or configure stays out of the install and snapshot.

You can give a source in place of a module. Use MODULE=SOURCE to specify the name.

  bead add ./patches/Foo-1.0.tar.gz
  bead add Foo=./my-foo
  bead add AUTHOR/Foo-1.0.tar.gz   A CPAN release by PAUSE author ID and archive name
  bead add https://example.org/Foo-1.0.tar.gz
  bead add https://github.com/me/foo.git@v1
",
        "remove" | "rm" => "Usage: bead remove MODULE...

  bead remove Plack Try::Tiny

Remove the named modules' requires, recommends and suggests lines from all sections
of the cpanfile.
Reinstall the project and update cpanfile.snapshot. A module stays in the snapshot
if another dependency needs it. If installation fails, bead restores the cpanfile.

  --test, --no-test          Run tests while installing, or don't, whatever bead.toml says
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  --cpanfile FILE            Use FILE instead of the project's cpanfile
  -q, --quiet                Print only errors
  -v, --verbose              Show each dist's steps; -vv also the build commands' output
",
        "update" => "Usage: bead update [OPTIONS] [MODULE...]

  bead update           Update all dependencies
  bead update Plack     Update Plack and any dependencies that need to change
  bead diff             Review the changes since the last commit

Install the newest versions the cpanfile allows and record them in cpanfile.snapshot.
A module your perl's own copy satisfies stays with it; name the module to take
the CPAN release. To change a requirement, use bead add 'Foo>=2'.

  --test, --no-test          Run tests while installing, or don't, whatever bead.toml says
  --cooldown TIME            Skip releases younger than TIME (for example 12h, up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  --cpanfile FILE            Use FILE instead of the project's cpanfile
  -q, --quiet                Print only errors
  -v, --verbose              Show each dist's steps; -vv also the build commands' output
",
        "diff" => "Usage: bead diff [REF | OLD NEW] [--no-changes] [--code[=MODULE,...]]

  bead diff                  Compare cpanfile.snapshot with the last Git commit (HEAD)
  bead diff v1.0             Compare it with the snapshot at a commit or tag
  bead diff old.snapshot new.snapshot

See which distributions changed, which advisories changed and what's new in
each updated distribution's changelog.

  --no-changes           Omit changelog entries
  --code                 Show source changes between releases instead of the report
  --code=Plack,URI       Limit the comparison to the distributions providing these modules
  --cpanfile FILE        Compare FILE's snapshot (FILE.snapshot)
",
        "test-deps" => "Usage: bead test-deps [OPTIONS] [MODULE...]

  bead test-deps                    Test all dependencies with a test suite
  bead test-deps -j 2 Plack URI     Test just these distributions

Run each suite with the project's versions of its dependencies. bead records any
extra modules the tests need in cpanfile.snapshot. Running bead update without module names
drops those test-only entries.

  -j, --jobs N               Run N suites at once (default is CPU count)
  --timeout SECONDS          Stop each suite after this long (default is 1800 seconds)
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  --cpanfile FILE            Use FILE instead of the project's cpanfile
",
        "exec" => "Usage: bead exec [--cpanfile FILE] [--] COMMAND [ARGS...]

  bead exec -- plackup app.psgi
  bead exec -- prove -lr t

Run a command with the project's perl and scripts on PATH and its modules on @INC,
as the last bead install left them. bead exec never installs or goes online: run
bead install first on a fresh checkout, or use bead run, which installs first.
Use -- before the command to pass options such as --help to that command.

  --cpanfile FILE  Run with FILE's install instead of the project's cpanfile's;
                   each cpanfile keeps its own, and exec never uses another's
",
        "run" => "Usage: bead run [OPTIONS] SCRIPT|-e CODE|COMMAND [ARGS...]

  bead run app.pl
  bead run -MPlack -e 'print \"Plack $Plack::VERSION on perl $^V\\n\"'
  bead run --with Try::Tiny script.pl

In a project, bead run installs first when the project isn't installed or has
changed since the last install: the cpanfile, cpanfile.snapshot, the perl or a
build it uses. That install is bead install's, with the snapshot's versions and
the features the last install chose (none at first); with no snapshot yet, it
writes one. A line on stderr says why and what it installs before anything
builds. Concurrent runs wait for one install.

The project's perl runs .pl and .t files, files with a Perl #! line and switches
such as -e and -MFoo. Other commands run as with bead exec. Put bead options
before the script.

A script can list its own modules in POD. Start each line at the left margin.

  =for cpanfile
  Try::Tiny>=0.30
  perl>=5.036

  =cut

Use a blank line to end the list. For multiple paragraphs, use =begin cpanfile
and =end cpanfile. You can also write ordinary cpanfile lines in the block.

A POD list, --with or --script gives the script its own set of modules, even in
a project. bead saves the snapshot under ~/.bead/scripts/ and reuses those
versions. Outside a project, a script with no requirements starts with just
core modules.

  --with MODULE  Include a module such as 'Plack>=1.0' (repeat for more)
  --refresh      Check for newer versions of the script's modules
  --frozen       Install only what cpanfile.snapshot pins; fail rather than
                 write or change it (builds still run; it isn't offline)
  --test, --no-test
                 Run tests in the install a run makes first, or don't,
                 whatever bead.toml says
  --script       Treat the file as a Perl script, as in this first line
                 #!/usr/bin/env -S bead run --script
  --cpanfile FILE
                 Run with FILE (and FILE.snapshot) instead of the project's
                 cpanfile, installing it first as above
  -q, -v, -vv    Less or more output from the install a run makes first
",
        "perl" => crate::perls::HELP,
        _ => return None,
    })
}

/// `carmel help add` and friends: the commands bead added to Carmel's, as the carmel front
/// end takes them (bead's own commands' help is `command_help`). Carmel's own commands
/// (exec, run, diff, ...) are in `carmel help`.
fn carmel_command_help(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "add" => "Usage: carmel add [--test|--develop|--build|--configure|--phase P] [--ref REF] MODULE...

Adds requirements to the cpanfile (creating it if there's none), then installs and writes
cpanfile.snapshot. If the install fails, the cpanfile is put back as it was.

  Foo            requires 'Foo';
  Foo@1.2        requires 'Foo', '== 1.2';
  'Foo>=1.0'     requires 'Foo', '1.0';
  'Foo>=1.0,<2'  requires 'Foo', '>= 1.0, < 2';

A module already in that phase of the cpanfile has its version range replaced.

A source can stand in for a module (MODULE=SOURCE names it): a tarball or directory
(./Foo-1.0.tar.gz, Foo=./my-foo), a PAUSE path (AUTHOR/Foo-1.0.tar.gz), a URL, or a git
repository (https://github.com/me/foo.git@v1, or --ref REF).
",
        "update" => "Usage: carmel update [MODULE...]

Updates the modules named (all of them, if none) in cpanfile.snapshot to the newest
versions the cpanfile's ranges allow, then installs. To go past a range, change it with
`carmel add 'Foo>=2'`.
",
        "remove" | "rm" => "Usage: carmel remove MODULE...

Removes the modules' requires lines from the cpanfile (any phase), then installs and
rewrites cpanfile.snapshot. If the install fails, the cpanfile is put back as it was.
",
        "test-deps" => "Usage: carmel test-deps [-j N] [--timeout SECONDS] [MODULE...]

Runs the test suites of the project's dependencies (all of them, or the named modules'
dists) against exactly the project's set of modules, several at a time. The suites' own
requirements are pinned in cpanfile.snapshot, so the next run tests against the same set;
`carmel install` keeps them, and `carmel update` lets them go.

  -j N               run N suites at a time (default: the number of CPUs)
  --timeout SECONDS  stop a suite that runs longer than this (default: 1800)
",
        _ => return None,
    })
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Integrity hashes (cpanfile.snapshot.sha256) are on unless BEAD_NO_INTEGRITY is set.
fn integrity_enabled() -> bool {
    std::env::var_os("BEAD_NO_INTEGRITY").is_none_or(|v| v.is_empty() || v == "0")
}

/// sha256 of a CPAN archive in the download cache (any mirror's), if it's there
/// `<sha256>  <pathname>` lines. No file is no lock; any other read error, or a line that
/// isn't one of those, is an error rather than a lock that checks nothing (PER-116).
fn read_integrity(path: &Path) -> Result<HashMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => bail!("Can't read {}: {e}\n", path.display()),
    };
    parse_integrity(&text).map_err(|e| anyhow!("{}: {e}\n", path.display()))
}

fn parse_integrity(text: &str) -> Result<HashMap<String, String>, String> {
    let mut m = HashMap::new();
    for (n, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let (h, p) = l.split_once("  ").map(|(h, p)| (h.trim(), p.trim())).ok_or_else(|| format!("line {} isn't `<sha256>  <pathname>`", n + 1))?;
        if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) || p.is_empty() {
            return Err(format!("line {} isn't `<sha256>  <pathname>`", n + 1));
        }
        if let Some(old) = m.insert(p.to_string(), h.to_ascii_lowercase())
            && old != h.to_ascii_lowercase()
        {
            return Err(format!("{p} is listed twice, with different hashes"));
        }
    }
    Ok(m)
}

/// The native commands (bead install/add/remove) share Carmel's machinery but not its
/// output: no "Using X" per module, a summary and the snapshot's changes at the end.
static NATIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static STARTED: OnceLock<std::time::Instant> = OnceLock::new();
static BUILT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// bead install --cached: everything comes from vendor/cache (bead package)
static CACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// bead install -L DIR: roll the project out into DIR once it's resolved
static ROLLOUT_TO: OnceLock<PathBuf> = OnceLock::new();

pub fn set_rollout(dir: &str) -> Result<()> {
    let _ = ROLLOUT_TO.set(std::path::absolute(dir)?);
    Ok(())
}

/// Written into a rolled-out lib: the artifacts in it. A rollout that would write the same
/// list leaves the lib alone; the file also marks the lib as made by a rollout.
const ROLLOUT_MARK: &str = ".bead-rollout";

/// Written into a lib bead's native commands roll out: the cpanfile it's from (Project::owner_for),
/// so a project's other cpanfile never takes it over unasked
const ROLLOUT_OWNER: &str = ".bead-cpanfile";

/// Who rolled out the lib in `dir`, if a native rollout did: the cpanfile `.bead-cpanfile`
/// names; an older bead's, with none, counts as the project's `cpanfile` when it's in the
/// project (None: nothing to go by)
fn rollout_owner(p: &crate::project_state::Project, dir: &Path) -> Option<String> {
    if !dir.join(ROLLOUT_MARK).exists() {
        return None;
    }
    match std::fs::read_to_string(dir.join(ROLLOUT_OWNER)) {
        Ok(o) => Some(o.trim_end().to_string()),
        Err(_) => dir.starts_with(&p.root).then(|| "cpanfile".to_string()),
    }
}

/// Whether `dir` is a lib rolled out from this cpanfile: `bead install` keeps it in sync, and
/// `bead exec` puts its bin/ on PATH
fn rolled_out_for(p: &crate::project_state::Project, dir: &Path) -> bool {
    dir.join(ROLLOUT_MARK).exists() && rollout_owner(p, dir).is_none_or(|o| o == p.owner_for(dir))
}

/// `bead install`'s build options, for a project install
#[derive(Default)]
pub struct ProjectOpts {
    pub jobs: Option<usize>,
    /// --test / --no-test; None: bead.toml's `test`, else off (`run_tests`)
    pub test: Option<bool>,
    pub force: bool,
    /// Some(true/false): --show-build-log-on-failure / --no-show-build-log-on-failure
    pub show_build_log: Option<bool>,
    /// the cpanfile features installed. The snapshot pins every feature; these say which go
    /// on @INC, as uv sync --extra does (`selected_features`)
    pub features: FeatureChoice,
    /// bead install -L DIR --with-test / --with-develop: also copy the test or develop
    /// requirements into DIR, which otherwise gets the runtime ones only (`deploy_set`)
    pub with_test: bool,
    pub with_develop: bool,
}

/// Which cpanfile features a native command installs
#[derive(Default)]
pub enum FeatureChoice {
    /// bead update, add, run...: what the last install chose, when it was chosen explicitly;
    /// otherwise what it inherited, as it reads now (`Default`)
    #[default]
    Keep,
    /// a plain bead install: bead.toml's `features`, else none
    Default,
    /// bead install --feature NAME (repeated) / --no-features
    Explicit(Vec<String>),
    /// bead install --all-features
    All,
}

/// Where a feature selection came from, as env.json's `features_from` records it: chosen on
/// the command line ("explicit"), or inherited ("bead.toml", or "default": none). An
/// inherited one follows bead.toml when it changes; an explicit one stays until the next
/// bead install chooses again.
pub(crate) const FEATURES_EXPLICIT: &str = "explicit";

/// the features installed this run and where they came from (selected_features)
static FEATURES: OnceLock<(Vec<String>, &'static str)> = OnceLock::new();

/// Whether a native install runs the tests of what it builds: --test / --no-test, else
/// bead.toml's `test`, else not
pub fn tests_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let file = crate::bead_toml::get().and_then(|c| c.test.as_ref().map(|t| (t.value, c.at(t.line))));
        let (on, from) = match (project_opts().test, file) {
            (Some(t), _) => (t, if t { "--test".to_string() } else { "--no-test".to_string() }),
            (None, Some((t, at))) => (t, at),
            (None, None) => (false, "default".to_string()),
        };
        crate::trace::mark(|| format!("setting install.test = {on} ({from})"));
        on
    })
}

/// The features a project inherits: bead.toml's `features` (each one the cpanfile's), else
/// none
fn default_features(names: &[String]) -> Result<(Vec<String>, &'static str, String)> {
    let Some((want, at)) = crate::bead_toml::get().and_then(|c| c.features.as_ref().map(|f| (f.value.clone(), c.at(f.line)))) else {
        return Ok((vec![], "default", "default".into()));
    };
    if let Some(bad) = want.iter().find(|w| !names.contains(w)) {
        bail!("{at}: the cpanfile has no feature '{bad}'{}\n", if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) });
    }
    Ok((want, "bead.toml", at))
}

/// The features env.json records and whether they were chosen explicitly; an env.json from
/// before `features_from` counts a selection as explicit, unless it's empty (the default)
pub(crate) fn recorded_features(env: &serde_json::Value) -> (Vec<String>, bool) {
    let list: Vec<String> = env["features"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
    let explicit = match env["features_from"].as_str() {
        Some(f) => f == FEATURES_EXPLICIT,
        None => !list.is_empty(),
    };
    (list, explicit)
}

static PROJECT_OPTS: OnceLock<ProjectOpts> = OnceLock::new();

pub fn set_project_opts(o: ProjectOpts) {
    let _ = PROJECT_OPTS.set(o);
}

fn project_opts() -> &'static ProjectOpts {
    PROJECT_OPTS.get_or_init(ProjectOpts::default)
}

/// bead's native commands: the project's root (`find_project`), where .bead/env.json lives
static PROJECT_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub fn set_project_root(root: &Path) {
    let _ = PROJECT_ROOT.set(root.to_path_buf());
}

/// The root bead's native commands found, else the current directory
pub(crate) fn project_root() -> PathBuf {
    PROJECT_ROOT.get().cloned().unwrap_or_else(cwd)
}

/// A project path: under the root bead's native commands found, else relative to cwd
pub(crate) fn in_root(rel: &str) -> PathBuf {
    PROJECT_ROOT.get().map(|r| r.join(rel)).unwrap_or_else(|| PathBuf::from(rel))
}

pub fn set_cached() {
    CACHED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::sources::restrict(&crate::sources::Sources::new(crate::sources::Mode::Offline, None));
}

/// bead package --cached: vendor/cache gets only what the download cache has
static PACKAGE_CACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_package_cached() {
    PACKAGE_CACHED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::sources::restrict(&crate::sources::Sources::new(crate::sources::Mode::Offline, None));
}

fn package_cached() -> bool {
    PACKAGE_CACHED.load(std::sync::atomic::Ordering::Relaxed)
}

fn cached() -> bool {
    CACHED.load(std::sync::atomic::Ordering::Relaxed)
}

fn native() -> bool {
    NATIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// A line of progress: bead's own commands' on stderr ([`crate::event::say`]), the front
/// ends' on stdout, as Carmel prints it
fn say_or_print(line: &str) {
    if native() {
        crate::event::say(line);
    } else {
        println!("{line}");
    }
}

/// carmel::main for bead's own commands
pub fn main_native(args: Vec<String>) -> ExitCode {
    NATIVE.store(true, std::sync::atomic::Ordering::Relaxed);
    let _ = STARTED.set(std::time::Instant::now());
    match args.first() {
        Some(c) if takes_verbosity(c) => set_native_verbosity(&args[1..]),
        // `bead run` installs what's missing first: quietly, as it does
        _ => crate::event::set_verbosity(crate::event::Verbosity::Normal),
    }
    // BEAD_TRACE: the commands that install say whether they test, and why, up front
    if args.first().is_some_and(|c| matches!(c.as_str(), "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "audit")) {
        let _ = tests_on();
    }
    main(args)
}

/// The commands that take bead's -q, -v and -vv (the others' arguments are their own)
fn takes_verbosity(cmd: &str) -> bool {
    matches!(cmd, "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "test-deps")
}

/// bead's own -q, -v and -vv in a native command's arguments (before any `--`), as its
/// output level ([`crate::event::Verbosity`]); unset, the default
pub fn set_native_verbosity(args: &[String]) {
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

/// `bead add`'s arguments, read: the phase, and the requirements to write
struct AddArgs {
    phase: String,
    specs: Vec<crate::cpanfile_edit::Spec>,
    /// modules guessed from a SOURCE's name, with the SOURCE
    guessed: Vec<(String, String)>,
}

const ADD_USAGE: &str = "Usage: bead add [--test|--develop|--dev|--build|--configure|--phase P] [--ref REF] Module[@version|>=range] | [Module=]SOURCE ...\n  SOURCE: ./Foo-1.0.tar.gz, ./dir, AUTHOR/Foo-1.0.tar.gz, https://.../Foo-1.0.tar.gz, https://github.com/me/foo.git[@ref]\n";

/// Read `bead add`'s arguments (`cpanfile`: where relative SOURCE paths are written from).
/// Everything that can be wrong with them is found here, before anything is written.
fn parse_add(args: &[String], cpanfile: &Path) -> Result<AddArgs> {
    let mut phase = "runtime".to_string();
    let mut git_ref = None;
    let mut raw = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--test" => phase = "test".into(),
            "--develop" | "--dev" => phase = "develop".into(),
            "--build" => phase = "build".into(),
            "--configure" => phase = "configure".into(),
            "--phase" => phase = it.next().ok_or_else(|| anyhow!("--phase needs a name\n"))?.clone(),
            "--ref" => git_ref = Some(it.next().ok_or_else(|| anyhow!("--ref needs a branch, tag or commit\n"))?.clone()),
            s if s.starts_with("--ref=") => git_ref = Some(s["--ref=".len()..].to_string()),
            s if s.starts_with("--phase=") => phase = s["--phase=".len()..].to_string(),
            s if s.starts_with('-') => bail!("Unknown option: {s}\n{ADD_USAGE}"),
            s => raw.push(s.to_string()),
        }
    }
    if raw.is_empty() {
        bail!(ADD_USAGE);
    }
    if !matches!(phase.as_str(), "runtime" | "test" | "develop" | "build" | "configure") {
        bail!("--phase is runtime, test, develop, build or configure, not {phase}\n");
    }
    let mut specs = vec![];
    let mut guessed = vec![];
    for a in &raw {
        let (named, src) = match crate::cpanfile_edit::split_named(a) {
            Some((m, s)) => (Some(m.to_string()), s),
            None => (None, a.as_str()),
        };
        match crate::cpanfile_edit::classify(src) {
            Some(source) => {
                let (spec, guess) = App::source_spec(cpanfile, named, src, source, git_ref.as_deref())?;
                if guess {
                    guessed.push((spec.module.clone(), src.to_string()));
                }
                specs.push(spec);
            }
            None => {
                if git_ref.is_some() {
                    bail!("--ref is for a git repository: bead add --ref v1.2 https://github.com/me/foo.git\n");
                }
                specs.push(crate::cpanfile_edit::parse_spec(a).map_err(|e| anyhow!("{e:#}\n"))?);
            }
        }
    }
    // one requirement per module: two would leave only the last
    for (i, s) in specs.iter().enumerate() {
        if specs[..i].iter().any(|o| o.module == s.module) {
            bail!("{} is given more than once: give one requirement for it, as in bead add '{}>=1.0,<2'\n", s.module, s.module);
        }
    }
    Ok(AddArgs { phase, specs, guessed })
}

/// `bead add`'s arguments checked before it starts a project for them, so that a bad one
/// leaves nothing behind; Err is the exit code, its message printed
pub fn check_add_args(args: &[String]) -> Result<(), ExitCode> {
    let args: Vec<String> = args.iter().filter(|a| !matches!(a.as_str(), "-v" | "-vv" | "-q" | "--quiet" | "--verbose" | "--no-verbose" | "--noverbose")).cloned().collect();
    parse_add(&args, &cwd().join("cpanfile")).map(|_| ()).map_err(die)
}

/// A local dist's main module, from its META (a directory, or an archive unpacked into a
/// temporary directory): the package named after the dist, if META's name is a dist name.
fn local_main_module(path: &Path) -> Option<String> {
    let meta = if path.is_dir() {
        crate::meta::Meta::load_first(path, &["META.json", "META.yml", "MYMETA.json"]).map(|(_, m)| m)
    } else {
        let tmp = std::env::temp_dir().join(format!("bead-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).ok()?;
        let m = crate::unpack::unpack(path, &tmp).ok().and_then(|d| crate::meta::Meta::load_first(&d, &["META.json", "META.yml"]).map(|(_, m)| m));
        let _ = std::fs::remove_dir_all(&tmp);
        m
    }?;
    let m = meta.name.replace('-', "::");
    (crate::cpanfile_edit::valid_module(&m) && (meta.provides.is_empty() || meta.provides.contains_key(&m))).then_some(m)
}

/// `.bead/Bead/Setup.pm` (PER-51): `perl -I.bead -MBead::Setup script.pl`, or `use Bead::Setup;`
/// with `-I.bead`, gives a perl the project's modules as `bead exec` does, with no bead and no
/// JSON parser at run time: the artifact repository's directories first on @INC, site_perl taken off.
fn setup_pm_text(inc: &[String], hide: &[&str], version: &str) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
    let list = |v: &mut dyn Iterator<Item = &str>| v.map(|s| format!("    {},\n", q(s))).collect::<String>();
    // $] for the perl it was built with: 5.34.1 -> 5.034001
    let numeric = {
        let p: Vec<u32> = version.split('.').filter_map(|x| x.parse().ok()).collect();
        match p.as_slice() {
            [a, b, c, ..] => format!("{a}.{b:03}{c:03}"),
            _ => String::new(),
        }
    };
    let check = if numeric.is_empty() {
        String::new()
    } else {
        format!(
            "warn \"! This project was installed for perl {version}, but this is perl \", sprintf('%vd', $^V), \" ($^X); run `bead install` to build its modules for this perl.\\n\"\n    if $] != {numeric};\n"
        )
    };
    format!(
        "package Bead::Setup;\n\
# Written by `bead install`. `perl -I.bead -MBead::Setup script.pl` (or `use Bead::Setup;` with\n\
# -I.bead) gives this perl the project's modules as `bead exec` does: the artifacts' directories\n\
# first on @INC, and site_perl, where global installs live, taken off. The project's scripts\n\
# (PATH) are still `bead exec`'s job. Machine-specific: .bead/ isn't committed.\n\
use strict;\n\
my @inc = (\n{}\
);\n\
my %hide = map {{ $_ => 1 }} (\n{}\
);\n\
my %seen;\n\
@INC = grep {{ ref || (!$hide{{$_}} && !$seen{{$_}}++) }} @inc, @INC;\n\
{check}\
1;\n",
        list(&mut inc.iter().map(|s| s.as_str())),
        list(&mut hide.iter().copied()),
    )
}

/// What an install writes into the project (PER-154), staged until nothing else can fail:
/// a failed install leaves cpanfile.snapshot, its .sha256 and env.json as they were, and
/// `publish` writes every file before it renames any. The order is the rename order:
/// cpanfile.snapshot.sha256, cpanfile.snapshot, then Bead/Setup.pm and env.json, which
/// records the snapshot's hash. A publish cut short between two renames shows: a .sha256
/// that hashes an archive the snapshot doesn't list, or an env.json whose snapshot hash
/// isn't the snapshot's (`bead run` installs again).
#[derive(Default)]
struct Publication {
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl Publication {
    fn add(&mut self, path: PathBuf, bytes: impl Into<Vec<u8>>) {
        self.files.retain(|(p, _)| *p != path);
        self.files.push((path, bytes.into()));
    }

    fn get(&self, path: &Path) -> Option<&[u8]> {
        self.files.iter().find(|(p, _)| p == path).map(|(_, b)| b.as_slice())
    }

    fn publish(&self) -> Result<()> {
        for d in self.files.iter().filter_map(|(p, _)| p.parent()).filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d)?;
        }
        let files: Vec<(&Path, &[u8])> = self.files.iter().map(|(p, b)| (p.as_path(), b.as_slice())).collect();
        crate::atomic::publish(&files, true)?;
        Ok(())
    }
}

/// A requirement as a person reads it: `>= 0.07`, `< 5`, `any version`
fn show_req(r: &str) -> String {
    match r.trim() {
        "" | "0" => "any version".into(),
        r if r.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => format!(">= {r}"),
        r => r.to_string(),
    }
}

/// bead's own commands: which requirements on `module` can't all hold, and who asked
fn conflict_message(module: &str, lines: &[(String, String)]) -> String {
    let lines: Vec<&(String, String)> = lines.iter().filter(|(r, _)| !matches!(r.trim(), "" | "0")).collect();
    let w = lines.iter().map(|(r, _)| show_req(r).len()).max().unwrap_or(0);
    let mut out = format!("error: no version of {module} satisfies every requirement on it:\n");
    for (r, who) in lines {
        let who = match who.as_str() {
            "cpanfile" => "the cpanfile".to_string(),
            // a constraint says why itself (Constraint::why)
            w if w.starts_with("the ") => w.to_string(),
            w => format!("required by {w}"),
        };
        out.push_str(&format!("  {:<w$}  {who}\n", show_req(r)));
    }
    out
}

/// The pick for `module` (`dist`, at `version`) doesn't satisfy every requirement on it, and
/// walking again picks it again (`pinned`: the cpanfile's `dist`, `url` or `git` for it). One
/// release of a dist goes on @INC, so the requirers can't each have their own.
fn not_satisfied_message(module: &str, dist: &str, version: &str, lines: &[(String, String)], pinned: bool) -> String {
    let mut uniq: Vec<(String, String)> = vec![];
    for l in lines {
        if !uniq.contains(l) {
            uniq.push(l.clone());
        }
    }
    let why = if pinned { format!("the cpanfile pins it to {dist}") } else { format!("{dist} is the only release that can be used for it") };
    format!("{}  but {why}, which has {module} {version}\n", conflict_message(module, &uniq))
}

/// `Foo-Bar-1.0` -> (`Foo-Bar`, `1.0`); a name with no version -> (name, None)
fn split_distvname(d: &str) -> (String, Option<String>) {
    match d.rsplit_once('-') {
        Some((n, v)) if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => (n.to_string(), Some(v.to_string())),
        _ => (d.to_string(), None),
    }
}

/// Before a snapshot is written: one release of each dist, and each satisfies what the others
/// require of the packages it provides. Two releases of a dist would both go on @INC, and
/// the one first there would win whatever the requirements say; the resolver's fixpoint
/// (`Resolver::resolve`) should never leave that, so it's an error rather than a snapshot.
/// A stale copy of a package inside a dist counts only when nothing else meets the
/// requirement: another artifact's copy, or `core`'s (module -> version).
fn check_one_release_each(artifacts: &[&Artifact], core: &HashMap<String, String>) -> Result<()> {
    let mut by_name: HashMap<String, &Artifact> = HashMap::new();
    for a in artifacts {
        let (name, _) = split_distvname(&a.distname());
        if let Some(b) = by_name.insert(name.clone(), a)
            && b.path != a.path
        {
            bail!("cpanfile.snapshot isn't written: the resolver picked two releases of {name}, {} and {}. This is a bug in bead.\n", b.distname(), a.distname());
        }
    }
    let mut merged = Requirements::default();
    let mut why: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for a in artifacts {
        for (m, r) in &a.requirements().map {
            let lines = why.entry(m.clone()).or_default();
            lines.push((r.clone(), a.distname()));
            if merged.try_add(m, r).is_err() {
                bail!("{}", conflict_message(m, lines));
            }
        }
    }
    for a in artifacts {
        for (pkg, v) in a.provides() {
            let v = v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0");
            let fits = |v: &str| merged.accepts_module(pkg, if v.is_empty() { "0" } else { v });
            let elsewhere = || {
                core.get(pkg).is_some_and(|c| fits(c))
                    || artifacts.iter().any(|b| b.path != a.path && b.provides().get(pkg).is_some_and(|bv| fits(bv.as_deref().unwrap_or(""))))
            };
            if !merged.accepts_module(pkg, v) && !elsewhere() {
                let lines = conflict_message(pkg, why.get(pkg).map(Vec::as_slice).unwrap_or_default());
                let lines = lines.split_once('\n').map_or("", |(_, l)| l);
                bail!("cpanfile.snapshot isn't written: {} has {pkg} {v}, which doesn't satisfy every requirement on it:\n{lines}This is a bug in bead.\n", a.distname());
            }
        }
    }
    Ok(())
}

/// What changed in the snapshot, by dist name: added, removed, or another version.
/// `direct`: the dists (Foo-1.0) of the cpanfile's own requirements.
fn dist_changes(old: &[String], new: &[String], direct: &HashSet<String>) -> Vec<crate::event::Change> {
    let split = split_distvname;
    let olds: HashSet<&String> = old.iter().collect();
    let news: HashSet<&String> = new.iter().collect();
    let mut by_name: BTreeMap<String, crate::event::Change> = BTreeMap::new();
    for (d, is_old) in old.iter().filter(|d| !news.contains(d)).map(|d| (d, true)).chain(new.iter().filter(|d| !olds.contains(d)).map(|d| (d, false))) {
        let (name, v) = split(d);
        let c = by_name.entry(name.clone()).or_insert_with(|| crate::event::Change { name, old: None, new: None, direct: false });
        let v = v.unwrap_or_default();
        if is_old {
            c.old = Some(v);
        } else {
            c.new = Some(v);
        }
        c.direct |= direct.contains(d);
    }
    by_name.into_values().collect()
}

pub fn main(mut args: Vec<String>) -> ExitCode {
    let mut verbose = false;
    if args.first().map(|a| a.as_str()) == Some("exec") {
        return match Runner::new().and_then(|r| r.execute(&args[1..])) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }
    // `run COMMAND ARGS...`: what follows the command is its own (`run perl --version`), so
    // carmel's options are only read before it (`run --help` is still carmel's)
    let run_args = args
        .iter()
        .position(|a| !a.starts_with('-'))
        .filter(|&i| args[i] == "run" && args.get(i + 1).is_some_and(|c| !c.starts_with('-')))
        .map(|i| args.split_off(i + 1));
    // Getopt::Long pass_through, permute: these are taken from anywhere; bead's own commands
    // also take -q and -vv (set_native_verbosity read them)
    let mut cmd_override = None;
    let native_levels = native() && args.first().is_none_or(|c| takes_verbosity(c));
    args.retain(|a| match a.as_str() {
        "-q" | "--quiet" if native_levels => false,
        "-vv" if native_levels => {
            verbose = true;
            false
        }
        "-h" | "--help" => {
            cmd_override = Some("help");
            false
        }
        "--version" => {
            cmd_override = Some("version");
            false
        }
        "-v" | "--verbose" => {
            verbose = true;
            false
        }
        "--no-verbose" | "--noverbose" => {
            verbose = false;
            false
        }
        _ => true,
    });
    if cmd_override == Some("help")
        && let Some(text) = args.first().and_then(|c| {
            if native() { command_help(c) } else { carmel_command_help(c) }
        })
    {
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    if let Some(c) = cmd_override {
        args.insert(0, c.to_string());
    }
    let cmd = if args.is_empty() { "install".to_string() } else { args.remove(0) };
    let app = App::new(verbose);
    // one install at a time per project; `bead run` waits on it too (PER-136). Every
    // command that writes the snapshot takes it: test-deps pins its dists there, and
    // audit --fix updates
    let writes_snapshot = match cmd.as_str() {
        "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "test-deps" => true,
        "audit" => args.iter().any(|a| a == "--fix"),
        _ => false,
    };
    let _lock = if native() && writes_snapshot {
        match crate::project_state::lock() {
            Ok(l) => Some(l),
            Err(e) => return die(anyhow!("{}: {e}\n", in_root(NATIVE_DIR).join("lock").display())),
        }
    } else {
        None
    };

    if cmd == "run" {
        let args = run_args.unwrap_or(args);
        return match Runner::new().and_then(|r| r.run(&args)) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }

    let res = match cmd.as_str() {
        "help" => app.cmd_help(),
        "version" => app.cmd_version(),
        "install" => app.cmd_install(&args),
        "update" => app.cmd_update(&args),
        "pin" => Err(anyhow!("carmel pin is deprecated. Use `carmel update {}` instead\n", args.join(" "))),
        "inject" => app.cmd_inject(&args),
        "reinstall" => app.cmd_reinstall(&args),
        "list" if native() && args.iter().any(|a| a == "--outdated") => app.cmd_list_outdated(),
        "audit" if native() => app.cmd_audit(&args),
        "list" => app.cmd_list(),
        "tree" => app.cmd_tree_args(&args),
        "show" | "info" => app.cmd_show(args.first().map(|s| s.as_str())),
        "find" => app.cmd_find(args.first().map(|s| s.as_str()), args.get(1).map(|s| s.as_str())),
        "look" => app.cmd_look(args.first().map(|s| s.as_str())),
        "env" => Runner::new().map(|r| r.print_env(false)),
        "export" => Runner::new().map(|r| r.print_env(true)),
        "rollout" => app.cmd_rollout_args(&args),
        "add" => app.cmd_add(&args),
        "remove" | "rm" => app.cmd_remove(&args),
        "package" | "bundle" | "vendor" => app.cmd_package(),
        "index" => app.cmd_index(),
        "diff" if native() => app.cmd_diff_native(&args),
        "diff" => app.cmd_diff(),
        "test-deps" => app.cmd_test_deps(&args),
        "difftool" => app.cmd_difftool(&args),
        other => Err(anyhow!("Can't find command '{other}': run `carmel help` to see the list of commands.\n")),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => die(e),
    }
}

fn die(e: anyhow::Error) -> ExitCode {
    let msg = e.to_string();
    if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    ExitCode::from(1)
}

use crate::{cache_dir, bead_home};

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

// ---- environment ------------------------------------------------------------------

struct App {
    verbose: bool,
    /// install --frozen: everything must come from cpanfile.snapshot
    frozen: std::cell::Cell<bool>,
    /// `install`: a requirement new to the snapshot resolves to CPAN's latest (Carmel #65);
    /// `update` pins and reuses as before
    prefer_latest: std::cell::Cell<bool>,
    /// build.log of the last build that failed
    build_failure: std::cell::RefCell<Option<PathBuf>>,
    /// the last build's dists that stopped because a dependency failed (Engine::bailed)
    bailed: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules whose archive or repository couldn't be fetched, and why;
    /// and those no source could be asked about, with the network errors (PER-164)
    fetch_failed: std::cell::RefCell<BTreeMap<String, String>>,
    unreachable: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules no release of which, in the range asked, runs on the
    /// cpanfile's requires 'perl': module => (range, the lowest perl one needs) (PER-35)
    perl_refused: std::cell::RefCell<BTreeMap<String, (String, String)>>,
    /// the last `search_module` found the module, but no release it allows runs on the perl
    /// ceiling: not "Can't find it on CPAN" (the engine says why)
    perl_unfit: std::cell::Cell<bool>,
    /// `bead update` of everything: the test requirements `bead test-deps` pinned go too, so
    /// its next run resolves them afresh (PER-75)
    full_update: std::cell::Cell<bool>,
    perl: OnceLock<Perl>,
    repo: std::cell::RefCell<Option<std::rc::Rc<Repository>>>,
    core: OnceLock<HashMap<String, String>>,
    /// the cpanfile, parsed once per run
    cpanfile: OnceLock<std::result::Result<CpanFile, String>>,
    http: Http,
    /// running as `carton`: its settings and conventions
    carton: Option<carton::Settings>,
}

impl App {
    fn new(verbose: bool) -> App {
        App { verbose, frozen: Default::default(), prefer_latest: Default::default(), build_failure: Default::default(), bailed: Default::default(), fetch_failed: Default::default(), unreachable: Default::default(), perl_refused: Default::default(), perl_unfit: Default::default(), full_update: Default::default(), perl: OnceLock::new(), repo: Default::default(), core: OnceLock::new(), cpanfile: OnceLock::new(), http: Http::new(), carton: None }
    }

    fn perl(&self) -> &Perl {
        self.perl.get_or_init(|| match Perl::find(None) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("! {e:#}");
                std::process::exit(1);
            }
        })
    }

    fn perl_arch(&self) -> String {
        format!("{}-{}", self.perl().cfg("version"), self.perl().archname)
    }

    /// <BEAD_HOME>/builds/<perl version>-<archname>
    fn builds_dir(&self) -> PathBuf {
        bead_home().join("builds").join(self.perl_arch())
    }

    fn repo(&self) -> std::rc::Rc<Repository> {
        let mut r = self.repo.borrow_mut();
        if r.is_none() {
            crate::trace::mark(|| "loading the artifact repository".into());
            *r = Some(std::rc::Rc::new(Repository::load(&self.builds_dir())));
            crate::trace::mark(|| "artifact repository loaded".into());
        }
        r.as_ref().unwrap().clone()
    }

    fn reload_repo(&self) {
        *self.repo.borrow_mut() = None;
    }

    fn cpanfile_path(&self) -> PathBuf {
        if native() {
            return crate::project_state::project().cpanfile;
        }
        if let Some(c) = &self.carton {
            if let Some(p) = &c.cpanfile {
                return p.clone();
            }
        } else if let Ok(p) = std::env::var("PERL_CARMEL_CPANFILE") {
            return PathBuf::from(p);
        }
        project_cpanfile().unwrap_or_else(|| PathBuf::from("cpanfile"))
    }

    fn cpanfile(&self) -> Result<CpanFile> {
        self.cpanfile
            .get_or_init(|| {
                let path = self.cpanfile_path();
                if !path.exists() {
                    return Err("Can't locate 'cpanfile' to load module list.\n".into());
                }
                let mut cf = CpanFile::load(&path, Some(&self.perl().path)).map_err(|e| e.to_string())?;
                // a relative file: mirror is relative to the cpanfile's real path (Carmel #91, PER-189)
                cf.absolute_mirrors(&path).map_err(|e| e.to_string())?;
                Ok(cf)
            })
            .clone()
            .map_err(|e| anyhow!(e))
    }

    /// The project whose `vendor/prefs` its builds follow: the cpanfile's directory, found
    /// as the cpanfile is (walking up from a subdirectory, as Carton and Carmel do)
    fn prefs_root(&self) -> Option<PathBuf> {
        let p = std::path::absolute(self.cpanfile_path()).unwrap_or_else(|_| self.cpanfile_path());
        p.parent().map(Path::to_path_buf)
    }

    fn snapshot_path(&self) -> PathBuf {
        let p = std::path::absolute(self.cpanfile_path()).unwrap_or_else(|_| self.cpanfile_path());
        PathBuf::from(format!("{}.snapshot", p.display()))
    }

    fn snapshot(&self) -> Result<Option<Snapshot>> {
        let p = self.snapshot_path();
        if p.exists() {
            Ok(Some(Snapshot::load(&p).map_err(|e| anyhow!("{}: {}", p.display(), e))?))
        } else {
            Ok(None)
        }
    }

    /// cpanfile requires for runtime, test and develop, merged (as `carton`, with every
    /// feature's too: the snapshot pins all of them; Carmel has no features).
    fn requirements(&self) -> Result<Requirements> {
        self.requirements_without(&[], &[])
    }

    /// bead's native commands: the cpanfile features installed (on @INC, in local/), as uv
    /// installs extras: bead.toml's `features`, else none, unless asked for. `bead install
    /// --feature NAME` / `--all-features` / `--no-features` choose them; the other commands
    /// keep what the last install chose explicitly (.bead/env.json), and follow bead.toml
    /// when the last install inherited them (`FeatureChoice`).
    fn selected_features(&self) -> Result<Vec<String>> {
        Ok(self.selected_features_from()?.0)
    }

    /// `selected_features`, and env.json's `features_from` for them
    fn selected_features_from(&self) -> Result<(Vec<String>, &'static str)> {
        if let Some(f) = FEATURES.get() {
            return Ok(f.clone());
        }
        let names: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).collect();
        let (chosen, from, why) = match &project_opts().features {
            FeatureChoice::All => (names, FEATURES_EXPLICIT, "--all-features".to_string()),
            FeatureChoice::Explicit(want) => {
                if let Some(bad) = want.iter().find(|w| !names.contains(w)) {
                    bail!(
                        "The cpanfile has no feature '{bad}'{}\n",
                        if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) }
                    );
                }
                (want.clone(), FEATURES_EXPLICIT, if want.is_empty() { "--no-features" } else { "--feature" }.to_string())
            }
            FeatureChoice::Default => default_features(&names)?,
            FeatureChoice::Keep => {
                let env = std::fs::read_to_string(crate::project_state::project().env_json()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
                match env.as_ref().map(recorded_features) {
                    Some((last, true)) => (last.into_iter().filter(|n| names.contains(n)).collect(), FEATURES_EXPLICIT, "chosen by an earlier bead install, in env.json".to_string()),
                    _ => default_features(&names)?,
                }
            }
        };
        crate::trace::mark(|| format!("setting install.features = [{}] ({why})", chosen.join(", ")));
        Ok(FEATURES.get_or_init(|| (chosen, from)).clone())
    }

    /// `requirements`, leaving out the given phases and features. Kept apart, so a cpanfile
    /// `feature 'test'` is not the test phase (PER-189); `carton install --without` names
    /// both in one list, as Carton does (`runtime_set`).
    fn requirements_without(&self, phases: &[&str], features: &[String]) -> Result<Requirements> {
        let cf = self.cpanfile()?;
        let prereqs = if self.carton.is_some() || native() {
            let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).filter(|n| !features.contains(n)).collect();
            cf.prereqs_with(&feats)?
        } else {
            cf.prereqs.clone()
        };
        let phases: Vec<&str> = ["runtime", "test", "develop"].into_iter().filter(|p| !phases.contains(p)).collect();
        prereqs.merged_requirements(&phases, "requires", Some("the cpanfile")).map_err(|e| anyhow!("{e}\n"))
    }

    /// The lowest perl the cpanfile's `requires 'perl'` allows, read as CPAN::Meta and the
    /// perl selection (perls::for_cpanfile) read it: 5.036 or v5.36.0; 5.36 is 5.360. For
    /// bead's own commands: `bead carmel` and `bead carton` lock as Carmel and Carton do. None
    /// without one.
    fn min_perl(&self) -> Option<Version> {
        if !native() {
            return None;
        }
        let cf = self.cpanfile().ok()?;
        let want = cf.prereqs.get("runtime", "requires")?.get("perl")?.clone();
        Requirement::parse(&crate::store::decimal_perl_version(&want)).ok()?.minimum.filter(|v| !v.is_zero())
    }

    /// With `requires 'perl'`, the modules core in every perl from that one up, each at its
    /// lowest version among them (PER-47); None without one.
    fn core_floor(&self) -> Option<crate::perl::CoreList> {
        let m = self.min_perl()?;
        Some(crate::perl::CoreList::load_for(self.perl(), Some(&format!("{}+", m.canonical())))).filter(|c| c.known)
    }

    /// The core modules and their versions ("" for undef) the snapshot can leave out: this
    /// perl's, or when the cpanfile has `requires 'perl'`, those core in every perl from that
    /// version up, each at its lowest version among them, so the snapshot installs on all of
    /// them (PER-47; bead's own commands only). Not a deprecated one: it leaves core in a later
    /// perl, so the snapshot pins it. The engine counts core by the same rule
    /// (`perl::core_count`, with the same list as its floor, or self-contained on this perl's).
    /// Cached per perl.
    fn core(&self) -> &HashMap<String, String> {
        self.core.get_or_init(|| self.core_floor().unwrap_or_else(|| crate::perl::CoreList::load(self.perl())).satisfying())
    }

    // ---- resolution -----------------------------------------------------------------

    fn resolver<'a>(&'a self, repo: &'a Repository, snapshot: Option<&'a Snapshot>) -> Resolver<'a> {
        // cpanfile `dist`, `url` and `git` options pin a module to builds from there, whatever
        // else satisfies it (PER-90)
        let pins = self
            .cpanfile()
            .ok()
            .map(|cf| {
                cf.options
                    .iter()
                    .filter_map(|(m, o)| {
                        let pin = if let Some(g) = &o.git {
                            Pin::Git(g.clone(), o.git_ref.clone())
                        } else if let Some(u) = &o.url {
                            Pin::Url(self.local_url(u))
                        } else {
                            Pin::dist(o.dist.as_ref()?)
                        };
                        Some((m.clone(), pin))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let build_opts = self.cpanfile().ok().map(|cf| cf.options.iter().filter(|(_, o)| o.build_key().is_some()).map(|(m, o)| (m.clone(), o.clone())).collect()).unwrap_or_default();
        let prefs = crate::distroprefs::for_project(self.prefs_root().as_deref());
        Resolver { repo, snapshot, core: self.core(), perl: self.perl(), prefs, latest: None, latest_index: OnceLock::new(), pins, build_opts, why: Default::default(), frozen: self.frozen.get(), allowed: None, chosen: None, constraints: vec![], perl_ceiling: None, graph: Default::default() }
    }

    /// The CPAN index, to check a requirement that isn't in the snapshot against CPAN's
    /// latest rather than whatever the local artifact repository happens to have (Carmel #65).
    /// A mirror's 02packages, fetched (or read from the hour-old cache) and parsed once per
    /// run per mirror; None if it can't be had.
    fn mirror_index(&self, mirror: &str) -> Option<std::sync::Arc<crate::index::PackagesIndex>> {
        self.mirror_index_result(mirror).ok()
    }

    /// A mirror's index, or why it couldn't be fetched
    fn mirror_index_result(&self, mirror: &str) -> Result<std::sync::Arc<crate::index::PackagesIndex>, String> {
        type Indexes = std::sync::Mutex<HashMap<String, Result<std::sync::Arc<crate::index::PackagesIndex>, String>>>;
        static INDEXES: OnceLock<Indexes> = OnceLock::new();
        let key = mirror.trim_end_matches('/').to_string();
        let mut map = INDEXES.get_or_init(Default::default).lock().unwrap();
        map.entry(key.clone())
            .or_insert_with(|| {
                crate::index::mirror_index(&self.http, &cache_dir(), &key, std::time::Duration::from_secs(3600))
                    .map(std::sync::Arc::new)
                    .map_err(|e| crate::log::mask_uri_passwords(&e.to_string()))
            })
            .clone()
    }

    /// The command the user ran, for the commands an error suggests: `bead` for bead's own
    /// commands, `carmel` or `carton` under those front ends
    fn prog(&self) -> &'static str {
        if native() {
            "bead"
        } else if self.carton.is_some() {
            "carton"
        } else {
            "carmel"
        }
    }

    /// What rebuilds `package`'s artifact `how`: Carmel's reinstall. bead's own commands and
    /// Carton have none: the lock at `lock` is what to check
    fn reinstall_hint(&self, package: &str, how: &str, lock: &Path) -> String {
        match self.prog() {
            "carmel" => format!("`carmel reinstall {package}` rebuilds it {how}."),
            _ => format!("if {} changed by mistake, restore it from version control.", lock.display()),
        }
    }

    /// Why `module` couldn't be looked up, when it's the network: the engine reached no
    /// source for it, or an index to say what's latest didn't download. Not a source the
    /// run may not ask (mirror-only, --cached): that's not asked at all.
    fn lookup_failure(&self, module: &str, mirror: Option<&str>) -> Option<Vec<String>> {
        if let Some(e) = self.unreachable.borrow().get(module) {
            return Some(e.clone());
        }
        let mut errors = vec![];
        if let Some(m) = mirror
            && let Err(e) = self.mirror_index_result(m)
        {
            errors.push(e);
        }
        if self.sources().allows(crate::sources::Service::CpanIndex)
            && let Err(e) = self.mirror_index_result(DEFAULT_MIRROR)
        {
            errors.push(e);
        }
        (!errors.is_empty()).then_some(errors)
    }

    /// Public CPAN's index, as a fallback past the project mirror: None when the run may
    /// not ask it (mirror-only, --cached; `crate::sources`)
    fn cpan_index(&self) -> Option<std::sync::Arc<crate::index::PackagesIndex>> {
        if !self.sources().allows(crate::sources::Service::CpanIndex) {
            return None;
        }
        self.mirror_index(DEFAULT_MIRROR)
    }

    /// What the run may contact (PER-155): `bead install --cached` is offline;
    /// BEAD_MIRROR_ONLY (and Carton's --cached) keeps to the project mirror. Made the
    /// process-wide mode, which the cooldown's and the perl ceiling's lookups go by.
    fn sources(&self) -> crate::sources::Sources {
        use crate::sources::{Mode, Sources};
        let mode = if cached() || package_cached() {
            Mode::Offline
        } else if std::env::var_os("BEAD_MIRROR_ONLY").is_some() || self.carton.as_ref().is_some_and(|c| c.mirror_only) {
            Mode::MirrorOnly
        } else {
            Mode::Normal
        };
        // the mirror says whether mirror-only keeps to public CPAN or a DarkPAN; not read
        // otherwise (it loads the cpanfile)
        let s = Sources::new(mode, if mode == Mode::MirrorOnly { self.mirror() } else { None }.as_deref());
        crate::sources::restrict(&s);
        s
    }

    /// The index that says what "latest" is: the project's mirror if it has one, else CPAN.
    fn latest_index(&self, mirror: Option<&str>) -> Option<std::sync::Arc<crate::index::PackagesIndex>> {
        match mirror {
            Some(m) => self.mirror_index(m),
            None => self.cpan_index(),
        }
    }

    /// Resolve the cpanfile against the artifact repository. A missing artifact is an error (you need to
    /// run install first).
    fn graph(&self) -> Result<ResolvedGraph> {
        let repo = self.repo();
        let snapshot = self.snapshot()?;
        if let Some(s) = &snapshot {
            repo.preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        let mut root = self.requirements()?;
        let mut missing_err = None;
        let resolver = self.resolver(&repo, snapshot.as_ref());
        resolver.resolve(&mut root, &mut |_, _| {}, &mut |m, v, _| {
            if missing_err.is_none() {
                let install = if native() { "bead install" } else { "carmel install" };
                missing_err = Some(format!("Can't find an artifact for {m} => {v}\nYou need to run `{install}` first to get the modules installed and artifacts built.\n"));
            }
        })?;
        if let Some(e) = missing_err {
            bail!(e);
        }
        let rec = resolver.graph.into_inner();
        Ok(ResolvedGraph { repo: repo.clone(), rec })
    }

    fn resolved(&self) -> Result<Vec<PathBuf>> {
        Ok(self.graph()?.paths())
    }

    /// The runtime closure of the cpanfile's requirements in the resolved graph: what goes on
    /// @INC and into local/ (`ResolvedGraph::runtime_closure`), in the resolver's order.
    fn runtime_set(&self, g: &ResolvedGraph) -> Result<Vec<PathBuf>> {
        let reqs = match &self.carton {
            // Carton's --without names phases and features alike
            Some(c) => self.requirements_without(&c.without.iter().map(String::as_str).collect::<Vec<_>>(), &c.without)?,
            // the features bead install didn't choose stay in the artifact repository and the snapshot
            None if native() => {
                let chosen = self.selected_features()?;
                let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
                self.requirements_without(&[], &left_out)?
            }
            None => self.requirements()?,
        };
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    /// bead install -L DIR: what goes into DIR. The runtime requirements of the selected
    /// features and their runtime closure; the test and develop requirements only with
    /// --with-test and --with-develop (`carmel rollout` copies all three: `runtime_set`). The install still builds every
    /// phase, and @INC (`runtime_set`) still has them for bead exec.
    fn deploy_set(&self, g: &ResolvedGraph) -> Result<Vec<PathBuf>> {
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        let o = project_opts();
        let phases: Vec<&str> = [("test", o.with_test), ("develop", o.with_develop)].into_iter().filter(|(_, with)| !with).map(|(p, _)| p).collect();
        let reqs = self.requirements_without(&phases, &left_out)?;
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    fn resolved_runtime(&self) -> Result<Vec<PathBuf>> {
        self.runtime_set(&self.graph()?)
    }

    // ---- building -------------------------------------------------------------------

    fn mirror(&self) -> Option<String> {
        if cached() {
            let base = std::path::absolute(self.cpanfile_path()).ok()?.parent()?.to_path_buf();
            return Some(crate::http::file_url(&base.join("vendor/cache")));
        }
        if let Some(m) = self.carton.as_ref().and_then(|c| c.mirror.clone()) {
            return Some(m);
        }
        // made absolute when the cpanfile is read: see App::cpanfile
        self.cpanfile().ok().and_then(|c| c.mirrors.first().cloned())
    }

    /// The project mirror alone: mirror-only (`App::sources`), or `install --cached`, whose
    /// mirror is vendor/cache
    fn mirror_only(&self) -> bool {
        cached() || self.sources().mode == crate::sources::Mode::MirrorOnly
    }

    /// The mirrors a build fetches from, in order: the project mirror first, then CPAN
    /// (Carmel #55); BEAD_MIRROR_ONLY=1 for DarkPAN-only
    fn mirrors(mirror: Option<&str>, mirror_only: bool) -> Vec<String> {
        match mirror {
            Some(m) if mirror_only => vec![m.to_string()],
            Some(m) => vec![m.to_string(), DEFAULT_MIRROR.into()],
            None => vec![DEFAULT_MIRROR.into()],
        }
    }

    /// The download cache's copies of a dist's archive, from the mirrors a build would have
    /// fetched it from, in that order: the `mirror` of a cpanfile `dist` pin to it, else the
    /// project's. Only those mirrors' namespaces: another mirror's archive at the same PAUSE
    /// path (another team's DarkPAN, a host-wide namespace from before PER-149) isn't this
    /// dist's (PER-176)
    fn cached_archives(&self, pathname: &str) -> Vec<PathBuf> {
        self.archive_mirrors(pathname).iter().filter_map(|m| crate::engine::mirror_archive(&cache_dir(), m, pathname)).filter(|p| p.is_file()).collect()
    }

    /// The mirrors a build fetches a dist's archive from, in order: the `mirror` of a
    /// cpanfile `dist` pin to it, else the project's
    fn archive_mirrors(&self, pathname: &str) -> Vec<String> {
        let pinned = self.cpanfile().ok().and_then(|cf| {
            cf.options.values().find(|o| o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()).as_deref() == Some(pathname)).and_then(|o| o.mirror.clone())
        });
        match pinned {
            Some(m) => vec![m],
            None => Self::mirrors(self.mirror().as_deref(), self.mirror_only()),
        }
    }

    /// Download a dist's archive into the download cache, from its mirrors in the order a
    /// build would (`archive_mirrors`), into that mirror's namespace; checked against the
    /// lock's hash, when it has one, before it goes in. For `bead package` when the cache
    /// has no copy: None when no mirror has it.
    fn fetch_archive(&self, pathname: &str, want: Option<&String>) -> Result<Option<PathBuf>> {
        let mut failed = None;
        for m in self.archive_mirrors(pathname) {
            // a file: mirror isn't cached: its own file was looked for already
            if crate::http::file_url_path(&m).is_some() {
                continue;
            }
            let Some(dest) = crate::engine::mirror_archive(&cache_dir(), &m, pathname) else { continue };
            let url = format!("{}/authors/id/{pathname}", m.trim_end_matches('/'));
            std::fs::create_dir_all(dest.parent().unwrap_or(Path::new(".")))?;
            let tmp = crate::atomic::temp_path(&dest);
            match self.http.download(&url, &tmp) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    failed = Some(anyhow!("{}: {e:#}", crate::log::mask_uri_passwords(&url)));
                    continue;
                }
            }
            if let Some(want) = want {
                let got = crate::perls::sha256_file(&tmp);
                if !got.as_ref().is_ok_and(|h| h == want) {
                    let _ = std::fs::remove_file(&tmp);
                    bail!(
                        "{} has sha256 {}, but {} says {want}. Check where the archive came from.\n",
                        crate::log::mask_uri_passwords(&url),
                        got.map_err(|e| e.to_string()).unwrap_or_else(|e| e),
                        self.integrity_path().display()
                    );
                }
            }
            if let Err(e) = std::fs::rename(&tmp, &dest) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            return Ok(Some(dest));
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }

    /// Build what's missing into the artifact repository (Carmel::Builder->install).
    /// `constraints`: (module, requirement) pairs that narrow a module without asking for it
    /// (see `Constraint`). `perl_ceiling`: pass over releases that need a newer perl than
    /// the cpanfile's `requires 'perl'` before building them (PER-35)
    fn build(&self, reqs: &Requirements, snapshot: Option<&Snapshot>, mirror: Option<String>, rebuild: bool, constraints: &[Constraint], perl_ceiling: bool) -> Result<Vec<PathBuf>> {
        let home = bead_home();
        let tmp = home.join("tmp").join(format!("carmel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let lib = tmp.join("perl5");

        let po = project_opts();
        let mirror_only = self.mirror_only();
        let mirrors = Self::mirrors(mirror.as_deref(), mirror_only);
        // cpanfile dist/url options (Carmel #72, #96): build those from where the cpanfile says.
        // A `dist` pin is built by its module's name: the engine takes the dist from the
        // module's options, with its `mirror` and build options (PER-166)
        let cf = self.cpanfile().ok();
        let mut targets = vec![];
        for (module, req) in &reqs.map {
            if module == "perl" {
                continue;
            }
            let opt = cf.as_ref().and_then(|c| c.options_for(module));
            targets.push(match opt.and_then(|o| o.url.as_deref()) {
                Some(url) => self.local_url(url),
                _ if req == "0" || req.is_empty() => module.clone(),
                _ => format!("{module}~{req}"),
            });
        }
        let defaults = crate::options::Options::default();
        let opts = crate::options::Options {
            quiet: !self.verbose,
            jobs: po.jobs.map(|j| j.max(1)).unwrap_or(defaults.jobs),
            force: po.force,
            skip_installed: !po.force,
            // a requirement core already satisfies isn't built: the lib is self-contained, so
            // only core counts, as with Carmel's `cpanm --installdeps`
            keep_satisfying_targets: if po.force { crate::options::KeepSatisfying::No } else { crate::options::KeepSatisfying::All },
            quiet_satisfied_targets: true,
            mirror_only: mirror.is_some() && mirror_only,
            mirrors,
            notest: !tests_on(),
            // a lib of its own, which the artifact never installs into: dependencies come
            // from the artifact repository, and its path is what fix_staging_paths rewrites
            local_lib: Some(std::path::absolute(&lib).unwrap_or(lib.clone()).to_string_lossy().into_owned()),
            self_contained: true,
            pod2man: false,
            // the snapshot's pins are searched first (handed over in memory below); past them,
            // the mirrors, unless frozen
            cascade_search: snapshot.is_some() && !self.frozen.get(),
            argv: targets,
            artifact_repo: Some(self.builds_dir()),
            pin_configure_deps: true,
            rebuild,
            no_summary: native(),
            // bead's own commands: its output levels; -vv streams the builds' output
            live: native(),
            verbose: native() && crate::event::verbosity() == Some(crate::event::Verbosity::Raw),
            // the dists are built into the artifact repository, not installed: bead's own
            // commands say so (Carmel and Carton print cpanm's "Successfully installed")
            store_install: native(),
            mirror_first: mirror.is_some() && !mirror_only,
            // the project's own recipes (vendor/prefs); a script's or a tool's environment
            // has none
            prefs_project: self.prefs_root(),
            ..defaults
        };
        let mut engine = crate::engine::Engine::new(opts, crate::engine::Paths { home, cache_dir: cache_dir(), perl: Some(self.perl().clone()) })?;
        if let Some(s) = snapshot {
            engine.set_local_index("cpanfile.snapshot", crate::index::PackagesIndex::from_entries(snapshot_packages(s, false).into_iter().map(|(p, (v, path))| (p, v.filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into()), path))));
        }
        if let Some(cf) = cf {
            engine.set_cpanfile_options(cf);
        }
        // the engine counts core as the resolver does, so it builds what the snapshot pins
        if let Some(c) = self.core_floor() {
            engine.set_core_floor(c);
        }
        if integrity_enabled() {
            engine.set_integrity(read_integrity(&self.integrity_path())?);
        }
        engine.set_constraints(&constraints.iter().map(|c| (c.module.clone(), c.req.clone())).collect::<Vec<_>>());
        // the release's META says which perl it needs; MetaCPAN, which perl the older ones
        // need. Not with --cached (offline, vendor/cache has what it has) or --frozen (the
        // snapshot decides): the check after the build still stands
        if perl_ceiling && let Some(v) = self.perl_ceiling() {
            engine.set_perl_ceiling(v, !native());
        }
        let ok = engine.run();
        BUILT.fetch_add(engine.built_count(), std::sync::atomic::Ordering::Relaxed);
        if !ok {
            crate::log::print_failures(project_opts().show_build_log);
        }
        let artifacts = engine.artifacts();
        let log = engine.log_path();
        *self.bailed.borrow_mut() = engine.bailed();
        *self.fetch_failed.borrow_mut() = engine.fetch_failures();
        *self.unreachable.borrow_mut() = engine.unreachable();
        *self.perl_refused.borrow_mut() = engine.perl_refused();
        drop(engine);
        let _ = std::fs::remove_dir_all(&tmp);
        self.reload_repo();
        // remembered so that a resulting "Can't find an artifact" points at the real failure
        *self.build_failure.borrow_mut() = (!ok).then_some(log);
        Ok(artifacts)
    }

    /// A local cpanfile url as a path; CpanFile::load already made it absolute. Its real
    /// path, so two urls naming one file (through a symlinked directory) are one target, and
    /// pin the same artifact (PER-192)
    fn local_url(&self, url: &str) -> String {
        match crate::http::file_url_path(url).and_then(Result::ok) {
            Some(p) => std::fs::canonicalize(&p).unwrap_or(p).display().to_string(),
            None => url.to_string(),
        }
    }

    /// The distribution on CPAN for a module (latest, or matching `version`). None when
    /// there's none, or none the cooldown or the cpanfile's requires 'perl' is known to allow.
    fn search_module(&self, module: &str, version: Option<&str>) -> Option<(String, String)> {
        use crate::sources::Service;
        // mirror-only and --cached: the mirror only, no CPAN index, cpanmetadb or MetaCPAN
        // (PER-155: a DarkPAN's package names stay off them)
        let sources = self.sources();
        // and whether it's from public CPAN, whose releases MetaCPAN dates (PER-202)
        let latest = || {
            let mirror = self.mirror();
            let from_mirror = mirror.as_ref().and_then(|m| Some((self.mirror_index(m)?.lookup(module)?, crate::cooldown::public_cpan(m))));
            from_mirror.or_else(|| Some((self.cpan_index()?.lookup(module)?, true)))
        };
        let (found, public) = match version {
            // the latest, when it satisfies `v`, is what the history would give (PER-64)
            Some(v) if let Some(f) = latest().filter(|(f, _)| Requirement::parse(v).is_ok_and(|r| r.accepts_str(f.version.as_deref().filter(|x| *x != "undef").unwrap_or("0")))) => Some(f),
            Some(v) => sources
                .allows(Service::MetaDB)
                .then(|| crate::index::search_cpanmetadb(&self.http, "https://cpanmetadb.plackperl.org/v1.0/", module, Some(v), false).ok().flatten())
                .flatten()
                .or_else(|| sources.allows(Service::MetaCPAN).then(|| crate::index::search_metacpan(&self.http, module, Some(v), false).ok().flatten()).flatten())
                .map(|f| (f, true)),
            None => latest(),
        }?;
        // a cooldown (PER-91): the newest release old enough, unless an exact version was asked
        let found = match version {
            _ if !crate::cooldown::applies(module, Some(&crate::cooldown::dist_name(&found.distfile))) => found,
            Some(v) if v.trim_start().starts_with("==") => found,
            _ => {
                let path = crate::dist::expand_pause_path(&found.distfile);
                let cool = || crate::cooldown::human(crate::cooldown::secs());
                match crate::cooldown::release_date(&self.http, &cache_dir(), &path) {
                    // not known: too new, when it's public CPAN's
                    None if public => {
                        let below = found.version.clone().unwrap_or_default();
                        let older = crate::cooldown::older_release(&self.http, &cache_dir(), module, version, &below);
                        if crate::cooldown::first_mention(module) {
                            let tail = if older.is_some() { "" } else { ": no older release with a known date fits" };
                            say_or_print(&format!("Skipping {module} {below}: {} (cooldown {}){tail}", crate::cooldown::unknown_date(), cool()));
                        }
                        older?
                    }
                    Some(date) if crate::cooldown::too_new(date) => {
                        let below = found.version.clone().unwrap_or_default();
                        let older = crate::cooldown::older_release(&self.http, &cache_dir(), module, version, &below);
                        let cool = crate::cooldown::human(crate::cooldown::secs());
                        match older {
                            Some(o) => {
                                // what's used shows in the changes; a newer pin stays (no downgrade)
                                say_or_print(&format!("Skipping {} {below}, released {} ago (cooldown {cool})", module, crate::cooldown::age(date)));
                                o
                            }
                            None => {
                                say_or_print(&format!("Skipping {} {below}, released {} ago (cooldown {cool}): no older release fits", module, crate::cooldown::age(date)));
                                return None;
                            }
                        }
                    }
                    _ => found,
                }
            }
        };
        // PER-35: the newest release that runs on the cpanfile's requires 'perl' (the engine
        // passes the newer ones over too, but only within what this asks for)
        let found = match self.perl_ceiling() {
            Some(min) if !version.is_some_and(|v| v.trim_start().starts_with("==")) => {
                let (http, cache) = (&self.http, cache_dir());
                let path = crate::dist::expand_pause_path(&found.distfile);
                if crate::cooldown::release_perl(http, &cache, &path).is_some_and(|p| !p.is_empty() && crate::engine::perl_too_new(&p, &min)) {
                    let below = found.version.clone().unwrap_or_default();
                    crate::trace::mark(|| format!("{} needs a newer perl than {}: looking for an older {module}", found.distfile, min.canonical()));
                    // none known to fit: no floor, so the requirement stays as asked, and the
                    // engine (no release in it runs on the perl) or the check after the build says why
                    let older = crate::cooldown::older_release_for_perl(http, &cache, module, Some(&crate::cooldown::dist_name(&found.distfile)), version, &below, &min);
                    self.perl_unfit.set(older.is_none());
                    older?
                } else {
                    found
                }
            }
            _ => found,
        };
        let path = crate::dist::expand_pause_path(&found.distfile);
        let info = crate::dist::DistnameInfo::new(&path);
        Some((info.distvname, found.version.unwrap_or_else(|| "0".into())))
    }

    /// The perl releases that need a newer one are passed over for, as they're picked
    /// (PER-35): bead's own commands, the cpanfile's `requires 'perl'`; `bead carmel` and
    /// `bead carton`, the perl in use (PER-134), where Carmel and Carton would build the
    /// newest and fail. Not with --frozen (the snapshot decides) or --cached (offline:
    /// vendor/cache has what it has)
    fn perl_ceiling(&self) -> Option<Version> {
        let v = if native() { self.min_perl() } else { Version::parse(&self.perl().version) };
        v.filter(|_| !self.frozen.get() && !cached())
    }

    /// bead's own commands: why `module` (wanted as `req`) has no artifact after a build
    fn explain_missing(&self, module: &str, req: &str, mirror: Option<&str>) -> String {
        // its archive or repository didn't download: that's why, not its build (PER-164)
        if let Some(why) = self.fetch_failed.borrow().get(module) {
            let src = self.cpanfile().ok().and_then(|cf| cf.options.get(module).and_then(|o| o.url.clone().or_else(|| o.git.clone()).or_else(|| o.dist.clone())));
            let from = src.map(|s| format!(" (from {})", crate::log::mask_uri_passwords(&s))).unwrap_or_default();
            let why = if why.is_empty() { String::new() } else { format!(": {why}") };
            return format!("error: {module}{from} couldn't be fetched{why}\n");
        }
        // the cpanfile names where it comes from (dist, url, git): CPAN's index isn't the
        // question, its build is
        if let Some(src) = self.cpanfile().ok().and_then(|cf| cf.options.get(module).and_then(|o| o.url.clone().or_else(|| o.git.clone()).or_else(|| o.dist.clone()))) {
            let base = src.trim_end_matches('/').rsplit('/').next().unwrap_or(&src).to_string();
            let name = [".tar.gz", ".tgz", ".tar.bz2", ".zip", ".git"].iter().find_map(|x| base.strip_suffix(x)).unwrap_or(&base).to_string();
            if let Some(deps) = self.bailed.borrow().get(&name) {
                let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
            }
            let src = crate::log::mask_uri_passwords(&src);
            return match self.build_failure.borrow().as_ref() {
                Some(log) => format!("error: {module} (from {src}) failed to build\n  build log: {}\n", log.display()),
                None => format!("error: {module} (from {src}) didn't install\n"),
            };
        }
        if let Some(e) = self.explain_perl_refused(module) {
            return e;
        }
        let req = Requirement::parse(req).unwrap_or_default();
        let latest = mirror
            .and_then(|m| self.mirror_index(m)?.lookup(module))
            // --cached and mirror-only: the mirror is the only source; explaining must not go
            // elsewhere (cpan_index is None then)
            .or_else(|| self.cpan_index()?.lookup(module));
        let sources = self.sources();
        match latest {
            None if cached() => format!("error: {module} isn't in vendor/cache (bead install --cached)\n"),
            // a mirror that couldn't be reached isn't "not on CPAN"
            None if let Some(errors) = self.lookup_failure(module, mirror) => {
                let list: String = errors.iter().map(|e| format!("  {e}\n")).collect();
                format!("error: {module} couldn't be looked up: no source could be reached\n{list}")
            }
            None if sources.mode != crate::sources::Mode::Normal => format!("error: {module} isn't on the project's mirror, and {}: CPAN wasn't asked\n", sources.why()),
            None => format!("error: {module} isn't on CPAN{}\n", if mirror.is_some() { " or the project's mirror" } else { "" }),
            Some(f) => {
                let v = f.version.clone().filter(|v| v != "undef").unwrap_or_else(|| "0".into());
                if req.accepts_str(&v) || req.is_any() {
                    let path = crate::dist::expand_pause_path(&f.distfile);
                    let name = crate::dist::DistnameInfo::new(&path).distvname;
                    // too new, or not dated though on public CPAN (PER-202)
                    let held = |date: Option<u64>| date.map_or(mirror.is_none_or(crate::cooldown::public_cpan), crate::cooldown::too_new);
                    if crate::cooldown::applies(module, Some(&crate::cooldown::dist_name(&f.distfile)))
                        && held(crate::cooldown::release_date(&self.http, &cache_dir(), &path))
                        && crate::cooldown::older_release(&self.http, &cache_dir(), module, Some(&req.as_string()), &v).is_none()
                    {
                        return format!(
                            "error: no release of {module} satisfies {} and is older than the cooldown ({}); the latest, {v}, is too new\n",
                            show_req(&req.as_string()),
                            crate::cooldown::human(crate::cooldown::secs())
                        );
                    }
                    // it wasn't built because what it needs failed: that's above, not its own build
                    if let Some(deps) = self.bailed.borrow().get(&name) {
                        let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                        return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
                    }
                    match self.build_failure.borrow().as_ref() {
                        Some(log) => format!("error: {name} (for {module}) failed to build\n  build log: {}\n", log.display()),
                        None => format!("error: {name} (for {module}) didn't install\n"),
                    }
                } else if cached() {
                    // vendor/cache has only what `bead package` copied: not CPAN's latest
                    format!(
                        "error: vendor/cache has {module} {v}, which doesn't satisfy {} (run `bead package` where the project installs, to add the release it needs)\n",
                        show_req(&req.as_string())
                    )
                } else {
                    format!("error: no release of {module} satisfies {} (the latest is {v})\n", show_req(&req.as_string()))
                }
            }
        }
    }

    /// bead's own commands: `module` wasn't built because no release in the range asked
    /// runs on the cpanfile's requires 'perl' (PER-35)
    fn explain_perl_refused(&self, module: &str) -> Option<String> {
        let refused = self.perl_refused.borrow();
        let (range, lowest) = refused.get(module)?;
        let min = self.min_perl()?;
        Some(format!("error: no release of {module} satisfies {} and runs on perl {}, the cpanfile's requires 'perl'; the oldest needs perl {lowest}\n", show_req(range), min.canonical()))
    }

    // ---- install / update -----------------------------------------------------------

    fn cmd_install(&self, args: &[String]) -> Result<()> {
        for a in args {
            match a.as_str() {
                // Carmel #57; --deployment is carton's name for it
                "--frozen" | "--deployment" => self.frozen.set(true),
                _ => bail!("Usage: {} install [--frozen]\n", self.prog()),
            }
        }
        self.prefer_latest.set(true);
        // read once: the resolver, the --frozen check and the integrity check share it
        let snapshot = self.snapshot()?;
        if self.frozen.get() && snapshot.is_none() {
            if native() {
                bail!("bead install --frozen installs cpanfile.snapshot, and there's none here. Run `bead install` first, and commit the snapshot.\n");
            }
            bail!("{p} install --frozen needs cpanfile.snapshot. Run `{p} install` first.\n", p = self.prog());
        }
        match snapshot {
            Some(s) => self.update_dependencies(self.requirements()?, Some(&s)),
            None => {
                if !native() {
                    println!("---> Installing modules...");
                }
                self.update_or_install(None, &[])
            }
        }
    }

    /// `add [--phase P | --test | --develop] SPEC...`: write requires lines into the cpanfile
    /// (made if there's none), then install; the cpanfile is restored if that fails.
    fn cmd_add(&self, args: &[String]) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        let AddArgs { phase, specs, guessed } = parse_add(args, &path)?;
        let old = read_cpanfile(&path)?;
        let old_text = old.as_ref().map_or("", |o| o.text.as_str());
        let adds: Vec<(String, crate::cpanfile_edit::Spec)> = specs.iter().map(|s| (phase.clone(), s.clone())).collect();
        let text = crate::cpanfile_edit::edit(&path, old_text, &self.edit_perl()?.path, &adds, &[]).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = specs.iter().map(|s| crate::cpanfile_edit::Change::Add { phase: phase.clone(), spec: s.clone() }).collect();
        self.verify_edit(&path, old.as_ref().map_or("", |o| o.text.as_str()), &text, &changes, "add")?;
        for s in &specs {
            let v = s.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
            let from = s.opts.first().map(|(_, v)| format!(" from {v}")).unwrap_or_default();
            if native() {
                crate::event::say(&format!("Adding {}{v}{from} to {}", s.module, path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
            } else {
                println!("---> Adding {}{v}{from} to {}", s.module, path.display());
            }
        }
        if native() && matches!(phase.as_str(), "build" | "configure") {
            let them = if specs.len() == 1 { "it" } else { "them" };
            crate::event::say(&format!("A project install uses only runtime, test and develop requirements, so it doesn't install {them}: {phase} requirements are for a dist's own build"));
        }
        let res = self.edit_and_install(&path, old, &text);
        if res.is_err() {
            // a source that didn't download isn't about the name (PER-164)
            let fetch = |m: &str| self.fetch_failed.borrow().contains_key(m) || self.unreachable.borrow().contains_key(m);
            for (m, src) in guessed.iter().filter(|(m, _)| !fetch(m)) {
                eprintln!("! {m} was guessed from {src}'s name; if the dist's main module is another, name it: bead add Its::Module={src}");
            }
        }
        res
    }

    /// The cpanfile line for a `bead add` SOURCE (PER-82), and whether its module name is a
    /// guess from a file or repo name (rather than named, or read from the dist's META).
    fn source_spec(cpanfile: &Path, named: Option<String>, src: &str, source: crate::cpanfile_edit::Source, git_ref: Option<&str>) -> Result<(crate::cpanfile_edit::Spec, bool)> {
        use crate::cpanfile_edit::Source;
        let from_dist = |name: &str| -> Option<String> {
            let d = crate::dist::DistnameInfo::new(name);
            let m = d.dist.replace('-', "::");
            crate::cpanfile_edit::valid_module(&m).then_some(m)
        };
        let (opts, found, guess): (Vec<(String, String)>, Option<String>, bool) = match source {
            Source::Url(u) if u.contains("://") && crate::http::file_url_path(&u).is_none() => {
                let file = u.rsplit('/').next().unwrap_or(&u).to_string();
                (vec![("url".into(), u.clone())], from_dist(&file), true)
            }
            Source::Url(p) => {
                // a `file:` url names its file %-decoded (relative ones from here)
                let p = match crate::http::file_url_path(&p) {
                    Some(f) => f.map_err(|e| anyhow!("{e}\n"))?,
                    None => match p.strip_prefix("~/") {
                        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
                        None => PathBuf::from(&p),
                    },
                };
                let abs = std::path::absolute(&p)?;
                if !abs.exists() {
                    bail!("{src}: no such file or directory\n");
                }
                // written relative to the cpanfile, so the project can move: to the directory
                // of its real path, which is where `file:rel` is read from. The file's own
                // directory is resolved too, so the two compare (a symlinked file stays the link)
                let real = std::fs::canonicalize(cpanfile).or_else(|_| std::path::absolute(cpanfile))?;
                let base = real.parent().map(Path::to_path_buf).unwrap_or_else(cwd);
                let abs = match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
                    (Some(d), Some(f)) => d.join(f),
                    _ => abs,
                };
                // `file:patches/x.tar.gz`, relative, as URI::file reads it (`file://patches/x`
                // would name a host); outside the project, `file:///abs/path`; %-encoded
                let rel = match abs.strip_prefix(&base) {
                    Ok(r) => format!("file:{}", crate::http::encode_path(r)),
                    Err(_) => crate::http::file_url(&abs),
                };
                let module = if named.is_none() { local_main_module(&abs) } else { None };
                let fallback = abs.file_name().and_then(|f| f.to_str()).and_then(from_dist);
                let guess = module.is_none();
                (vec![("url".into(), rel)], module.or(fallback), guess)
            }
            Source::Dist(d) => {
                let file = d.rsplit('/').next().unwrap_or(&d).to_string();
                (vec![("dist".into(), d.clone())], from_dist(&file), true)
            }
            Source::Git { url, git_ref: r } => {
                let r = git_ref.map(str::to_string).or(r);
                let repo = url.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or("").trim_end_matches(".git");
                let repo = repo.strip_prefix("p5-").or_else(|| repo.strip_prefix("perl5-")).or_else(|| repo.strip_prefix("perl-")).unwrap_or(repo);
                let m = repo.replace('-', "::");
                let mut opts = vec![("git".to_string(), url.clone())];
                if let Some(r) = r {
                    opts.push(("ref".into(), r));
                }
                (opts, crate::cpanfile_edit::valid_module(&m).then_some(m), true)
            }
        };
        let (module, guess) = match named {
            Some(m) => (m, false),
            None => (found.ok_or_else(|| anyhow!("Can't tell which module {src} provides: name it, as in bead add Foo::Bar={src}\n"))?, guess),
        };
        Ok((crate::cpanfile_edit::Spec { module, version: None, opts }, guess))
    }

    /// `remove MODULE...`: drop their requires lines from the cpanfile, then install.
    fn cmd_remove(&self, args: &[String]) -> Result<()> {
        if args.is_empty() || args.iter().any(|a| a.starts_with('-')) {
            bail!("Usage: {} remove {}\n", self.prog(), if native() { "MODULE..." } else { "Module..." });
        }
        let path = self.cpanfile_path();
        let old = read_cpanfile(&path)?.ok_or_else(|| anyhow!("Can't read {}: no such file\n", path.display()))?;
        let text = crate::cpanfile_edit::edit(&path, &old.text, &self.edit_perl()?.path, &[], args).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = args.iter().map(|m| crate::cpanfile_edit::Change::Remove(m.clone())).collect();
        self.verify_edit(&path, &old.text, &text, &changes, "remove")?;
        for m in args {
            if native() {
                crate::event::say(&format!("Removing {m} from {}", path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
            } else {
                println!("---> Removing {m} from {}", path.display());
            }
        }
        self.edit_and_install(&path, Some(old), &text)
    }

    /// `bead add`/`remove`'s edit checked before it's written (cpanfile_edit::verify): the
    /// cpanfile is left as it is when the edit wouldn't do what was asked
    fn verify_edit(&self, path: &Path, old: &str, new: &str, changes: &[crate::cpanfile_edit::Change], cmd: &str) -> Result<()> {
        let name = path.display().to_string();
        crate::cpanfile_edit::verify(old, new, &self.edit_perl()?.path, &name, changes)
            .map_err(|e| anyhow!("{}.\nbead {cmd} left {name} as it is; edit it by hand, then run bead install.\n", e.trim_end_matches('.')))
    }

    /// The perl that reads the cpanfile for an edit: the project's, found without exiting
    fn edit_perl(&self) -> Result<&Perl> {
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find(None).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        Ok(self.perl())
    }

    fn edit_and_install(&self, path: &Path, old: Option<CpanfileText>, new: &str) -> Result<()> {
        let bytes = match &old {
            Some(o) => o.encode(new).ok_or_else(|| anyhow!("{} isn't UTF-8, and the edit adds characters Latin-1 can't hold; not changing it\n", path.display()))?,
            None => new.as_bytes().to_vec(),
        };
        // what can exit or fail outside the install's Result is settled before the edit, so
        // a failure never leaves the edited cpanfile behind (PER-116)
        let _ = crate::cooldown::secs();
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find(None).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        // an interrupt is a failure too (the signal handler ends bead, so it restores)
        let guard = crate::runner::restore_on_signal(path, old.as_ref().map(|o| o.bytes.as_slice()));
        std::fs::write(path, &bytes)?;
        CpanFile::forget(path);
        let res = self.cmd_install(&[]);
        drop(guard);
        if res.is_err() {
            match &old {
                Some(o) => std::fs::write(path, &o.bytes)?,
                None => std::fs::remove_file(path)?,
            }
            CpanFile::forget(path);
            eprintln!("! Restored {}", path.display());
        }
        res
    }

    fn cmd_update(&self, args: &[String]) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| {
            if native() { anyhow!("There's no cpanfile.snapshot to update yet: run `bead install` first.\n") } else { anyhow!("Can't run carmel update without snapshot. Run `carmel install` first.\n") }
        })?;
        if !native() {
            println!("---> Checking updates...");
        }
        self.full_update.set(args.is_empty());
        self.update_or_install(Some(&snapshot), args)?;
        if native() && crate::audit::passive_enabled() {
            match crate::audit::load_data(&cache_dir(), crate::audit::Fetch::Refresh) {
                Ok(data) => self.report_advisories(&data, &snapshot),
                Err(e) => eprintln!("! Can't check advisories: {e:#}"),
            }
        }
        Ok(())
    }

    fn update_or_install(&self, snapshot: Option<&Snapshot>, args: &[String]) -> Result<()> {
        // the mode in effect before any lookup, the perl ceiling's prefetch included (PER-155)
        let _ = self.sources();
        let mut requirements = self.requirements()?;

        let check = |requirements: &mut Requirements, module: &str, in_args: bool, version: Option<String>| -> Result<()> {
            if module == "perl" {
                return Ok(());
            }
            // the cpanfile's `dist`, `url` or `git` decides the release: CPAN's latest isn't a
            // floor on it (one the pinned build doesn't meet would fail the resolve)
            if version.is_none() {
                let repo = self.repo();
                if self.resolver(&repo, None).pin_for(module).is_some() {
                    return Ok(());
                }
            }
            // carton and bead: an update stays within the cpanfile's range rather than
            // conflicting with it (carmel goes to the latest)
            let range = match &version {
                None if self.carton.is_some() || native() => requirements.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from),
                _ => None,
            };
            let Some((distvname, dist_version)) = self.search_module(module, version.as_deref().or(range.as_deref())) else {
                let unfit = self.perl_unfit.take();
                // mirror-only or --cached: CPAN wasn't asked, so it's not "on CPAN" (PER-155)
                let sources = self.sources();
                let place = match self.mirror().filter(|_| sources.mode != crate::sources::Mode::Normal) {
                    Some(m) => format!("on the mirror {}, and {}: CPAN wasn't asked", crate::log::mask_uri_passwords(&m), sources.why()),
                    None => "on CPAN".to_string(),
                };
                if let Some(v) = version {
                    bail!("Can't find {module} ({v}) {place}\n");
                }
                if !native() && !unfit {
                    eprintln!("Can't find {module} {place}");
                }
                return Ok(());
            };
            if is_perl_dist(&distvname) {
                return Ok(());
            }
            let old = requirements.get(module).unwrap_or("0").to_string();
            match version {
                Some(v) => requirements.try_add(module, &v).map_err(|e| {
                    anyhow!("Requested version for {} '{}' conflicts with version required in cpanfile '{}': {}\n", module, v, old, strip_illegal(&e))
                })?,
                None => {
                    if let Err(e) = requirements.try_add(module, &dist_version)
                        && in_args {
                            bail!("The update for {} '{}' conflicts with version required in cpanfile '{}' {}\n", module, dist_version, old, strip_illegal(&e));
                        }
                }
            }
            Ok(())
        };

        if !args.is_empty() {
            for arg in args {
                let (module, version) = match arg.split_once('@') {
                    Some((m, v)) => (m.to_string(), Some(format!("== {v}"))),
                    None => (arg.clone(), None),
                };
                let in_snapshot = snapshot.and_then(|s| s.find_module(&module)).is_some();
                if in_snapshot || requirements.get(&module).is_some() {
                    check(&mut requirements, &module, true, version)?;
                } else {
                    bail!("{module} is not found in cpanfile or cpanfile.snapshot\n");
                }
            }
        } else {
            // every dist the tree reaches through the artifact repository's builds, and the requirements
            // nothing built provides yet
            let walk = |requirements: &Requirements| -> Result<(Vec<String>, Requirements)> {
                let missing = std::cell::RefCell::new(requirements.clone());
                let mut checks: Vec<String> = vec![];
                let repo = self.repo();
                let mut root = requirements.clone();
                self.resolver(&repo, snapshot).resolve(
                    &mut root,
                    &mut |a, _| {
                        for pkg in a.provides().keys() {
                            missing.borrow_mut().map.remove(pkg);
                        }
                        checks.push(a.package().to_string());
                    },
                    &mut |m, v, _| missing.borrow_mut().add(m, v),
                )?;
                Ok((checks, missing.into_inner()))
            };
            let (mut checks, mut missing) = walk(&requirements)?;
            // a artifact repository without the snapshot's builds (a fresh machine, another perl) stops the walk
            // at the cpanfile's own requirements, and the update left every other dist where the
            // snapshot had it: build the snapshot first, then walk the whole tree
            if let Some(s) = snapshot
                && missing.map.keys().any(|m| s.find_module(m).is_some())
            {
                self.install(requirements.clone(), snapshot)?;
                (checks, missing) = walk(&requirements)?;
            }
            // bead and carton: on the first install, a requirement core satisfies stays with core,
            // as it does on an install with a snapshot (Carton #125), rather than going to CPAN's
            // latest when that's newer than this perl's core; Carmel takes the latest. bead's
            // update (PER-182) keeps on core what was on core before it: a requirement the
            // snapshot doesn't pin. One pinned from CPAN keeps updating, and naming it
            // (`bead update Time::Local`) takes CPAN's release.
            let keep_core = match snapshot {
                None => self.carton.is_some() || native(),
                Some(_) => native(),
            };
            if keep_core {
                let core = self.core();
                missing.map.retain(|m, want| {
                    if snapshot.is_some_and(|s| s.find_module(m).is_some()) {
                        return true;
                    }
                    let Some(v) = core.get(m) else { return true };
                    !Requirement::parse(want).is_ok_and(|r| r.accepts_str(if v.is_empty() { "0" } else { v }))
                });
            }
            checks.extend(missing.map.keys().cloned());
            // which perl each release needs, from MetaCPAN in a request or two, not one
            // each; or, under a cooldown, when each was released, asked all at once (PER-171)
            let ceiling = self.perl_ceiling().is_some();
            if ceiling || crate::cooldown::active() {
                let index = self.mirror().and_then(|m| self.mirror_index(&m)).or_else(|| self.cpan_index());
                let paths: std::collections::BTreeSet<String> = checks
                    .iter()
                    .filter_map(|m| index.as_ref()?.lookup(m).filter(|f| ceiling || crate::cooldown::applies(m, Some(&crate::cooldown::dist_name(&f.distfile)))))
                    .map(|f| crate::dist::expand_pause_path(&f.distfile))
                    .collect();
                let paths: Vec<String> = paths.into_iter().collect();
                if ceiling {
                    crate::cooldown::prefetch(&self.http, &cache_dir(), &paths);
                } else {
                    crate::cooldown::prefetch_dates(&self.http, &cache_dir(), &paths);
                }
            }
            for m in checks {
                check(&mut requirements, &m, false, None)?;
            }
        }

        self.update_dependencies(requirements, snapshot)
    }

    fn update_dependencies(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<()> {
        // a lib the rollout would refuse to replace stops it before the build and before the
        // snapshot, checksums and env.json are written (PER-148)
        if let Some(dir) = self.carton.as_ref().map(|c| &c.install_path).or(ROLLOUT_TO.get()) {
            self.check_rollout_owner(dir)?;
            check_rollout_target(dir)?;
        }
        let graph = self.install(root, snapshot)?;
        crate::trace::mark(|| "resolved".into());
        let repo = self.repo();
        let arts: Vec<&Artifact> = graph.paths().iter().filter_map(|p| repo.by_path(p)).collect();
        // the snapshot, its .sha256 and env.json are written once local/ is (PER-154)
        let mut publication = Publication::default();
        if self.carton.is_some() {
            // carton: no .carmel/; the snapshot (unless deploying) and local/
            if !self.frozen.get() {
                self.stage_snapshot(&arts, &mut publication)?;
            }
            let runtime = self.runtime_set(&graph)?;
            drop(repo);
            let base = self.carton.as_ref().map(|c| c.install_path.clone()).unwrap_or_default();
            self.rollout_into(base, &runtime, false)?;
            return publication.publish();
        }
        // @INC gets only what's needed at run time; the snapshot pins everything
        let runtime: Vec<&Artifact> = self.runtime_set(&graph)?.iter().filter_map(|p| repo.by_path(p)).collect();
        if !native() {
            self.dump_bootstrap(&runtime)?;
            crate::trace::mark(|| "MySetup written".into());
        }
        // --frozen lists no changes: the snapshot before is only needed without it
        let before_snapshot = if self.frozen.get() { None } else { self.snapshot().ok().flatten() };
        let before: Vec<String> = before_snapshot.as_ref().map(|s| s.dists.iter().map(|d| d.name.clone()).collect()).unwrap_or_default();
        let after_snapshot = if self.frozen.get() {
            // the lock is the input; check it, don't rewrite it
            self.check_integrity_only(&arts, snapshot)?;
            None
        } else {
            Some(self.stage_snapshot(&arts, &mut publication)?)
        };
        if native() && !self.frozen.get() {
            // what this run adds to the snapshot, or moves to another release: a pin from
            // before stays quiet, so a no-op install doesn't repeat it
            let had: HashSet<&str> = before.iter().map(String::as_str).collect();
            note_dev_releases(&graph, |name| !had.contains(name));
        }
        // bead's own commands' summary, said once the rollout into local/ and the snapshot
        // are done, so a failed rollout doesn't follow "Installed N dists" (PER-206)
        let mut summary = None;
        if native() {
            // after the snapshot: env.json records its hash (PER-136)
            self.stage_env(&runtime, &mut publication)?;
            // what the snapshot now holds (test pins kept, PER-75); --frozen leaves it as it
            // was, so there's no change to list (a dist the cpanfile dropped just isn't installed)
            let changes = if self.frozen.get() {
                vec![]
            } else {
                let mut after: Vec<String> = after_snapshot.as_ref().map(|s| s.dists.iter().map(|d| d.name.clone()).collect()).unwrap_or_default();
                after.sort();
                // the dists of the cpanfile's own requirements, before and after
                let direct: HashSet<String> = self
                    .requirements()?
                    .map
                    .keys()
                    .flat_map(|m| [&before_snapshot, &after_snapshot].into_iter().flatten().filter_map(move |s| s.find_module(m).map(|d| d.name.clone())))
                    .collect();
                dist_changes(&before, &after, &direct)
            };
            let built = BUILT.load(std::sync::atomic::Ordering::Relaxed);
            summary = Some((arts.len(), runtime.len(), built, changes));
        }
        let runtime: Vec<PathBuf> = runtime.iter().map(|a| a.path.clone()).collect();
        drop(repo);
        // bead's own commands copy the runtime phase only, unless --with-test / --with-develop
        let runtime = if native() { self.deploy_set(&graph)? } else { runtime };
        // local/ was rolled out before; for bead's own commands, from this cpanfile (another
        // cpanfile's stays as it is)
        let sync_local = if native() {
            let p = crate::project_state::project();
            p.default && Path::new("local/.carmel").exists() || rolled_out_for(&p, &std::path::absolute("local")?)
        } else {
            Path::new("local/.carmel").exists()
        };
        if let Some(dir) = ROLLOUT_TO.get() {
            self.rollout_into(dir.clone(), &runtime, false)?;
        } else if sync_local {
            // local/ was rolled out before: keep it in sync (Carmel #93)
            if !native() {
                println!("---> Updating the rolled out local/");
            }
            self.rollout_into(std::path::absolute("local")?, &runtime, false)?;
        }
        publication.publish()?;
        crate::trace::mark(|| "snapshot and env.json written".into());
        if let Some((dists, runtime, built, changes)) = summary {
            // the rollout's time counts
            let secs = STARTED.get().map(|t| t.elapsed().as_secs_f64()).unwrap_or_default();
            self.report(&crate::event::Event::Summary { dists, runtime, built, secs, changes: &changes });
        }
        Ok(())
    }

    fn install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        let graph = self.try_install(root, snapshot)?;
        {
            // before anything is written (MySetup, snapshot, local/)
            let arts: Vec<&Artifact> = graph.artifacts().map(|(a, _)| a).collect();
            self.locked_hashes(&arts)?;
        }
        let n = self.requirements()?.map.keys().filter(|m| m.as_str() != "perl").count();
        if self.carton.is_none() && !native() {
            println!("---> Complete! {} cpanfile dependencies. {} modules installed.", n, graph.rec.nodes.len());
        }
        Ok(graph)
    }

    fn try_install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        self.resolve_and_build(root, snapshot, false)
    }

    /// Resolve `root` against the snapshot and the artifact repository; when that falls short, the engine
    /// resolves (and builds) all of it, and its choice is the answer. `test_deps`: the extra
    /// requirements `carmel test-deps` puts on @INC (no "latest" floor, no Using lines).
    fn resolve_and_build(&self, mut root: Requirements, snapshot: Option<&Snapshot>, test_deps: bool) -> Result<ResolvedGraph> {
        let mut prev: Option<Vec<String>> = None;
        let mirror = self.mirror();
        // what the engine chose, once it ran (PER-52): the next pass resolves against those
        let mut chosen: Option<HashSet<PathBuf>> = None;
        // what keeps out the releases that need a newer perl than the cpanfile's requires
        // 'perl', added as the passes find them (PER-35)
        let mut constraints: Vec<Constraint> = vec![];
        if let Some(s) = snapshot {
            self.repo().preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        loop {
            let pass = |allowed: Option<&HashSet<PathBuf>>, fallback: Option<&HashSet<PathBuf>>| -> Result<(Vec<PathBuf>, Requirements, Vec<String>, ResolvedGraph)> {
                let mut root = root.clone();
                let mut missing = Requirements::default();
                let mut artifacts = vec![];
                let mut using = vec![];
                let repo = self.repo();
                // new requirements (all of them, without a snapshot) resolve to the latest (Carmel #65)
                let mut resolver = self.resolver(&repo, snapshot);
                resolver.allowed = allowed;
                resolver.chosen = fallback;
                resolver.constraints = constraints.clone();
                resolver.perl_ceiling = self.perl_ceiling().filter(|_| !test_deps);
                if self.prefer_latest.get() && !self.frozen.get() && !test_deps {
                    let mirror = mirror.clone();
                    resolver.latest = Some(Box::new(move || self.latest_index(mirror.as_deref())));
                }
                resolver.resolve(
                    &mut root,
                    &mut |a, _| {
                        using.push(format!("Using {} ({})", a.package(), a.version_str()));
                        artifacts.push(a.path.clone());
                    },
                    &mut |m, v, _| missing.add(m, v),
                )?;
                let rec = resolver.graph.into_inner();
                Ok((artifacts, missing, using, ResolvedGraph { repo: repo.clone(), rec }))
            };
            let (mut artifacts, mut missing, mut using, mut graph) = pass(chosen.as_ref(), None)?;
            if chosen.is_some() && !missing.map.is_empty() {
                // the engine counted something as satisfied that this resolver doesn't (a
                // build-only dependency, a cooldown's pick; not core, which both count by
                // `perl::core_count`): what else in the artifact repository satisfies it
                crate::trace::mark(|| format!("resolver and engine disagree on {:?}", missing.map.keys().collect::<Vec<_>>()));
                (artifacts, missing, using, graph) = pass(None, chosen.as_ref())?;
            }
            if missing.map.is_empty() && !test_deps && !self.frozen.get() && self.narrow_for_perl(&artifacts, &graph.rec, &mut root, &mut constraints)? {
                // the engine looks again with the new constraints: it knows what's on CPAN,
                // where the artifact repository may have no older release at all
                prev = None;
                chosen = Some(self.build(&root, snapshot, mirror.clone(), false, &constraints, !test_deps)?.into_iter().collect());
                continue;
            }
            if missing.map.is_empty() {
                // Carmel's; Carton never printed them
                if !native() && self.carton.is_none() && !test_deps {
                    for l in &using {
                        println!("{l}");
                    }
                }
                return Ok(graph);
            }
            let keys: Vec<String> = missing.map.keys().cloned().collect();
            if test_deps {
                if prev.as_ref() == Some(&keys) {
                    bail!("! Couldn't build test dependencies: {}\n", keys.join(", "));
                }
                println!("---> Building test dependencies: {}", keys.join(", "));
            } else if self.frozen.get()
                && let Some(s) = snapshot
            {
                let new: Vec<&str> = keys.iter().map(String::as_str).filter(|m| s.find_module(m).is_none()).collect();
                if !new.is_empty() {
                    if native() {
                        bail!("{} not in cpanfile.snapshot, and --frozen installs only what it pins. Run `bead install` without --frozen to update the snapshot.\n", new.join(", "));
                    }
                    bail!("{} not in cpanfile.snapshot (install --frozen). Run `{} install` to update the snapshot.\n", new.join(", "), self.prog());
                }
            }
            if !test_deps && prev.as_ref() == Some(&keys) && native() {
                // the causes first: a module nothing can satisfy, before the dists that didn't
                // build (one waiting on it shows up as "failed to build" too)
                let mut lines: Vec<String> = missing
                    .map
                    .iter()
                    .map(|(m, v)| {
                        // and why it wants an older release than the latest
                        let why: String = constraints.iter().filter(|c| &c.module == m).map(|c| format!("  {}: {}\n", show_req(&c.req), c.why)).collect();
                        self.explain_missing(m, v, mirror.as_deref()) + &why
                    })
                    .collect();
                // a dependency no release of which runs on the cpanfile's perl: what it's for
                // shows as "wasn't built" below
                let refused: Vec<String> = self.perl_refused.borrow().keys().filter(|m| !missing.map.contains_key(*m)).cloned().collect();
                lines.extend(refused.iter().filter_map(|m| self.explain_perl_refused(m)));
                lines.sort_by_key(|l| {
                    if l.contains(" wasn't built: ") {
                        2
                    } else if l.contains(" failed to build\n") || l.contains(" didn't install\n") {
                        1
                    } else {
                        0
                    }
                });
                bail!("{}", lines.concat());
            }
            if !test_deps && prev.as_ref() == Some(&keys) {
                let list = missing.map.iter().map(|(m, v)| format!("{} => {}", m, if v.is_empty() { "0" } else { v })).collect::<Vec<_>>().join(", ");
                if let Some(log) = self.build_failure.borrow().as_ref() {
                    bail!("Can't find an artifact for {list}\nInstalling them failed. See {} for details.\n", log.display());
                }
                bail!(
                    "Can't find an artifact for {list}\nYou need to run `{} install` first to get the modules installed and artifacts built.\n",
                    self.prog()
                );
            }
            if !native() && !test_deps {
                println!("---> Installing new dependencies: {}", keys.join(", "));
            }
            prev = Some(keys);
            // the engine resolves the whole project, not just what's missing, so one resolver
            // decides every version (the snapshot's pins first, then the index); artifacts
            // it reuses come back as its choice too
            let mut all = root.clone();
            for (m, v) in &missing.map {
                all.add(m, v);
            }
            chosen = Some(self.build(&all, snapshot, mirror.clone(), false, &constraints, !test_deps)?.into_iter().collect());
        }
    }

    fn cmd_inject(&self, args: &[String]) -> Result<()> {
        let mut reqs = Requirements::default();
        for arg in args {
            let (m, v) = match arg.split_once('@') {
                Some((m, v)) => (m, format!("== {v}")),
                None => (arg.as_str(), "0".into()),
            };
            reqs.try_add(m, &v).map_err(|e| anyhow!("{e}\n"))?;
        }
        let built = self.build(&reqs, None, None, false, &[], false)?;
        let arts: Vec<Artifact> = built.iter().filter_map(|p| Artifact::load(p).ok()).collect();
        let mut failed = vec![];
        'module: for (module, want) in &reqs.map {
            for a in &arts {
                if a.provides_pkg(module) {
                    let v = a.version_str_for(module);
                    if !reqs.accepts_module(module, &v) {
                        bail!("Installed version for {module} ({v}) doesn't satisfy the requirement: {want}\n");
                    }
                    continue 'module;
                }
            }
            failed.push(module.clone());
        }
        if !failed.is_empty() {
            bail!("Couldn't install module(s): {}\n", failed.join(", "));
        }
        Ok(())
    }

    fn cmd_reinstall(&self, args: &[String]) -> Result<()> {
        let modules: Vec<String> = if args.is_empty() { self.requirements()?.map.keys().cloned().collect() } else { args.to_vec() };
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("Can't run carmel reinstall without snapshot. Run `carmel install` first.\n"))?;
        let mut reqs = Requirements::default();
        for m in &modules {
            if let Some(d) = snapshot.find_module(m) {
                reqs.add(m, d.provides.get(m).cloned().flatten().as_deref().unwrap_or("0"));
            } else if !args.is_empty() {
                bail!("{m} is not found in cpanfile.snapshot\n");
            }
        }
        self.build(&reqs, Some(&snapshot), self.mirror(), true, &[], false)?;
        self.cmd_install(&[])
    }

    // ---- outputs --------------------------------------------------------------------

    fn integrity_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sha256", self.snapshot_path().display()))
    }

    /// cpanfile.snapshot.sha256: the archive hash of every dist in the snapshot, so that the
    /// same bytes get installed everywhere. A artifact built from other bytes than the
    /// lock says is refused. Kept beside the snapshot (Carton's parser rejects unknown keys).
    /// The hashes to lock for these artifacts; an error if one was built from other bytes
    /// than the lock says.
    fn locked_hashes(&self, artifacts: &[&Artifact]) -> Result<BTreeMap<String, String>> {
        let path = self.integrity_path();
        if !integrity_enabled() {
            return Ok(BTreeMap::new());
        }
        let old = read_integrity(&path)?;
        let mut new = BTreeMap::new();
        for a in artifacts {
            let p = a.pathname();
            if p.is_empty() {
                continue;
            }
            // an artifact built before bead recorded hashes: the archive in the download cache
            let got = a.sha256().map(String::from).or_else(|| self.cached_archives(p).first().and_then(|f| crate::perls::sha256_file(f).ok()));
            match (got, old.get(p).cloned()) {
                (Some(got), Some(want)) if got != want => bail!(
                    "the artifact {} was built from an archive with sha256 {got}, but {} says {want}. Check where the archive came from; {}\n",
                    a.distname(),
                    path.display(),
                    self.reinstall_hint(a.package(), "from a fresh download", &path)
                ),
                (Some(h), _) | (None, Some(h)) => {
                    new.insert(p.to_string(), h);
                }
                (None, None) => {}
            }
        }
        Ok(new)
    }

    /// --frozen: the artifacts must match the lock's hashes; nothing is written. `snapshot`
    /// is the one the install resolved, cpanfile.snapshot as it is (--frozen doesn't change it).
    fn check_integrity_only(&self, artifacts: &[&Artifact], snapshot: Option<&Snapshot>) -> Result<()> {
        if integrity_enabled() {
            // nothing to check the archives against: say so, a CI run counts on it
            if native() && !self.integrity_path().exists() {
                eprintln!("! There's no cpanfile.snapshot.sha256, so the archives aren't checked. Run `bead install` without --frozen to write it, and commit it.");
            }
            self.check_locked_paths(artifacts, snapshot)?;
            self.locked_hashes(artifacts)?;
        }
        Ok(())
    }

    /// --frozen: an artifact of a dist the snapshot locks must be built from the snapshot's
    /// archive. Its hash is locked by that pathname, so a build of another author's dist of
    /// the same name and version would have nothing to be checked against: refused when the
    /// lock has a hash for the snapshot's archive (PER-147).
    fn check_locked_paths(&self, artifacts: &[&Artifact], snapshot: Option<&Snapshot>) -> Result<()> {
        let Some(snapshot) = snapshot else { return Ok(()) };
        let lock = read_integrity(&self.integrity_path())?;
        let locked: HashMap<&str, String> = snapshot.dists.iter().filter(|d| !d.pathname.is_empty()).map(|d| (d.name.as_str(), crate::dist::expand_pause_path(&d.pathname))).collect();
        // an install publishes the .sha256 before the snapshot (Publication): cut short
        // between the two renames, the .sha256 hashes archives the snapshot doesn't have
        let in_snapshot: HashSet<String> = snapshot.dists.iter().map(|d| crate::dist::expand_pause_path(&d.pathname)).collect();
        let mut extra: Vec<&str> = lock.keys().map(String::as_str).filter(|p| !in_snapshot.contains(&crate::dist::expand_pause_path(p))).collect();
        if !extra.is_empty() {
            extra.sort();
            let more = if extra.len() > 1 { format!(" and {} more", extra.len() - 1) } else { String::new() };
            bail!(
                "{} lists {}{more}, which {} doesn't have: the two don't belong together. An install cut short between writing them leaves the .sha256 new and the snapshot old. Run `{} install` without --frozen to write both again, or restore both from version control.\n",
                self.integrity_path().display(),
                extra[0],
                self.snapshot_path().display(),
                self.prog()
            );
        }
        for a in artifacts {
            let Some(want) = locked.get(a.distname().as_str()) else { continue };
            if !same_pause_path(a.pathname(), want) && lock.contains_key(want) {
                let got = if a.pathname().is_empty() { "another source".to_string() } else { a.pathname().to_string() };
                bail!(
                    "the artifact {} was built from {got}, but cpanfile.snapshot locks {want} and {} has its hash. {}\n",
                    a.distname(),
                    self.integrity_path().display(),
                    capitalize(&self.reinstall_hint(a.package(), "from the snapshot's archive", &self.integrity_path()))
                );
            }
        }
        Ok(())
    }

    /// PER-35: a release in this pass that needs a newer perl than the cpanfile's
    /// `requires 'perl'` allows gets a constraint below it on each module it was picked for,
    /// so the next pass picks an older release. Not for a module the cpanfile pins (`dist`,
    /// `url`, `git`) or asks for at a version only that release has (`== 3.24`): those stay,
    /// and the snapshot check says why it isn't written. True if a constraint was added.
    fn narrow_for_perl(&self, artifacts: &[PathBuf], graph: &GraphRec, root: &mut Requirements, constraints: &mut Vec<Constraint>) -> Result<bool> {
        let Some(min) = self.min_perl() else { return Ok(false) };
        let repo = self.repo();
        let arts: Vec<&Artifact> = artifacts.iter().filter_map(|p| repo.by_path(p)).collect();
        let too_new = too_new_for_perl(&arts, &min);
        if too_new.is_empty() {
            return Ok(false);
        }
        let cpanfile = self.requirements()?;
        let resolver = self.resolver(&repo, None);
        let mut added = false;
        for (a, need) in too_new {
            let Some(&node) = graph.index.get(&a.path) else { continue };
            let modules: std::collections::BTreeSet<&str> = graph.roots.iter().chain(graph.edges.iter().flatten()).filter(|e| e.to == Some(node)).map(|e| e.module.as_str()).collect();
            for m in modules {
                let v = a.version_str_for(m);
                if v == "0" || resolver.pin_for(m).is_some() {
                    continue;
                }
                let req = format!("< {v}");
                if cpanfile.clone().try_add(m, &req).is_err() {
                    continue;
                }
                // `bead update` asked for the latest: back to what the cpanfile asks
                if root.clone().try_add(m, &req).is_err() {
                    root.map.insert(m.to_string(), cpanfile.get(m).unwrap_or("0").to_string());
                }
                crate::event::say(&format!("{} needs perl {need}, and the cpanfile's requires 'perl' allows {}: looking for an older {m}", a.distname(), min.canonical()));
                let why = format!("the cpanfile's requires 'perl' allows {}, and {} needs perl {need}", min.canonical(), a.distname());
                constraints.push(Constraint { module: m.to_string(), req, why });
                added = true;
            }
        }
        Ok(added)
    }

    /// Write the snapshot of `artifacts` and its .sha256 (`stage_snapshot`), now
    fn save_snapshot(&self, artifacts: &[&Artifact]) -> Result<()> {
        let mut publication = Publication::default();
        self.stage_snapshot(artifacts, &mut publication)?;
        publication.publish()
    }

    /// The snapshot of `artifacts` (with the test and other platforms' pins it keeps) and
    /// its .sha256, staged in `publication`; the snapshot, for what changed
    fn stage_snapshot(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<Snapshot> {
        check_one_release_each(artifacts, self.core())?;
        // a release that needs a newer perl than the cpanfile allows breaks the snapshot there (PER-47)
        if let Some(min) = self.min_perl() {
            let too_new: Vec<String> = too_new_for_perl(artifacts, &min)
                .into_iter()
                .map(|(a, want)| format!("  {} needs perl {want}; to keep an older release: requires '{}', '< {}';\n", a.distname(), a.package().replace('-', "::"), a.version_str()))
                .collect();
            if !too_new.is_empty() {
                bail!(
                    "cpanfile.snapshot isn't written: the cpanfile's requires 'perl' allows perl {}, and\n{}Add that to the cpanfile, or raise requires 'perl'.\n",
                    min.canonical(),
                    too_new.concat()
                );
            }
        }
        let mut snap = Snapshot::new();
        for a in artifacts {
            snap.add(SnapshotDist {
                name: a.distname(),
                pathname: a.pathname().to_string(),
                provides: a.provides().clone(),
                requirements: a.requirements().map,
            });
        }
        let mut kept = self.keep_test_pins(artifacts, &mut snap);
        kept.extend(self.keep_other_platform_pins(&mut snap));
        self.stage_integrity(artifacts, &kept, publication)?;
        publication.add(self.snapshot_path(), snap.emit());
        Ok(snap)
    }

    /// The old snapshot's dists that `bead test-deps` pinned for the dependencies' test
    /// suites (PER-75): an install doesn't resolve test requirements, so they'd drop out.
    /// Kept while a dist in the snapshot still asks for them (a test requirement of a built
    /// dist, or any requirement of a kept one) and they still satisfy it; a full `bead update`
    /// lets them go. Returns the kept dists' pathnames, for the .sha256.
    fn keep_test_pins(&self, artifacts: &[&Artifact], snap: &mut Snapshot) -> Vec<String> {
        if !native() || self.full_update.get() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let mut candidates: Vec<&SnapshotDist> = old.dists.iter().filter(|d| !snap.dists.iter().any(|n| n.name == d.name)).collect();
        if candidates.is_empty() {
            return vec![];
        }
        // what the built dists' test suites ask for
        let mut wants: Vec<(String, String)> = vec![];
        for a in artifacts {
            if let Some(m) = a.meta().and_then(|meta| meta.prereqs.get("test", "requires").cloned()) {
                wants.extend(m);
            }
        }
        let mut kept = vec![];
        loop {
            let before = candidates.len();
            candidates.retain(|d| {
                let wanted = wants.iter().any(|(m, r)| {
                    d.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)) && snap.find_module(m).is_none()
                });
                if wanted {
                    wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
                    snap.add((*d).clone());
                    kept.push(d.pathname.clone());
                }
                !wanted
            });
            if candidates.len() == before {
                break;
            }
        }
        kept
    }

    /// The old snapshot's entries that another OS or perl needs (PER-47): a dist's prereqs can
    /// depend on them (dynamic_config: File::HomeDir needs Mac::SystemDirectory on macOS only),
    /// so this machine doesn't reach them, and writing only what it resolved would drop them.
    /// Kept are the old entries reached through the requirements the old snapshot recorded for
    /// the dists this snapshot still has at the same version, and through theirs in turn; such a
    /// dist keeps the union of both machines' requirements, so the edges outlast the next run. A
    /// requirement the cpanfile dropped, or a dist that moved to another release, lets them go.
    /// What the cpanfile requires when evaluated as another OS (`$^O` branches) reaches them too.
    /// Install plans from each build's own MYMETA, so the union adds nothing there. An edge
    /// this machine has too (the same requirement, from the same dist or the cpanfile) keeps
    /// nothing: this run resolved it, and an old entry it left out is one that's now on core
    /// (PER-190: `bead update Time::Local@1.30` drops the 1.31 pin). Returns the kept pathnames.
    fn keep_other_platform_pins(&self, snap: &mut Snapshot) -> Vec<String> {
        if !native() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        // what this machine's builds require, before the union below
        let here: HashMap<String, BTreeMap<String, String>> = snap.dists.iter().map(|n| (n.name.clone(), n.requirements.clone())).collect();
        // a dist both have keeps what either machine recorded, so the edges last
        for n in snap.dists.iter_mut() {
            if let Some(d) = old.dists.iter().find(|d| d.name == n.name) {
                for (m, r) in &d.requirements {
                    let merged = match n.requirements.get(m) {
                        Some(cur) => crate::requirements::merge_strings(cur, r),
                        None => r.clone(),
                    };
                    n.requirements.insert(m.clone(), merged);
                }
            }
        }
        let mut candidates: Vec<&SnapshotDist> = old.dists.iter().filter(|d| !snap.dists.iter().any(|n| n.name == d.name)).collect();
        if candidates.is_empty() {
            return vec![];
        }
        // the edges another machine recorded for the dists both snapshots have
        let mut wants: Vec<(String, String)> = old
            .dists
            .iter()
            .filter_map(|d| Some((d, here.get(&d.name)?)))
            .flat_map(|(d, own)| d.requirements.iter().filter(|(m, r)| own.get(*m) != Some(*r)).map(|(m, r)| (m.clone(), r.clone())))
            .collect();
        // and what the cpanfile requires on another OS: `if ($^O eq 'MSWin32') { requires ... }`
        wants.extend(self.other_os_requirements());
        let mut kept = vec![];
        loop {
            let before = candidates.len();
            candidates.retain(|d| {
                let wanted = wants.iter().any(|(m, r)| {
                    d.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)) && snap.find_module(m).is_none()
                });
                if wanted {
                    wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
                    snap.add((*d).clone());
                    kept.push(d.pathname.clone());
                }
                !wanted
            });
            if candidates.len() == before {
                break;
            }
        }
        kept
    }

    /// The cpanfile's requires (runtime, test and develop, every feature's, as `requirements`)
    /// when perl runs it on the OSes other than this one (darwin, linux, MSWin32): what a
    /// cpanfile that branches on `$^O` asks for elsewhere. One perl evaluates them all. Not
    /// what it requires here as well: this machine resolved those.
    fn other_os_requirements(&self) -> Vec<(String, String)> {
        let perl = self.perl();
        let here = perl.cfg("osname");
        let os: Vec<&str> = std::iter::once(here).chain(["darwin", "linux", "MSWin32"].into_iter().filter(|o| *o != here)).collect();
        let Ok(evals) = CpanFile::load_for_os(&self.cpanfile_path(), &perl.path, &os) else { return vec![] };
        let requires = |cf: &CpanFile| -> Vec<(String, String)> {
            let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).collect();
            // a conflict here is this OS's too, and reported where it's resolved
            let Ok(prereqs) = cf.prereqs_with(&feats) else { return vec![] };
            ["runtime", "test", "develop"].into_iter().filter_map(|phase| prereqs.get(phase, "requires")).flat_map(|m| m.iter().map(|(m, r)| (m.clone(), r.clone()))).collect()
        };
        let own: HashSet<(String, String)> = evals.iter().filter(|(o, _)| o == here).flat_map(|(_, cf)| requires(cf)).collect();
        evals.iter().filter(|(o, _)| o != here).flat_map(|(_, cf)| requires(cf)).filter(|w| !own.contains(w)).collect()
    }

    /// cpanfile.snapshot.sha256 for `artifacts` and the `kept` pins' old hashes, staged;
    /// an error if an artifact was built from other bytes than the lock says
    fn stage_integrity(&self, artifacts: &[&Artifact], kept: &[String], publication: &mut Publication) -> Result<()> {
        if !integrity_enabled() {
            return Ok(());
        }
        let path = self.integrity_path();
        let old = read_integrity(&path)?;
        let mut new = self.locked_hashes(artifacts)?;
        for p in kept {
            if let Some(h) = old.get(p) {
                new.insert(p.clone(), h.clone());
            }
        }
        if new.is_empty() && !path.exists() {
            return Ok(());
        }
        let text: String = new.iter().map(|(p, h)| format!("{h}  {p}\n")).collect();
        publication.add(path, text);
        Ok(())
    }

    /// bead's own commands: `.bead/env.json` and Bead/Setup.pm for these runtime artifacts,
    /// staged in `publication` after the snapshot, whose hash env.json records
    fn stage_env(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<()> {
        let inc: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_libs()).map(|p| p.display().to_string()).collect();
        let path: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_paths()).map(|p| p.display().to_string()).collect();
        // bead exec/run: PERL5LIB, PATH, and the site dirs Bead::Isolate hides
        let perl = self.perl();
        let hide: Vec<&str> = ["sitearchexp", "sitelibexp"].iter().map(|k| perl.cfg(k)).filter(|v| !v.is_empty()).collect();
        // and the perl it was built for: exec warns when it would run another (PER-81)
        // and the cpanfile's `requires 'perl'` (null: none), so exec and run pick the same perl
        // without evaluating the cpanfile while env.json's inputs match
        let built_with = serde_json::json!({"path": perl.path.display().to_string(), "version": perl.cfg("version"), "archname": perl.archname, "requires": self.cpanfile()?.requires_perl()});
        let (features, features_from) = self.selected_features_from()?;
        // what it was installed from, so `bead run` knows when to install again (PER-136):
        // the snapshot this install publishes, or the one there (--frozen)
        let inputs = crate::project_state::inputs_with(publication.get(&self.snapshot_path()));
        let json = serde_json::json!({"version": 1, "inc": inc, "path": path, "base": cwd().display().to_string(), "hide_inc": hide, "perl": built_with, "features": features, "features_from": features_from, "inputs": inputs});
        // this cpanfile's own: another's install leaves it alone
        let state = crate::project_state::project().state;
        // env.json last: what `bead exec` reads, so the install is visible only when complete
        publication.add(state.join("Bead/Setup.pm"), setup_pm_text(&inc, &hide, perl.cfg("version")));
        publication.add(state.join("env.json"), json.to_string());
        Ok(())
    }

    /// carmel: .carmel/MySetup.pm and MySetup.json for these runtime artifacts
    fn dump_bootstrap(&self, artifacts: &[&Artifact]) -> Result<()> {
        let inc: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_libs()).map(|p| p.display().to_string()).collect();
        let path: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_paths()).map(|p| p.display().to_string()).collect();
        let mut execs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut modules: BTreeMap<String, String> = BTreeMap::new();
        for a in artifacts {
            let bins = a.executables();
            if !bins.is_empty() {
                execs.insert(a.package().to_string(), bins.into_iter().map(|(k, v)| (k, v.display().to_string())).collect());
            }
            for (k, v) in a.module_files() {
                modules.insert(k, v.display().to_string());
            }
        }
        let cf = self.cpanfile()?;
        let mut prereqs: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>> = BTreeMap::new();
        for ((phase, rel), mods) in &cf.prereqs.map {
            prereqs.entry(phase.clone()).or_default().insert(rel.clone(), mods.clone());
        }
        let base = cwd().display().to_string();

        let q = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
        let list = |v: &[String]| {
            if v.is_empty() {
                "[]".to_string()
            } else {
                format!("[\n{}\n  ]", v.iter().map(|s| format!("    {}", q(s))).collect::<Vec<_>>().join(",\n"))
            }
        };
        let hash = |m: &BTreeMap<String, String>, indent: usize| {
            let pad = " ".repeat(indent);
            if m.is_empty() {
                "{}".to_string()
            } else {
                format!("{{\n{}\n{}}}", m.iter().map(|(k, v)| format!("{}  {} => {}", pad, q(k), q(v))).collect::<Vec<_>>().join(",\n"), pad)
            }
        };
        let execs_s = if execs.is_empty() {
            "{}".to_string()
        } else {
            format!("{{\n{}\n  }}", execs.iter().map(|(k, v)| format!("    {} => {}", q(k), hash(v, 4))).collect::<Vec<_>>().join(",\n"))
        };
        let prereqs_s = if prereqs.is_empty() {
            "{}".to_string()
        } else {
            format!(
                "{{\n{}\n  }}",
                prereqs
                    .iter()
                    .map(|(ph, rels)| format!(
                        "    {} => {{\n{}\n    }}",
                        q(ph),
                        rels.iter().map(|(rel, mods)| format!("      {} => {}", q(rel), hash(mods, 6))).collect::<Vec<_>>().join(",\n")
                    ))
                    .collect::<Vec<_>>()
                    .join(",\n")
            )
        };
        let pm = format!(
            "# DO NOT EDIT! Auto-generated via carmel install.\npackage Carmel::MySetup;\n\nour %environment = (\n  'inc' => {},\n  'path' => {},\n  'execs' => {},\n  'base' => {},\n  'modules' => {},\n  'prereqs' => {},\n);\n\n1;\n",
            list(&inc),
            list(&path),
            execs_s,
            q(&base),
            hash(&modules, 2),
            prereqs_s
        );
        let dir = PathBuf::from(".carmel");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("MySetup.pm"), pm)?;
        // the same, for bead's own exec/env (no perl start needed)
        let json = serde_json::json!({"inc": inc, "path": path, "base": base});
        std::fs::write(dir.join("MySetup.json"), json.to_string())?;
        Ok(())
    }

    fn cmd_help(&self) -> Result<()> {
        println!("Carmel version v{} ({})\n", env!("CARGO_PKG_VERSION"), crate::NAME);
        print!("{HELP}");
        Ok(())
    }

    fn cmd_version(&self) -> Result<()> {
        println!("Carmel version v{}", env!("CARGO_PKG_VERSION"));
        Ok(())
    }

    fn cmd_list(&self) -> Result<()> {
        let g = self.graph()?;
        let mut list: Vec<&Artifact> = g.artifacts().map(|(a, _)| a).collect();
        list.sort_by(|a, b| a.package().cmp(b.package()));
        for a in list {
            println!("{} ({})", a.package(), a.version_str());
        }
        Ok(())
    }

    /// The snapshot's CPAN dists with a newer release, and who keeps that release out: a
    /// requirement on one of the dist's packages (the cpanfile's, or another dist's) that its
    /// version there doesn't meet, or the cooldown
    fn outdated_rows(&self, snapshot: &Snapshot) -> Result<Vec<Outdated>> {
        // mirror-only: the cooldown's dates only for a public CPAN mirror's releases (PER-155)
        let _ = self.sources();
        let index = self.latest_index(self.mirror().as_deref()).ok_or_else(|| anyhow!("Can't load the CPAN index\n"))?;
        let public = self.mirror().is_none_or(|m| crate::cooldown::public_cpan(&m));
        let cpanfile = self.requirements()?;
        // the snapshot's dists with a newer release: (dist, its main package, the latest's index entry)
        let newer: Vec<(&SnapshotDist, String, crate::index::Found)> = snapshot
            .dists
            .iter()
            .filter_map(|d| {
                if d.pathname.is_empty() {
                    return None; // from a url or git: no "latest" to compare with
                }
                let info = crate::dist::DistnameInfo::new(&d.pathname);
                let main = info.dist.replace('-', "::");
                let pkg = if d.provides.contains_key(&main) { main } else { d.provides.keys().next()?.clone() };
                let found = index.lookup(&pkg)?;
                let latest = crate::dist::DistnameInfo::new(&found.distfile);
                if latest.dist != info.dist || found.distfile.ends_with(&strip_pause_prefix(&d.pathname)) {
                    return None;
                }
                if Version::parse(&latest.version).unwrap_or_else(Version::zero) <= Version::parse(&info.version).unwrap_or_else(Version::zero) {
                    return None;
                }
                Some((d, pkg, found))
            })
            .collect();
        // the cooldown's release dates, from MetaCPAN in a request or two, not one each (PER-171)
        let dated: Vec<String> = newer
            .iter()
            .filter(|(_, pkg, f)| crate::cooldown::applies(pkg, Some(&crate::cooldown::dist_name(&f.distfile))))
            .map(|(_, _, f)| crate::dist::expand_pause_path(&f.distfile))
            .collect();
        crate::cooldown::prefetch_dates(&self.http, &cache_dir(), &dated);
        let mut rows = vec![];
        for (d, pkg, found) in newer {
            let info = crate::dist::DistnameInfo::new(&d.pathname);
            let latest = crate::dist::DistnameInfo::new(&found.distfile);
            let mut blockers = vec![];
            let mut by_cpanfile = false;
            for p in d.provides.keys() {
                let v = index.lookup(p).filter(|f| f.distfile == found.distfile).and_then(|f| f.version).unwrap_or_else(|| "0".into());
                if let Some(r) = cpanfile.get(p).filter(|r| !crate::engine::satisfy_version(&v, r)) {
                    blockers.push(format!("the cpanfile's {p} {}", show_req(r)));
                    by_cpanfile = true;
                }
                for other in &snapshot.dists {
                    if let Some(r) = other.requirements.get(p).filter(|r| !crate::engine::satisfy_version(&v, r)) {
                        blockers.push(format!("{}'s {p} {}", other.name, show_req(r)));
                    }
                }
            }
            // within the cooldown (PER-91): an update won't take it yet
            let mut by_cooldown = false;
            if crate::cooldown::applies(&pkg, Some(&latest.dist)) {
                let cool = crate::cooldown::human(crate::cooldown::secs());
                match crate::cooldown::release_date(&self.http, &cache_dir(), &crate::dist::expand_pause_path(&found.distfile)) {
                    Some(date) if crate::cooldown::too_new(date) => {
                        blockers.push(format!("the cooldown ({} old; cooldown {cool})", crate::cooldown::age(date)));
                        by_cooldown = true;
                    }
                    // not dated on public CPAN: too new (PER-202)
                    None if public => {
                        blockers.push(format!("the cooldown ({}; cooldown {cool})", crate::cooldown::unknown_date()));
                        by_cooldown = true;
                    }
                    _ => {}
                }
            }
            rows.push(Outdated { dist: info.dist, current: info.version, latest: latest.version, pkg, blockers, by_cpanfile, by_cooldown });
        }
        Ok(rows)
    }

    /// `bead list --outdated` (PER-77): the snapshot's CPAN dists with a newer release, and
    /// whether `bead update` takes it or what keeps it out; with the advisories that affect
    /// the pinned version, and whether the newer release fixes them (PER-115). Exits 1 when
    /// any is out of date, for CI.
    fn cmd_list_outdated(&self) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no cpanfile.snapshot yet: run `bead install` first.\n"))?;
        let rows = self.outdated_rows(&snapshot)?;
        let data = if crate::audit::passive_enabled() { crate::audit::load_data(&cache_dir(), crate::audit::Fetch::Refresh).map_err(|e| eprintln!("! Can't check advisories: {e:#}")).ok() } else { None };
        let w = rows.iter().map(|r| r.dist.len() + r.current.len() + r.latest.len() + 5).max().unwrap_or(0);
        for r in &rows {
            println!("{:<w$}  {}", format!("{} {} -> {}", r.dist, r.current, r.latest), r.hint());
            if let Some(data) = &data {
                let now = data.affecting(&r.dist, &r.current);
                if !now.is_empty() {
                    println!("{:w$}  ! {}", "", advisories_then(data, &r.dist, &r.current, &now, &r.latest));
                }
            }
        }
        // affected, and no newer release to take: one line, `bead audit` lists them
        let stuck = data.as_ref().map(|d| crate::audit::affected(d, &snapshot).0).unwrap_or_default().into_iter().filter(|h| !rows.iter().any(|r| r.dist == h.dist)).count();
        if stuck > 0 {
            println!("{}", no_fix_line(stuck));
        }
        if rows.is_empty() {
            println!("Every dist in cpanfile.snapshot is the latest release");
            return Ok(());
        }
        std::io::Write::flush(&mut std::io::stdout())?;
        std::process::exit(1);
    }

    /// After `bead update` (PER-115): the advisories it fixed, and the ones still open, each
    /// with what would take the release that fixes them (the cooldown stays; PER-91)
    fn report_advisories(&self, data: &crate::audit::Data, before: &Snapshot) {
        let Ok(Some(after)) = self.snapshot() else { return };
        let (old, _) = crate::audit::affected(data, before);
        let mut fixed = vec![];
        for h in &old {
            let new = after.dists.iter().map(crate::audit::dist_version).find(|(d, _)| *d == h.dist).map(|(_, v)| v);
            let Some(new) = new.filter(|v| *v != h.version) else { continue };
            let gone: Vec<&crate::audit::Advisory> = h.advisories.iter().copied().filter(|a| !a.affects(&new)).collect();
            if !gone.is_empty() {
                fixed.push(format!("  {} {} -> {new}: {}", h.dist, h.version, crate::audit::count(&gone)));
            }
        }
        if !fixed.is_empty() {
            println!("Advisories fixed by this update:");
            for f in &fixed {
                println!("{f}");
            }
        }
        let (open, _) = crate::audit::affected(data, &after);
        if open.is_empty() {
            return;
        }
        let rows = self.outdated_rows(&after).unwrap_or_default();
        let (lines, stuck) = still_affected(data, &open, &rows);
        if !lines.is_empty() {
            println!("Still affected (see `bead audit`):");
            for l in &lines {
                println!("{l}");
            }
        }
        if stuck > 0 {
            println!("{}", no_fix_line(stuck));
        }
    }

    /// `bead audit [--json] [--offline]` (PER-95): exits 1 when a dist is affected
    fn cmd_audit(&self, args: &[String]) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no cpanfile.snapshot yet: run `bead install` first.\n"))?;
        if args.iter().any(|a| a == "--fix") {
            return self.cmd_audit_fix(&snapshot, args.iter().any(|a| a == "--force"));
        }
        let json = args.iter().any(|a| a == "--json");
        let offline = args.iter().any(|a| a == "--offline");
        if crate::audit::run(&snapshot, &cache_dir(), json, offline)? {
            std::io::Write::flush(&mut std::io::stdout())?;
            std::process::exit(1);
        }
        Ok(())
    }

    /// `bead audit --fix [--force]` (PER-118): `bead update` for the affected dists whose
    /// newer release fixes their advisories, as `npm audit fix` does. One the cpanfile caps
    /// below the fix is `bead add 'Foo>=FIXED'` with --force, else a hint; one the cooldown
    /// holds back gets the --cooldown-exempt hint; one another dist caps, or with no fixed
    /// release, is reported. Exits 1 while any advisory stays open.
    fn cmd_audit_fix(&self, snapshot: &Snapshot, force: bool) -> Result<()> {
        let data = crate::audit::load_data(&cache_dir(), crate::audit::Fetch::Refresh)?;
        let (hits, _) = crate::audit::affected(&data, snapshot);
        if hits.is_empty() {
            println!("No dist in cpanfile.snapshot is affected by a known advisory");
            return Ok(());
        }
        let rows = self.outdated_rows(snapshot)?;
        let (mut update, mut add) = (vec![], vec![]);
        for h in &hits {
            let Some(r) = rows.iter().find(|r| r.dist == h.dist) else { continue };
            // the newest release must fix at least one of them
            let left = data.affecting(&r.dist, &r.latest).iter().filter(|a| h.advisories.iter().any(|b| b.id == a.id)).count();
            if left == h.advisories.len() {
                continue;
            }
            let by_others = r.blockers.iter().any(|b| !b.starts_with("the cpanfile's ") && !b.starts_with("the cooldown "));
            if r.blockers.is_empty() {
                update.push(r.pkg.clone());
            } else if force && r.by_cpanfile && !r.by_cooldown && !by_others {
                add.push((r.pkg.clone(), r.latest.clone()));
            }
        }
        if update.is_empty() && add.is_empty() {
            println!("No fix to take now");
        }
        // each step on a fresh App: this one has the cpanfile as it was read for the analysis,
        // and bead add changes it
        if !add.is_empty() {
            // widening the cpanfile's range: bead add writes it, installs and rewrites the
            // snapshot; in each phase whose requirement keeps the fix out (runtime, if none does)
            let cf = self.cpanfile()?;
            let mut by_phase: Vec<(String, Vec<String>)> = vec![];
            for (pkg, latest) in &add {
                // the phases whose own requirement (outside any feature) is what keeps it out
                let mut phases: Vec<String> = cf.prereqs.map.iter().filter(|((_, rel), _)| rel == "requires").filter_map(|((p, _), m)| m.get(pkg).filter(|v| !crate::engine::satisfy_version(latest, v)).map(|_| p.clone())).collect();
                if phases.is_empty() {
                    phases.push("runtime".into());
                }
                for p in phases {
                    let spec = format!("{pkg}>={latest}");
                    match by_phase.iter_mut().find(|(q, _)| *q == p) {
                        Some((_, specs)) if !specs.contains(&spec) => specs.push(spec),
                        Some(_) => {}
                        None => by_phase.push((p, vec![spec])),
                    }
                }
            }
            for (phase, specs) in by_phase {
                let args: Vec<String> = ["--phase".to_string(), phase].into_iter().chain(specs).collect();
                App::new(self.verbose).cmd_add(&args)?;
            }
        }
        let app = App::new(self.verbose);
        if !update.is_empty() {
            let now = app.snapshot()?.ok_or_else(|| anyhow!("cpanfile.snapshot went away\n"))?;
            app.update_or_install(Some(&now), &update)?;
        }
        // what it fixed, and what's still open with the command that takes each fix
        app.report_advisories(&data, snapshot);
        let open = app.snapshot().ok().flatten().map(|s| !crate::audit::affected(&data, &s).0.is_empty()).unwrap_or(true);
        if open {
            std::io::Write::flush(&mut std::io::stdout())?;
            std::process::exit(1);
        }
        Ok(())
    }

    fn cmd_tree(&self) -> Result<()> {
        for (a, depth) in self.graph()?.artifacts() {
            println!("{}{} ({})", " ".repeat(depth), a.package(), a.version_str());
        }
        Ok(())
    }

    /// `bead tree [Module]`, `bead tree --invert Module` (PER-78)
    fn cmd_tree_args(&self, args: &[String]) -> Result<()> {
        let invert = args.iter().any(|a| a == "-i" || a == "--invert");
        let module = args.iter().find(|a| !a.starts_with('-')).cloned();
        match (module, invert) {
            (None, true) => bail!("Usage: bead tree --invert Module\n"),
            (None, false) => self.cmd_tree(),
            (Some(m), false) => self.cmd_subtree(&m),
            (Some(m), true) => self.cmd_tree_invert(&m),
        }
    }

    /// The part of the tree under the first dist that provides `module`.
    fn cmd_subtree(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(i) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies.\n");
        };
        let (a, start) = (g.artifact(i), g.rec.nodes[i].1);
        println!("{} ({})", a.package(), a.version_str());
        for (a, depth) in g.artifacts().skip(i + 1).take_while(|(_, d)| *d > start) {
            println!("{}{} ({})", " ".repeat(depth - start), a.package(), a.version_str());
        }
        Ok(())
    }

    /// Who requires `module`: the dists whose requirements (any phase) name one of its
    /// dist's packages, up to the cpanfile. Every path, not only the first the tree takes.
    fn cmd_tree_invert(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(target) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies.\n");
        };
        // requirers of node i: (node or None for the cpanfile, the module asked for, its
        // requirement); a dist once, by the first of its requirements that i satisfied
        let requirers = |i: usize| -> Vec<(Option<usize>, &str, &str)> {
            let mut v: Vec<(Option<usize>, &str, &str)> = g.rec.roots.iter().filter(|e| e.to == Some(i)).map(|e| (None, e.module.as_str(), e.req.as_str())).collect();
            for (j, edges) in g.rec.edges.iter().enumerate() {
                if let Some(e) = edges.iter().find(|e| e.to == Some(i) && j != i) {
                    v.push((Some(j), &e.module, &e.req));
                }
            }
            v
        };
        // as cargo tree -i: a dist's requirers are shown the first time it appears; later
        // appearances end in (*)
        fn walk<'g>(i: usize, depth: usize, g: &'g ResolvedGraph, requirers: &dyn Fn(usize) -> Vec<(Option<usize>, &'g str, &'g str)>, shown: &mut HashSet<usize>) {
            shown.insert(i);
            for (who, m, r) in requirers(i) {
                let pad = " ".repeat(depth);
                let req = if matches!(r.trim(), "" | "0") { String::new() } else { format!(" {}", show_req(r)) };
                match who {
                    None => println!("{pad}the cpanfile (requires {m}{req})"),
                    Some(j) => {
                        let a = g.artifact(j);
                        if shown.contains(&j) {
                            println!("{pad}{} ({}) (requires {m}{req}) (*)", a.package(), a.version_str());
                        } else {
                            println!("{pad}{} ({}) (requires {m}{req})", a.package(), a.version_str());
                            walk(j, depth + 1, g, requirers, shown);
                        }
                    }
                }
            }
        }
        let a = g.artifact(target);
        println!("{} ({})", a.package(), a.version_str());
        walk(target, 1, &g, &requirers, &mut HashSet::new());
        Ok(())
    }

    fn artifact_for(&self, module: &str) -> Result<PathBuf> {
        let g = self.graph()?;
        g.find(module)
            .map(|i| g.rec.nodes[i].0.clone())
            .ok_or_else(|| anyhow!("Can't find a module named '{module}' in the cpanfile dependencies.\n"))
    }

    fn cmd_show(&self, module: Option<&str>) -> Result<()> {
        let module = module.ok_or_else(|| anyhow!("Usage: carmel show Module\n"))?;
        let a = Artifact::load(&self.artifact_for(module)?)?;
        println!("{} ({}) in {}", a.package(), a.version_str(), a.path.display());
        Ok(())
    }

    fn cmd_find(&self, module: Option<&str>, req: Option<&str>) -> Result<()> {
        let module = module.unwrap_or("");
        let repo = self.repo();
        for a in repo.find_all(module, req.unwrap_or("0")) {
            println!("{} ({}) in {}", a.package(), a.version_str(), a.path.display());
        }
        Ok(())
    }

    fn cmd_look(&self, module: Option<&str>) -> Result<()> {
        let module = module.ok_or_else(|| anyhow!("Usage: carmel look Module\n"))?;
        let shell = std::env::var("SHELL").map_err(|_| anyhow!("Can't determine shell from SHELL variable\n"))?;
        let dir = self.artifact_for(module)?;
        std::process::Command::new(shell).current_dir(dir).status()?;
        Ok(())
    }

    /// `rollout [--path DIR]`: DIR (default local/) must be new, empty, or one an earlier
    /// rollout made (it's replaced as a whole).
    fn cmd_rollout_args(&self, args: &[String]) -> Result<()> {
        let mut path = None;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "-p" | "--path" | "-L" => path = Some(it.next().ok_or_else(|| anyhow!("{a} needs a directory\n"))?.clone()),
                _ => bail!("Usage: carmel rollout [--path DIR]\n"),
            }
        }
        let Some(p) = path else { return self.cmd_rollout() };
        let dir = std::path::absolute(&p)?;
        check_rollout_target(&dir)?;
        self.rollout_into(dir, &self.resolved_runtime()?, true)
    }

    fn cmd_rollout(&self) -> Result<()> {
        let base = match &self.carton {
            Some(c) => c.install_path.clone(),
            None => std::path::absolute("local")?,
        };
        self.rollout_into(base, &self.resolved_runtime()?, true)
    }

    /// An event after the engine's run, rendered as the run's are (bead's own commands: the
    /// status line's summary)
    fn report(&self, ev: &crate::event::Event) {
        crate::event::report(self.verbose, native(), ev);
    }

    /// One cpanfile's lib: another of the project's cpanfiles doesn't replace it unasked. The
    /// owner a rollout into `base` records (None: not bead's native commands).
    fn check_rollout_owner(&self, base: &Path) -> Result<Option<String>> {
        if !native() {
            return Ok(None);
        }
        let p = crate::project_state::project();
        let mine = p.owner_for(base);
        if let Some(o) = rollout_owner(&p, base)
            && o != mine
        {
            bail!(
                "{} holds the modules rolled out from {o}; not replacing them with {}'s. Roll out somewhere else (bead install{} -L DIR), or remove {} first.\n",
                base.display(),
                p.name,
                p.flag(),
                base.display()
            );
        }
        Ok(Some(mine))
    }

    /// Copy the artifacts' files into `base` (a local::lib layout), replacing what's there,
    /// unless it already holds exactly these artifacts (`force`: `carmel rollout` asked for it).
    fn rollout_into(&self, base: PathBuf, arts: &[PathBuf], force: bool) -> Result<()> {
        let mut list: Vec<String> = arts.iter().map(|p| p.display().to_string()).collect();
        list.sort();
        let mark = format!("{}\n{}\n", self.perl().archname, list.join("\n"));
        let owner = self.check_rollout_owner(&base)?;
        if !force && std::fs::read_to_string(base.join(ROLLOUT_MARK)).is_ok_and(|m| m == mark) {
            return Ok(());
        }
        check_rollout_target(&base)?;
        // build next to it and swap in with renames, so local/ is never half-written (Carmel #67)
        let tmp = base.with_file_name(format!(".local.tmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let archname = self.perl().archname.clone();
        use crate::event::RolloutLines;
        let lines = if (self.carton.is_none() && !native()) || self.verbose {
            RolloutLines::Each
        } else if native() {
            RolloutLines::Count
        } else {
            RolloutLines::Nothing
        };
        // as Carmel's rollout: ExtUtils::Install from each artifact, no packlists
        let jobs: Vec<crate::store::Rollout> = arts.iter().map(|p| crate::store::Rollout { dir: p.clone(), packlist: None, meta: None, meta_only: false }).collect();
        let results = crate::store::rollout_all(&self.perl().path, &jobs, &crate::store::Layout::base(&tmp, &archname));
        let mut done = vec![];
        for (p, r) in arts.iter().zip(results) {
            match r {
                Ok(files) => {
                    let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    done.push((name, files.iter().map(|f| f.strip_prefix(&tmp).unwrap_or(f).to_path_buf()).collect()));
                }
                Err(e) => {
                    // the dists installed before it are still listed
                    if lines == RolloutLines::Each {
                        self.report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
                    }
                    bail!("installing {}: {e:#}", p.display());
                }
            }
        }
        // a lib the rollout put nothing in isn't marked done (PER-193): the next install
        // would keep it
        if done.iter().all(|(_, files)| files.is_empty()) && arts.iter().any(|p| crate::store::Manifest::installs_files(p)) {
            let _ = std::fs::remove_dir_all(&tmp);
            bail!("installing the artifacts into {} installed nothing", base.display());
        }
        std::fs::create_dir_all(&tmp)?;
        if self.carton.is_none() && !native() {
            std::fs::write(tmp.join(".carmel"), "")?;
        }
        std::fs::write(tmp.join(ROLLOUT_MARK), &mark)?;
        if let Some(o) = &owner {
            std::fs::write(tmp.join(ROLLOUT_OWNER), format!("{o}\n"))?;
        }
        self.report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
        if base.exists() {
            let old = base.with_file_name(format!(".local.old-{}", std::process::id()));
            std::fs::rename(&base, &old)?;
            if let Err(e) = std::fs::rename(&tmp, &base) {
                // the old lib goes back rather than staying moved aside
                let _ = std::fs::rename(&old, &base);
                let _ = std::fs::remove_dir_all(&tmp);
                bail!("Can't move the new lib into {}: {e}\n", base.display());
            }
            let _ = std::fs::remove_dir_all(&old);
        } else {
            std::fs::rename(&tmp, &base)?;
        }
        Ok(())
    }

    /// package => (version, pathname), from the resolved artifacts.
    fn index_packages(&self) -> Result<BTreeMap<String, (Option<String>, String)>> {
        Ok(index_packages(&self.graph()?))
    }

    fn cmd_index(&self) -> Result<()> {
        print!("{}", packages_index(&self.index_packages()?, &format!("Carmel v{}", env!("CARGO_PKG_VERSION"))));
        Ok(())
    }

    fn cmd_package(&self) -> Result<()> {
        // every dist the snapshot pins, as `install --cached` may need any of them: those
        // another OS or perl needs and test pins included, which today's graph doesn't reach;
        // without a snapshot, the resolved artifacts
        let mut unpackaged: Vec<String> = vec![];
        let mut pkgs = match self.snapshot()? {
            Some(snap) => {
                let mut pkgs = BTreeMap::new();
                for d in &snap.dists {
                    if crate::dist::check_pause_path(&d.pathname).is_err() {
                        unpackaged.push(d.name.clone());
                        continue;
                    }
                    for (pkg, v) in &d.provides {
                        pkgs.entry(pkg.clone()).or_insert_with(|| (v.clone(), d.pathname.clone()));
                    }
                }
                pkgs
            }
            None => {
                let g = self.graph()?;
                // a dist from a url or git has no PAUSE path to copy or index (PER-116:
                // "<empty> not found in ..."): it's left out, and still needs its source
                for (a, _) in g.artifacts() {
                    if a.pathname().is_empty() && !unpackaged.contains(&a.distname()) {
                        unpackaged.push(a.distname());
                    }
                }
                index_packages(&g)
            }
        };
        pkgs.retain(|_, (_, p)| !p.is_empty());
        let cache = cache_dir().join("dists");
        let target = PathBuf::from("vendor/cache");
        let locked = if integrity_enabled() { read_integrity(&self.integrity_path())? } else { HashMap::new() };
        // each mirror caches into its own directory: the dist's mirrors' are looked through
        // in order, and when the lock has the archive's hash, the copy that matches it
        // (PER-116, PER-176)
        let mut done = HashSet::new();
        let mut copies = vec![];
        for (_, (_, pathname)) in sorted_ci(&pkgs) {
            if !done.insert(pathname.clone()) {
                continue;
            }
            let found = self.cached_archives(pathname);
            let source = match locked.get(pathname) {
                Some(want) if !found.is_empty() => Some(found.iter().find(|p| crate::perls::sha256_file(p).is_ok_and(|h| h == *want)).cloned().ok_or_else(|| {
                    anyhow!("No cached copy of {pathname} matches its hash in {} ({want})\n", self.integrity_path().display())
                })?),
                _ => found.into_iter().next(),
            };
            // not cached (a cache cleaned, or one from before each mirror had its own
            // namespace): from the dist's mirror, unless the run is offline
            let offline = self.sources().mode == crate::sources::Mode::Offline;
            let source = match source {
                Some(s) => Some(s),
                None if offline => None,
                None => {
                    if !native() {
                        println!("Fetching {pathname}");
                    }
                    self.fetch_archive(pathname, locked.get(pathname))?
                }
            };
            let source = source
                .ok_or_else(|| {
                    if !native() {
                        return anyhow!(
                            "{} not found in {}{}.\nRun `carmel install` to fix this. If that didn't resolve the issue, try removing {}\n",
                            pathname,
                            cache.display(),
                            if offline { " (with --cached, nothing is downloaded: run without it to fetch it from its mirror)" } else { ", nor on its mirrors" },
                            cache.display()
                        );
                    }
                    // bead install wouldn't bring it back (its build is reused): say where
                    // it was looked for
                    if offline {
                        return anyhow!("{pathname} not found in {} (with --cached, nothing is downloaded: run without it to fetch it from its mirror).\n", cache.display());
                    }
                    let mirrors: Vec<String> = self.archive_mirrors(pathname).iter().map(|m| crate::log::mask_uri_passwords(m)).collect();
                    anyhow!(
                        "{pathname} not found in {}, nor on its mirror{} ({}).\nThe snapshot pins a release its mirror no longer has: put the archive back there, or run `bead update` to pin one it has.\n",
                        cache.display(),
                        if mirrors.len() == 1 { "" } else { "s" },
                        mirrors.join(", ")
                    )
                })?;
            copies.push((pathname.clone(), source));
        }
        for (pathname, source) in &copies {
            if !native() {
                println!("Copying {pathname}");
            }
            let dest = target.join("authors/id").join(pathname);
            std::fs::create_dir_all(dest.parent().unwrap())?;
            // a file: mirror's archive can be vendor/cache's own (with --cached, or a
            // cpanfile `mirror 'file:vendor/cache'`): copying it onto itself would empty it
            if std::fs::canonicalize(source).ok().is_some_and(|s| std::fs::canonicalize(&dest).ok() == Some(s)) {
                continue;
            }
            std::fs::copy(source, &dest)?;
        }
        let index_file = target.join("modules/02packages.details.txt.gz");
        std::fs::create_dir_all(index_file.parent().unwrap())?;
        if !native() {
            eprintln!("Writing {}", index_file.display());
        }
        let text = packages_index(&pkgs, &format!("Carmel v{}", env!("CARGO_PKG_VERSION")));
        let f = std::fs::File::create(&index_file)?;
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        std::io::Write::write_all(&mut gz, text.as_bytes())?;
        gz.finish()?;
        for d in &unpackaged {
            eprintln!("! {d} comes from a url or git, not CPAN: it isn't in vendor/cache, and `install --cached` needs its source");
        }
        if native() {
            println!("Packaged {} dists and their index into vendor/cache", copies.len());
            println!("Commit it, or copy it with the project; then `bead install --cached` installs from it, without CPAN");
        } else {
            println!("---> Complete! {} distributions are packaged in vendor/cache", copies.len());
        }
        Ok(())
    }

    fn cmd_diff(&self) -> Result<()> {
        let p = self.snapshot_path();
        let rel = relative_to(&p, &cwd());
        let out = std::process::Command::new("git").arg("show").arg(format!("HEAD:{rel}")).stderr(std::process::Stdio::null()).output()?;
        if !out.status.success() || out.stdout.is_empty() {
            bail!("Can't retrieve snapshot content (not in git repository?)\n");
        }
        let old = parse_snapshot_bytes(&out.stdout)?;
        let new = Snapshot::load(&p)?;
        self.diff(&old, &new);
        Ok(())
    }

    fn cmd_difftool(&self, args: &[String]) -> Result<()> {
        let (Some(a), Some(b)) = (args.first(), args.get(1)) else { bail!("Usage: carmel difftool LOCAL REMOTE\n") };
        self.diff(&Snapshot::load(Path::new(a))?, &Snapshot::load(Path::new(b))?);
        Ok(())
    }

    fn diff(&self, old: &Snapshot, new: &Snapshot) {
        if self.verbose {
            return self.text_diff(old, new);
        }
        for c in snapshot_changes(old, new) {
            println!("{}", c.summary());
        }
    }

    /// `bead diff [REF | OLD NEW] [--no-changes]`: what changed in cpanfile.snapshot since
    /// git's HEAD (or REF, or between two snapshot files), and for each upgraded or
    /// downgraded dist, what its changelog adds (PER-76).
    fn cmd_diff_native(&self, args: &[String]) -> Result<()> {
        let mut no_changes = false;
        // --code: the code diff of the upgraded dists (Some(empty): all of them), Carmel #86
        let mut code: Option<Vec<String>> = None;
        let mut pos = vec![];
        for a in args {
            match a.as_str() {
                "--no-changes" => no_changes = true,
                "--code" => code = Some(vec![]),
                s if s.starts_with("--code=") => code = Some(s["--code=".len()..].split(',').filter(|m| !m.is_empty()).map(String::from).collect()),
                s if s.starts_with('-') => bail!("Usage: bead diff [REF | OLD.snapshot NEW.snapshot] [--no-changes] [--code[=MODULE,...]]\n"),
                s => pos.push(s.to_string()),
            }
        }
        let (old, new, against) = match pos.as_slice() {
            [] => (self.git_snapshot("HEAD")?, Snapshot::load(&self.snapshot_path())?, "HEAD".to_string()),
            [r] => (self.git_snapshot(r)?, Snapshot::load(&self.snapshot_path())?, r.clone()),
            [a, b] => (Snapshot::load(Path::new(a))?, Snapshot::load(Path::new(b))?, a.clone()),
            _ => bail!("Usage: bead diff [REF | OLD.snapshot NEW.snapshot] [--no-changes] [--code[=MODULE,...]]\n"),
        };
        let changes = snapshot_changes(&old, &new);
        if changes.is_empty() {
            println!("No changes to the snapshot since {against}");
            return Ok(());
        }
        if let Some(only) = code {
            return self.code_diff(&changes, &new, &only);
        }
        for c in &changes {
            println!("{}", c.summary());
        }
        // the cache only, and nothing said when there's none (BEAD_NO_AUDIT=1: no section)
        if let Some(data) = crate::audit::passive_enabled().then(|| crate::audit::load_data(&cache_dir(), crate::audit::Fetch::CachedOnly).ok()).flatten() {
            let lines = advisory_changes(&data, &changes);
            if !lines.is_empty() {
                println!();
                println!("Security advisories:");
                for l in &lines {
                    println!("  {l}");
                }
            }
        }
        if no_changes {
            return Ok(());
        }
        let tmp = bead_home().join("tmp").join(format!("diff-{}", std::process::id()));
        for c in changes.iter().filter(|c| c.kind == 'M') {
            let (Some(o), Some(n)) = (&c.old, &c.new) else { continue };
            println!();
            let head = format!("{} {} -> {}", c.dist, o.version, n.version);
            if o.pathname.is_empty() || n.pathname.is_empty() {
                println!("{head}: not from CPAN, no changelog to compare");
                continue;
            }
            let read = |p: &str| -> Result<Option<(String, String)>> {
                let file = self.dist_archive(p, &tmp)?;
                Ok(crate::unpack::read_top_file(&file, is_changelog)?.map(|(name, b)| (name, String::from_utf8_lossy(&b).into_owned())))
            };
            match (read(&o.pathname), read(&n.pathname)) {
                (Ok(old_log), Ok(Some((name, new_text)))) => {
                    let old_text = old_log.map(|(_, t)| t).unwrap_or_default();
                    let added = changelog_added(&old_text, &new_text, &o.version, &n.version);
                    if added.is_empty() {
                        println!("{head}: nothing new in {name}");
                        continue;
                    }
                    println!("{head} ({name}):");
                    const MAX: usize = 60;
                    for l in added.iter().take(MAX) {
                        println!("  {l}");
                    }
                    if added.len() > MAX {
                        println!("  ... {} more lines", added.len() - MAX);
                    }
                }
                (Ok(_), Ok(None)) => println!("{head}: no changelog"),
                (Err(e), _) | (_, Err(e)) => println!("{head}: can't read the archives: {e}"),
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        Ok(())
    }

    /// bead diff --code: each upgraded dist's old and new archives unpacked side by side and
    /// compared with `git diff --no-index`, as Dist-1.0/lib/... vs Dist-1.1/lib/...
    fn code_diff(&self, changes: &[SnapshotChange], new: &Snapshot, only: &[String]) -> Result<()> {
        let wanted = |c: &SnapshotChange| {
            only.is_empty()
                || only.iter().any(|m| m == &c.dist || new.dists.iter().any(|d| d.name.starts_with(&format!("{}-", c.dist)) && d.provides.contains_key(m)))
        };
        let picked: Vec<&SnapshotChange> = changes.iter().filter(|c| c.kind == 'M' && wanted(c)).collect();
        if picked.is_empty() {
            bail!("No upgraded dist {}to show the code of\n", if only.is_empty() { String::new() } else { format!("providing {} ", only.join(", ")) });
        }
        let tmp = bead_home().join("tmp").join(format!("diff-{}", std::process::id()));
        let result = (|| -> Result<()> {
            for c in picked {
                let (Some(o), Some(n)) = (&c.old, &c.new) else { continue };
                if o.pathname.is_empty() || n.pathname.is_empty() {
                    println!("{} {} -> {}: not from CPAN, no archives to compare", c.dist, o.version, n.version);
                    continue;
                }
                let work = tmp.join("code").join(&c.dist);
                let side = |p: &str, label: String, sub: &str| -> Result<String> {
                    let file = self.dist_archive(p, &tmp)?;
                    let into = work.join(sub);
                    std::fs::create_dir_all(&into)?;
                    let root = crate::unpack::unpack(&file, &into)?;
                    std::fs::rename(&root, work.join(&label))?;
                    Ok(label)
                };
                let a = side(&o.pathname, format!("{}-{}", c.dist, o.version), "a")?;
                let b = side(&n.pathname, format!("{}-{}", c.dist, n.version), "b")?;
                std::io::Write::flush(&mut std::io::stdout())?;
                let st = std::process::Command::new("git")
                    .args(["--no-pager", "diff", "--no-index", "--no-prefix", "--"])
                    .args([&a, &b])
                    .current_dir(&work)
                    .status()
                    .map_err(|e| anyhow!("running git diff: {e}"))?;
                // 1: they differ; no code: killed, as by SIGPIPE under `| head`
                if st.code().is_none() {
                    return Ok(());
                }
                if !matches!(st.code(), Some(0 | 1)) {
                    bail!("git diff failed for {}\n", c.dist);
                }
            }
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&tmp);
        result
    }

    fn git_snapshot(&self, rev: &str) -> Result<Snapshot> {
        let rel = relative_to(&self.snapshot_path(), &cwd());
        let out = std::process::Command::new("git").arg("show").arg(format!("{rev}:{rel}")).stderr(std::process::Stdio::null()).output()?;
        if !out.status.success() || out.stdout.is_empty() {
            bail!("Can't read {rel} at {rev}: not in a git repository, or not committed there\n");
        }
        parse_snapshot_bytes(&out.stdout)
    }

    /// A snapshot dist's archive: from the download cache, else downloaded into `tmp`.
    fn dist_archive(&self, pathname: &str, tmp: &Path) -> Result<PathBuf> {
        // the dist's own mirrors' copies only (PER-176)
        if let Some(p) = self.cached_archives(pathname).into_iter().next() {
            return Ok(p);
        }
        // from the mirrors a build fetches it from: the project mirror, then CPAN (PER-155);
        // mirror-only, the mirror alone
        let dest = tmp.join(pathname);
        std::fs::create_dir_all(dest.parent().unwrap())?;
        let mut tried = vec![];
        for base in self.archive_mirrors(pathname) {
            let url = format!("{}/authors/id/{pathname}", base.trim_end_matches('/'));
            match self.http.download(&url, &dest) {
                Ok(true) => return Ok(dest),
                Ok(false) => tried.push(format!("{}: not found", crate::log::mask_uri_passwords(&url))),
                Err(e) => tried.push(crate::log::mask_uri_passwords(&format!("{url}: {e:#}"))),
            }
        }
        let sources = self.sources();
        if self.mirror().is_some() && !sources.allows(crate::sources::Service::CpanIndex) {
            bail!("{pathname} isn't on the project's mirror, and {}: CPAN wasn't asked ({})", sources.why(), tried.join("; "));
        }
        bail!("{}", tried.join("; "))
    }
}

/// A dist that differs between two snapshots: A(dded), D(eleted) or M(odified)
struct SnapshotChange {
    kind: char,
    dist: String,
    old: Option<ChangeSide>,
    new: Option<ChangeSide>,
}

struct ChangeSide {
    version: String,
    pathname: String,
}

impl SnapshotChange {
    fn summary(&self) -> String {
        let color = |code: u8, t: &str| {
            if crate::event::color_ok(std::io::IsTerminal::is_terminal(&std::io::stdout())) {
                format!("\x1b[{code}m{t}\x1b[0m")
            } else {
                t.to_string()
            }
        };
        match (&self.old, &self.new) {
            (None, Some(n)) => format!("{} {} ({})", color(33, "A"), self.dist, color(32, &n.version)),
            (Some(o), None) => format!("{} {} ({})", color(33, "D"), self.dist, color(31, &o.version)),
            (Some(o), Some(n)) => format!("{} {} ({} -> {})", color(32, "M"), self.dist, color(31, &o.version), color(32, &n.version)),
            _ => String::new(),
        }
    }
}

/// (distvname, version, pathname)
type SideKey = (String, String, String);

fn snapshot_changes(old: &Snapshot, new: &Snapshot) -> Vec<SnapshotChange> {
    // dist name => [old, new] as (distvname, version, pathname); a dist from a url or git
    // has no pathname, so it goes by its snapshot name
    let mut dists: BTreeMap<String, [Option<SideKey>; 2]> = BTreeMap::new();
    for (i, s) in [old, new].iter().enumerate() {
        for d in &s.dists {
            let info = crate::dist::DistnameInfo::new(if d.pathname.is_empty() { &d.name } else { &d.pathname });
            let key = if info.dist.is_empty() { d.name.clone() } else { info.dist.clone() };
            dists.entry(key).or_default()[i] = Some((info.distvname, info.version, d.pathname.clone()));
        }
    }
    let mut keys: Vec<String> = dists.keys().cloned().collect();
    keys.sort_by_key(|k| k.to_lowercase());
    let side = |x: &Option<SideKey>| x.as_ref().map(|(_, v, p)| ChangeSide { version: v.clone(), pathname: p.clone() });
    let mut out = vec![];
    for k in keys {
        let [o, n] = &dists[&k];
        let kind = match (o, n) {
            (Some(o), Some(n)) if o.0 == n.0 && o.2 == n.2 => continue,
            (None, Some(_)) => 'A',
            (Some(_), None) => 'D',
            (Some(_), Some(_)) => 'M',
            _ => continue,
        };
        out.push(SnapshotChange { kind, dist: k.clone(), old: side(o), new: side(n) });
    }
    out
}

fn is_changelog(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "changes" | "changelog" | "changes.md" | "changelog.md" | "changes.txt" | "history" | "history.md" | "news" | "changes.pod")
}

/// Whether a changelog line starts the entry for `version`: "0.32  2024-08-16",
/// "v0.32", "## [0.32] - ...", "Version 0.32", "0.32:".
fn starts_entry(line: &str, version: &str) -> bool {
    let v = version.trim_start_matches('v');
    !v.is_empty()
        && line.split_whitespace().take(3).any(|w| {
            let w = w.trim_matches(|c: char| matches!(c, '#' | '*' | '-' | '[' | ']' | '(' | ')' | ':' | ',' | '=' | '\'' | '"'));
            w.strip_prefix('v').unwrap_or(w) == v
        })
}

/// What `new` adds over `old`, for a changelog. By version first: from the line that starts
/// `new_v`'s entry to the one that starts `old_v`'s (newest first or last). Else by text:
/// past the lines both start with (the title), up to where `new` goes on as `old` did
/// (three lines in a row).
fn changelog_added<'a>(old: &str, new: &'a str, old_v: &str, new_v: &str) -> Vec<&'a str> {
    let o: Vec<&str> = old.lines().collect();
    let n: Vec<&'a str> = new.lines().collect();
    let trim = |mut v: Vec<&'a str>| {
        while v.last().is_some_and(|l| l.trim().is_empty()) {
            v.pop();
        }
        while v.first().is_some_and(|l| l.trim().is_empty()) {
            v.remove(0);
        }
        v
    };
    if let (Some(a), Some(b)) = (n.iter().position(|l| starts_entry(l, new_v)), n.iter().position(|l| starts_entry(l, old_v))) {
        if a < b {
            return trim(n[a..b].to_vec());
        }
        // newest last: from just after the old entry's end, which is the next entry's start
        let after = (b + 1..n.len()).find(|&i| i >= a || starts_entry_any(n[i])).unwrap_or(a);
        return trim(n[after.min(a)..].to_vec());
    }
    let mut p = 0;
    while p < o.len() && p < n.len() && o[p].trim_end() == n[p].trim_end() {
        p += 1;
    }
    let rest = &o[p..];
    let key: Vec<&str> = rest.iter().map(|l| l.trim_end()).filter(|l| !l.trim().is_empty()).take(3).collect();
    let mut end = n.len();
    if !key.is_empty() {
        'scan: for q in p..n.len() {
            let mut k = 0;
            for l in &n[q..] {
                let l = l.trim_end();
                if l.trim().is_empty() {
                    continue;
                }
                if l != key[k] {
                    continue 'scan;
                }
                k += 1;
                if k == key.len() {
                    end = q;
                    break 'scan;
                }
            }
        }
    }
    trim(n[p..end].to_vec())
}

/// A line that looks like the start of some version's entry: a version number among its
/// first words
fn starts_entry_any(line: &str) -> bool {
    !line.starts_with([' ', '\t'])
        && line.split_whitespace().take(3).any(|w| {
            let w = w.trim_matches(|c: char| matches!(c, '#' | '*' | '-' | '[' | ']' | '(' | ')' | ':' | ','));
            let w = w.strip_prefix('v').unwrap_or(w);
            w.contains('.') && w.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '_')
        })
}

impl App {
    /// `diff -v`: a git diff of "Dist\n  AUTHOR/Dist-1.0.tar.gz" listings.
    fn text_diff(&self, old: &Snapshot, new: &Snapshot) {
        let mut dists: BTreeMap<String, [Option<String>; 2]> = BTreeMap::new();
        for (i, s) in [old, new].iter().enumerate() {
            for d in &s.dists {
                let path = strip_pause_prefix(&d.pathname);
                let info = crate::dist::DistnameInfo::new(&d.pathname);
                dists.entry(info.dist).or_default()[i] = Some(path);
            }
        }
        let mut keys: Vec<&String> = dists.keys().collect();
        keys.sort_by_key(|k| k.to_lowercase());
        let mut text = [String::new(), String::new()];
        for k in keys {
            for i in 0..2 {
                if let Some(p) = &dists[k][i] {
                    text[i].push_str(&format!("{k}\n  {p}\n"));
                }
            }
        }
        let tmp = bead_home().join("tmp");
        let _ = std::fs::create_dir_all(&tmp);
        let files: Vec<PathBuf> = (0..2).map(|i| crate::atomic::temp_path(&tmp.join(format!("difftool-{i}")))).collect();
        for i in 0..2 {
            let _ = std::fs::write(&files[i], &text[i]);
        }
        let mut c = std::process::Command::new("git");
        c.arg("diff").arg("--no-index");
        if crate::event::color_ok(std::io::IsTerminal::is_terminal(&std::io::stdout())) {
            c.arg("--color");
        }
        if let Ok(out) = c.arg(&files[0]).arg(&files[1]).output() {
            print!("{}", String::from_utf8_lossy(&out.stdout));
        }
        for f in files {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// package => (version, pathname), from the resolved artifacts
fn index_packages(g: &ResolvedGraph) -> BTreeMap<String, (Option<String>, String)> {
    let mut pkgs = BTreeMap::new();
    for (a, _) in g.artifacts() {
        for (pkg, v) in a.provides() {
            pkgs.insert(pkg.clone(), (v.clone(), a.pathname().to_string()));
        }
    }
    pkgs
}

fn strip_pause_prefix(p: &str) -> String {
    let b = p.as_bytes();
    if b.len() > 5 && b[0].is_ascii_uppercase() && b[1] == b'/' && b[2].is_ascii_uppercase() && b[3].is_ascii_uppercase() && b[4] == b'/' {
        p[5..].to_string()
    } else {
        p.to_string()
    }
}

/// `path` relative to `base`, as "./x" or "../x" (git's <rev>:<path> resolves those against cwd).
fn relative_to(path: &Path, base: &Path) -> String {
    let r = crate::store::relative_path(base, path).to_string_lossy().into_owned();
    match r.as_str() {
        "" => ".".into(),
        r if r.starts_with("..") => r.to_string(),
        r => format!("./{r}"),
    }
}

fn parse_snapshot_bytes(b: &[u8]) -> Result<Snapshot> {
    crate::snapshot::parse(&String::from_utf8_lossy(b))
}

fn is_perl_dist(distvname: &str) -> bool {
    let Some(rest) = distvname.strip_prefix("perl-5.") else { return false };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// A developer release, as CPAN::DistnameInfo's maturity reads the name: `-TRIAL`, or an
/// underscore in the version (Foo-1.23_01)
fn is_dev_release(distvname: &str) -> bool {
    distvname.contains("-TRIAL") || distvname.rsplit_once('-').is_some_and(|(_, v)| v.contains('_'))
}

/// bead's own commands: a note for each exact `== V` requirement (the cpanfile's, `bead add
/// Foo@V`'s and `bead update Foo@V`'s, or a dist's) that resolved to a developer release
/// `new` says this run brought into the snapshot, once per module. MetaCPAN, as cpanm asks
/// it, counts them for `== V` (Time::Local 1.31 to 1.34 are TRIALs only); cpanm and Carmel
/// take one silently, as the front ends do.
fn note_dev_releases(graph: &ResolvedGraph, new: impl Fn(&str) -> bool) {
    let mut seen = HashSet::new();
    for e in graph.rec.roots.iter().chain(graph.rec.edges.iter().flatten()) {
        let Some(i) = e.to else { continue };
        if !is_exact(&e.req) || !seen.insert(e.module.as_str()) {
            continue;
        }
        let a = graph.artifact(i);
        let name = a.distname();
        if is_dev_release(&name) && new(&name) {
            crate::event::say(&format!("{} {} is a developer release: using {name}", e.module, a.version_str_for(&e.module)));
        }
    }
}

/// `== V` alone, not part of a range
fn is_exact(req: &str) -> bool {
    req.trim().strip_prefix("==").is_some_and(|v| !v.contains(','))
}

fn strip_illegal(e: &str) -> String {
    e.split_once(": ").map(|(_, r)| r.to_string()).unwrap_or_else(|| e.to_string())
}

/// cpanfile.snapshot as a package index (cpm prefers the snapshot's versions)
pub(crate) fn snapshot_index(path: &Path) -> Result<crate::index::PackagesIndex> {
    let s = Snapshot::load(path)?;
    // a package two dists provide goes to the first, as cpm's `$snapshot->find` does; one
    // with no pathname (a url or git dist) isn't indexed, as the 02packages text left it out
    Ok(crate::index::PackagesIndex::from_entries(
        snapshot_packages(&s, true).into_iter().filter(|(_, (_, path))| !path.is_empty()).map(|(p, (v, path))| (p, v.filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into()), path)),
    ))
}

/// package -> (version, pathname). `first_wins`: cpm's Snapshot resolver; otherwise the last
/// dist wins, as Carton::Index (Carton's and Carmel's --mirror-index) has it
fn snapshot_packages(s: &Snapshot, first_wins: bool) -> BTreeMap<String, (Option<String>, String)> {
    let mut m = BTreeMap::new();
    for d in &s.dists {
        for (p, v) in &d.provides {
            if first_wins && m.contains_key(p) {
                continue;
            }
            m.insert(p.clone(), (v.clone(), d.pathname.clone()));
        }
    }
    m
}

/// The project's cpanfile: here or in a parent directory (what `bead add` edits)
pub fn project_cpanfile() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("PERL_CARMEL_CPANFILE") {
        return Some(PathBuf::from(p));
    }
    let mut cur = cwd();
    loop {
        let f = cur.join("cpanfile");
        if f.is_file() {
            return Some(f);
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// A lib a rollout may replace, checked in rollout_into for every caller (Carton's --path
/// included, PER-116) and before a command writes its lock files: missing, empty (empty
/// directories only), or made by a rollout (`.bead-rollout`, or `.carmel` from Carmel or an
/// older bead). The front ends (Carton, Carmel) also take a Perl lib an installer made (what
/// Carton and cpanm -L leave, so a Carton project's local/ still rolls out): only lib/, bin/,
/// man/ and share/, every file under lib/perl5/ or listed in one of its .packlists. Anything
/// else, such as a lib/Project.pm, is someone else's, and the lib isn't replaced. bead's own
/// commands take no unmarked lib with files in it (PER-201): `bead install -L ~/perl5` would
/// otherwise swap a user's cpanm-made local::lib for the project's few dists.
fn check_rollout_target(dir: &Path) -> Result<()> {
    let names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(d) => d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => bail!("Can't read {}: {e}\n", dir.display()),
    };
    if dir.join(".carmel").exists() || dir.join(ROLLOUT_MARK).exists() {
        return Ok(());
    }
    if native() {
        let files = lib_files(dir, &names);
        if !files.is_empty() {
            let more = if files.len() > 3 { ", ..." } else { "" };
            bail!(
                "{d} isn't empty and wasn't made by bead install -L (it has {}{more}, and no {ROLLOUT_MARK}); not replacing it. bead install -L replaces the directory as a whole: remove {d} first, or roll out somewhere else. To add modules to a local::lib instead, use bead lib install -L {d} MODULE.\n",
                files.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
                d = dir.display(),
            );
        }
        return Ok(());
    }
    let foreign = foreign_files(dir, &names);
    if !foreign.is_empty() {
        let more = if foreign.len() > 3 { ", ..." } else { "" };
        bail!(
            "{} isn't empty and wasn't made by bead or a Perl installer (it has {}{more}); not replacing it. Remove it, or roll out somewhere else.\n",
            dir.display(),
            foreign.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        );
    }
    Ok(())
}

/// The files in `dir` (top-level `names`), relative to it: everything under lib/, bin/, man/
/// and share/ but empty directories, and any other entry
fn lib_files(dir: &Path, names: &[String]) -> Vec<String> {
    fn walk(d: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(d) else {
            out.push(rel.to_string());
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let r = format!("{rel}/{name}");
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(&e.path(), &r, out);
            } else if name != ".DS_Store" {
                out.push(r);
            }
        }
    }
    let mut files = vec![];
    let mut names = names.to_vec();
    names.sort();
    for n in &names {
        let p = dir.join(n);
        let is_dir = std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir());
        match n.as_str() {
            ".DS_Store" => {}
            "lib" | "bin" | "man" | "share" if is_dir => walk(&p, n, &mut files),
            _ => files.push(if is_dir { format!("{n}/") } else { n.clone() }),
        }
    }
    files
}

/// The files in `dir` (top-level `names`) that no Perl installer put there, relative to it
fn foreign_files(dir: &Path, names: &[String]) -> Vec<String> {
    let mut files = lib_files(dir, names);
    if files.is_empty() {
        return files;
    }
    // what the .packlists list, by every path suffix: a moved project's lib still matches
    let mut listed = std::collections::HashSet::new();
    for pl in crate::libs::packlists(&dir.join("lib/perl5")) {
        for path in crate::libs::read_packlist(&pl) {
            let path = path.to_string_lossy();
            for (i, _) in path.match_indices('/') {
                listed.insert(path[i + 1..].to_string());
            }
        }
    }
    files.retain(|f| !(f.starts_with("lib/perl5/") || listed.contains(f)));
    files
}

fn sorted_ci(m: &BTreeMap<String, (Option<String>, String)>) -> Vec<(&String, &(Option<String>, String))> {
    let mut v: Vec<_> = m.iter().collect();
    v.sort_by_key(|(k, _)| k.to_lowercase());
    v
}

/// A 02packages.details.txt as Carton::Index writes it.
fn packages_index(pkgs: &BTreeMap<String, (Option<String>, String)>, generator: &str) -> String {
    let mut out = format!(
        "File:         02packages.details.txt\nURL:          http://www.perl.com/CPAN/modules/02packages.details.txt\nDescription:  Package names found in cpanfile.snapshot\nColumns:      package name, version, path\nIntended-For: Automated fetch routines, namespace documentation.\nWritten-By:   {}\nLine-Count:   {}\nLast-Updated: {}\n\n",
        generator,
        pkgs.len(),
        crate::http::httpdate(std::time::SystemTime::now())
    );
    for (name, (v, path)) in sorted_ci(pkgs) {
        let v = v.clone().unwrap_or_else(|| "undef".into());
        let (mut one, mut two) = (30usize, 8usize);
        if name.len() > one {
            one = (one + 8).saturating_sub(v.len());
            two = v.len();
        }
        out.push_str(&format!("{name:<one$} {v:>two$}  {path}\n"));
    }
    out
}

// ---- test-deps ----------------------------------------------------------------------

impl App {
    /// Run the test suites of the resolved dependency set against exactly that set.
    fn cmd_test_deps(&self, args: &[String]) -> Result<()> {
        let mut jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mut only: Vec<String> = vec![];
        let mut timeout = std::time::Duration::from_secs(30 * 60);
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--timeout" {
                let secs: u64 = it.next().and_then(|v| v.parse().ok()).ok_or_else(|| anyhow!("--timeout needs seconds\n"))?;
                timeout = std::time::Duration::from_secs(secs.max(1));
            } else if a == "-j" || a == "--jobs" {
                jobs = it.next().and_then(|v| v.parse().ok()).ok_or_else(|| anyhow!("-j needs a number\n"))?;
            } else if let Some(v) = a.strip_prefix("-j") {
                jobs = v.parse().map_err(|_| anyhow!("bad -j {v}\n"))?;
            } else {
                only.push(a.clone());
            }
        }

        let main = self.resolved()?;
        let snapshot = self.snapshot()?;
        let selected = |a: &Artifact| (only.is_empty() || only.iter().any(|o| a.provides_pkg(o) || &a.distname() == o)) && a.path.join("t").is_dir();

        // test requirements of the suites to run, resolved against the artifact repository (built if missing)
        let mut test_reqs = Requirements::default();
        {
            let repo = self.repo();
            for p in &main {
                if let Some(a) = repo.by_path(p)
                    && selected(a)
                    && let Some(meta) = a.meta()
                        && let Some(m) = meta.prereqs.get("test", "requires") {
                            for (module, r) in m {
                                test_reqs.add(module, r);
                            }
                        }
            }
        }
        let test_arts = self.resolve_and_build(test_reqs, snapshot.as_ref(), true)?.paths();
        // pin them: the snapshot gains the test requirements' dists, which installs then keep
        // (PER-75), so the next run tests against the same set
        if native() && !self.frozen.get() {
            let repo = self.repo();
            let mut all: Vec<&Artifact> = main.iter().filter_map(|p| repo.by_path(p)).collect();
            for p in &test_arts {
                if let Some(a) = repo.by_path(p)
                    && !all.iter().any(|b| b.path == a.path)
                {
                    all.push(a);
                }
            }
            let before: Vec<String> = snapshot.as_ref().map(|s| s.dists.iter().map(|d| d.name.clone()).collect()).unwrap_or_default();
            self.save_snapshot(&all)?;
            let after: Vec<String> = self.snapshot()?.map(|s| s.dists.iter().map(|d| d.name.clone()).collect()).unwrap_or_default();
            if before != after {
                println!("Pinned the test suites' requirements in cpanfile.snapshot:");
                if !crate::event::errors_only() {
                    for c in dist_changes(&before, &after, &HashSet::new()) {
                        println!("{}", c.line());
                    }
                }
            }
        }

        let repo = self.repo();
        let find = |p: &PathBuf| repo.by_path(p);
        let mut inc: Vec<String> = vec![];
        let mut path: Vec<String> = vec![];
        for p in main.iter().chain(test_arts.iter()) {
            if let Some(a) = find(p) {
                for l in a.nonempty_libs() {
                    let l = l.display().to_string();
                    if !inc.contains(&l) {
                        inc.push(l);
                    }
                }
                for b in a.nonempty_paths() {
                    path.push(b.display().to_string());
                }
            }
        }

        let targets: Vec<&Artifact> = main
            .iter()
            .filter_map(find)
            .filter(|a| selected(a))
            .collect();
        if native() {
            let missing: Vec<&str> = only.iter().filter(|o| !targets.iter().any(|a| a.provides_pkg(o) || &a.distname() == *o)).map(|s| s.as_str()).collect();
            if !missing.is_empty() {
                bail!("No test suite for {} in the project's dependencies\n", missing.join(", "));
            }
        }
        if targets.is_empty() {
            println!("No test suites to run.");
            return Ok(());
        }
        let jobs = jobs.min(targets.len()).max(1);

        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let logdir = bead_home().join("work").join(format!("test-deps-{}.{}", now, std::process::id()));
        std::fs::create_dir_all(&logdir)?;
        if native() {
            println!("Testing {} {} ({} at a time); logs in {}", targets.len(), if targets.len() == 1 { "dist" } else { "dists" }, jobs, logdir.display());
        } else {
            println!("---> Testing {} distributions ({} jobs), logs in {}", targets.len(), jobs, logdir.display());
        }

        let perl = self.perl().path.clone();
        let env_path = format!("{}{}", path.iter().map(|p| format!("{p}:")).collect::<String>(), std::env::var("PATH").unwrap_or_default());
        // bead's own: site_perl off @INC, as `bead exec` has it, so a suite only loads what
        // the project resolved (and perl's core library)
        let mut isolate = vec![];
        if native() {
            let rt = exec_runtime("bead", BEAD_RUNTIME)?;
            let rt = rt.display().to_string();
            let perl = self.perl();
            let hide: Vec<&str> = ["sitearchexp", "sitelibexp"].iter().map(|k| perl.cfg(k)).filter(|v| !v.is_empty()).collect();
            // -I in PERL5OPT too, unless the path has whitespace (perl splits PERL5OPT on it),
            // for a test that clears PERL5LIB
            let opt = if rt.contains(char::is_whitespace) { "-MBead::Isolate".to_string() } else { format!("-I{rt} -MBead::Isolate") };
            isolate = vec![("PERL5OPT".to_string(), opt), ("BEAD_HIDE_INC".to_string(), hide.join(":"))];
            inc.insert(0, rt);
        }
        let perl5lib = inc.join(":");
        let queue = std::sync::Mutex::new(targets.iter().map(|a| (a.distname(), a.path.clone())).collect::<Vec<_>>());
        let failed = std::sync::Mutex::new(vec![]);
        std::thread::scope(|s| {
            for _ in 0..jobs.max(1) {
                s.spawn(|| loop {
                    let Some((name, dir)) = queue.lock().unwrap().pop() else { break };
                    let files = crate::static_install::test_files(&dir, dir.join("Build.PL").exists());
                    if files.is_empty() {
                        continue;
                    }
                    let log = logdir.join(format!("{name}.log"));
                    let start = std::time::Instant::now();
                    // a disposable copy: suites write into their dist dir, and artifacts are immutable
                    let ws = logdir.join(&name);
                    let outcome = match crate::store::copy_tree(&dir, &ws) {
                        Ok(()) => run_tests(&perl, &ws, &files, &perl5lib, &env_path, &isolate, &log, timeout),
                        Err(e) => {
                            let _ = std::fs::write(&log, format!("! Couldn't copy {} to a workspace: {e:#}\n", dir.display()));
                            crate::runner::Outcome::Failed
                        }
                    };
                    let secs = start.elapsed().as_secs_f64();
                    match outcome {
                        crate::runner::Outcome::Ok => {
                            let _ = std::fs::remove_dir_all(&ws);
                            println!("Testing {name} ... OK ({secs:.1}s)");
                        }
                        o => {
                            let how = if matches!(o, crate::runner::Outcome::TimedOut) { "TIMEOUT" } else { "FAIL" };
                            println!("Testing {} ... {} ({:.1}s) see {}", name, how, secs, log.display());
                            failed.lock().unwrap().push(name);
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap();
        if failed.is_empty() {
            if native() {
                println!("All {} passed", targets.len());
            } else {
                println!("---> All {} distributions passed.", targets.len());
            }
            Ok(())
        } else if native() {
            bail!("{} of {} failed: {}\n", failed.len(), targets.len(), failed.join(", "));
        } else {
            bail!("---> {} of {} distributions failed: {}\n", failed.len(), targets.len(), failed.join(", "));
        }
    }
}

/// `isolate`: PERL5OPT and BEAD_HIDE_INC for Bead::Isolate; empty, the shell's PERL5OPT is
/// dropped and nothing set in its place
#[allow(clippy::too_many_arguments)]
fn run_tests(perl: &Path, dir: &Path, files: &[String], perl5lib: &str, path: &str, isolate: &[(String, String)], log: &Path, timeout: std::time::Duration) -> crate::runner::Outcome {
    let Ok(logger) = crate::log::Logger::new(log, true, false, false) else { return crate::runner::Outcome::Failed };
    let mut argv = vec![
        perl.display().to_string(),
        "-MExtUtils::Command::MM".into(),
        "-MTest::Harness".into(),
        "-e".into(),
        "undef *Test::Harness::Switches; test_harness(0, 'blib/lib', 'blib/arch')".into(),
    ];
    argv.extend(files.iter().cloned());
    let env = [("PERL5LIB", perl5lib), ("PATH", path), ("PERL_DL_NONLAZY", "1"), ("PERL_USE_UNSAFE_INC", "1"), ("NONINTERACTIVE_TESTING", "1"), ("PERL_MM_USE_DEFAULT", "1")];
    let spec = crate::runner::Spec {
        argv: crate::runner::Argv::List(argv),
        cwd: dir.to_path_buf(),
        env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).chain(isolate.iter().cloned()).collect(),
        env_remove: if isolate.is_empty() { vec!["PERL5OPT".into()] } else { vec![] },
    };
    crate::runner::run(&logger, &spec, Some(timeout), log.parent().unwrap_or(dir))
}

// ---- resolver (Carmel::Resolver) ----------------------------------------------------

/// Where the cpanfile says a module comes from
#[derive(Debug, Clone)]
enum Pin {
    /// `dist => 'AUTHOR/Foo-1.0.tar.gz'`: the build's Dist-Version, and its full PAUSE path
    /// when the pin names the author (another author's Foo-1.0 isn't it)
    Dist(String, Option<String>),
    /// `url => ...`: what the build was made from (a URL, or an absolute path)
    Url(String),
    /// `git => URL, ref => REF`
    Git(String, Option<String>),
}

impl Pin {
    fn dist(path: &str) -> Pin {
        let path = crate::dist::expand_pause_path(path);
        let info = crate::dist::DistnameInfo::new(&path);
        Pin::Dist(info.distvname, (!info.cpanid.is_empty()).then_some(path))
    }

    /// Built from a git repo, a local path or a URL outside CPAN's authors/id, as a cpanfile
    /// `git` or `url` asked: not CPAN's release of that version
    fn from_elsewhere(a: &Artifact) -> bool {
        a.pathname().is_empty() && (a.git().is_some() || a.target().is_some_and(|t| t.contains('/')))
    }

    fn matches(&self, a: &Artifact) -> bool {
        match self {
            Pin::Dist(d, path) => &a.distname() == d && path.as_ref().is_none_or(|p| same_pause_path(a.pathname(), p)),
            Pin::Url(u) => a.target() == Some(u.as_str()),
            Pin::Git(g, r) => a.git() == Some((g.as_str(), r.as_deref())),
        }
    }
}

struct Resolver<'a> {
    repo: &'a Repository,
    snapshot: Option<&'a Snapshot>,
    core: &'a HashMap<String, String>,
    /// when set, a requirement not in the snapshot is satisfied only by an artifact at the
    /// index's version (CPAN's, or the project mirror's), unless the requirement rules it out
    /// loads that index, only when an unpinned requirement needs it
    latest: Option<Box<dyn Fn() -> Option<std::sync::Arc<crate::index::PackagesIndex>> + 'a>>,
    latest_index: OnceLock<Option<std::sync::Arc<crate::index::PackagesIndex>>>,
    /// module -> where the cpanfile says it comes from (`dist`, `url`, `git`)
    pins: HashMap<String, Pin>,
    /// module -> the cpanfile's build options for it (configure_args, env): a dist
    /// providing it is used only as a build made with those, and a build made with options
    /// only where they're asked for (PER-73)
    build_opts: Vec<(String, crate::cpanfile::ModuleOptions)>,
    /// the perl the builds are for: what distroprefs match on
    perl: &'a Perl,
    /// the project's distroprefs, as its builds were made with (Engine::pref)
    prefs: &'static crate::distroprefs::Prefs,
    /// module -> each requirement merged into it and who asked (a dist, or the cpanfile),
    /// to explain a conflict
    why: std::cell::RefCell<HashMap<String, Vec<(String, String)>>>,
    /// install --frozen: every module comes from the snapshot, never from whatever else is
    /// in the artifact repository (a new requirement already built for another project got in)
    frozen: bool,
    /// after the engine resolved the project: only the artifacts it chose, so its choice is
    /// the answer, not whichever other build in the artifact repository also satisfies a requirement
    allowed: Option<&'a HashSet<PathBuf>>,
    /// the fallback pass after the engine ran (resolve_and_build): what it chose, which a
    /// cooldown takes for a module the snapshot doesn't pin; anything else in the artifact repository
    /// otherwise (a build-only dependency the engine counted as satisfied)
    chosen: Option<&'a HashSet<PathBuf>>,
    /// requirements that narrow a module without asking for it (PER-35)
    constraints: Vec<Constraint>,
    /// the cpanfile's `requires 'perl'`, when an artifact that needs a newer perl isn't taken
    /// for a module nothing pins (PER-35): the newest release that fits is, by MetaCPAN
    perl_ceiling: Option<Version>,
    /// what the walk chose (PER-83): the commands that show the project read it
    graph: std::cell::RefCell<GraphRec>,
}

/// A requirement on a module that nothing asked for, which narrows it wherever it's asked
/// for: `< 3.24` when HTML-Tagset-3.24 needs a newer perl than the cpanfile's
/// `requires 'perl'` allows (PER-35). The resolver and the engine both merge it in.
#[derive(Clone, Debug)]
struct Constraint {
    module: String,
    req: String,
    /// why, as a conflict or a missing module explains it
    why: String,
}

/// The releases among `artifacts` that need a newer perl than `min`, and the perl each needs
fn too_new_for_perl<'b>(artifacts: &[&'b Artifact], min: &Version) -> Vec<(&'b Artifact, String)> {
    artifacts.iter().filter_map(|a| Some((*a, artifact_perl_too_new(a, min)?))).collect()
}

/// The perl `a` needs, when it's newer than `min`
fn artifact_perl_too_new(a: &Artifact, min: &Version) -> Option<String> {
    let want = a.requirements().get("perl")?.to_string();
    let need = Requirement::parse(&want).ok()?.minimum?;
    (&need > min).then_some(want)
}


/// One requirement and the artifact (a node of the graph) that satisfied it
struct Edge {
    module: String,
    /// as its requirer declared it ("0" or "" for any version)
    req: String,
    /// the requirer's phases that ask for it (`store::phase` bits); 0 for the cpanfile's
    phases: u8,
    /// None: left to core (the perl's own copy satisfies it)
    to: Option<usize>,
}

/// The resolver's walk: artifacts in the order it first reached them, at that depth, and for
/// each, what its requirements resolved to, with the phases that ask for each.
#[derive(Default)]
struct GraphRec {
    nodes: Vec<(PathBuf, usize)>,
    index: HashMap<PathBuf, usize>,
    edges: Vec<Vec<Edge>>,
    /// the cpanfile's requirements
    roots: Vec<Edge>,
}

/// The resolved project: what tree, show, list and the rest print (PER-83)
struct ResolvedGraph {
    repo: std::rc::Rc<Repository>,
    rec: GraphRec,
}

impl ResolvedGraph {
    fn artifact(&self, i: usize) -> &Artifact {
        self.repo.by_path(&self.rec.nodes[i].0).expect("the resolver found it in the artifact repository")
    }

    /// (artifact, depth) in the order the walk reached them
    fn artifacts(&self) -> impl Iterator<Item = (&Artifact, usize)> {
        (0..self.rec.nodes.len()).map(|i| (self.artifact(i), self.rec.nodes[i].1))
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.rec.nodes.iter().map(|(p, _)| p.clone()).collect()
    }

    /// the first artifact the walk reached that provides `module`
    fn find(&self, module: &str) -> Option<usize> {
        (0..self.rec.nodes.len()).find(|&i| self.artifact(i).provides_pkg(module))
    }

    /// The runtime closure of the cpanfile's requirements that `wanted` keeps: the nodes
    /// reached from them through runtime edges only, in walk order. What goes on @INC and
    /// into local/; configure/build-only dependencies (and test modules some dists declare as
    /// build requires) stay in the artifact repository and the snapshot.
    ///
    /// A requirement the walk left to core still reaches the project's build of the module
    /// when there is one (another dist needed a newer release than core's), as the closure
    /// over META did before it read the graph.
    fn runtime_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        let mut by_pkg: Option<HashMap<&str, usize>> = None;
        let mut target = |e: &Edge| -> Option<usize> {
            e.to.or_else(|| {
                let m = by_pkg.get_or_insert_with(|| {
                    let mut m = HashMap::new();
                    for i in 0..rec.nodes.len() {
                        for p in self.artifact(i).provides().keys() {
                            m.entry(p.as_str()).or_insert(i);
                        }
                    }
                    m
                });
                m.get(e.module.as_str()).copied()
            })
        };
        let mut seen = vec![false; rec.nodes.len()];
        let mut todo: Vec<usize> = rec.roots.iter().filter(|e| wanted(&e.module)).filter_map(&mut target).collect();
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            todo.extend(rec.edges[i].iter().filter(|e| e.phases & crate::store::phase::RUNTIME != 0).filter_map(&mut target));
        }
        (0..rec.nodes.len()).filter(|&i| seen[i]).map(|i| rec.nodes[i].0.clone()).collect()
    }
}

/// Where the project resolver looks for a module's build, in `ORDER`; the first source that
/// applies decides, with a build or with none (the module is missing, and the engine builds
/// it). The step towards one resolver (docs/RESOLVER.md, step 4): the engine's lookups
/// (pins, mirror, MetaDB, MetaCPAN, 02packages) are to come after these.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ArtifactSource {
    /// the snapshot pins the module: that dist's build
    Snapshot,
    /// the cpanfile's `dist`, `url` or `git` for it (or for a dist that provides it)
    CpanfilePin,
    /// a cooldown: the engine picks by release date, then its pick
    Cooldown,
    /// the artifact repository: the newest build that fits, at the index's latest version
    /// when there's a "latest" floor (Carmel #65), and not one too new for the perl ceiling
    Artifacts,
}

impl ArtifactSource {
    const ORDER: [ArtifactSource; 4] = [ArtifactSource::Snapshot, ArtifactSource::CpanfilePin, ArtifactSource::Cooldown, ArtifactSource::Artifacts];
}

/// One lookup of the walk: the module, its merged requirement, the snapshot's dist for it
/// (when that dist fits), the cpanfile's pin, and every requirement merged so far
struct Query<'q, 'a> {
    module: &'q str,
    want: &'q str,
    dist: Option<&'a SnapshotDist>,
    pin: Option<&'q Pin>,
    root: &'q Requirements,
}

type FoundCb<'b> = dyn FnMut(&Artifact, usize) + 'b;
type MissingCb<'b> = dyn FnMut(&str, &str, usize) + 'b;
/// module -> the merged requirement an earlier walk ended with, and who asked for it
type Seeds = BTreeMap<String, (String, Vec<(String, String)>)>;

impl<'a> Resolver<'a> {
    /// Walk the cpanfile's requirements to a fixpoint. The walk is greedy: a module is
    /// picked against the requirements merged so far, so a dist reached later can tighten
    /// the requirement on a module already picked (Module::Implementation's Try::Tiny 0 took
    /// the snapshot's 0.06, then Test::Fatal asked for >= 0.07). Then the walk starts again
    /// with each such module's final merged requirement in from the start, as Carmel's root
    /// requirements carry over from one pass to the next, until every pick satisfies every
    /// requirement on what the walk took from it (a stale copy of a package inside a dist
    /// picked for something else, where the walk took that package from another dist or from
    /// core, isn't checked); `found` and `missing` hear only that last walk. A pick
    /// that still doesn't (a cpanfile pin) is an error naming the module, the requirers and
    /// their ranges; under --frozen, the walk itself says the snapshot's pin is ruled out.
    fn resolve(&self, root: &mut Requirements, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        let mut seeds = Seeds::new();
        for round in 0.. {
            *self.graph.borrow_mut() = GraphRec::default();
            self.why.borrow_mut().clear();
            let mut r = root.clone();
            let mut picks: Vec<(PathBuf, usize)> = vec![];
            let mut absent: Vec<(String, String, usize)> = vec![];
            self.walk(&mut r, &seeds, &mut |a, d| picks.push((a.path.clone(), d)), &mut |m, v, d| absent.push((m.to_string(), v.to_string(), d)))?;
            // what a pick provides that the final requirements rule out
            let mut tighter = vec![];
            let mut stuck = vec![];
            // which node each requirement on a package resolved to (None: core)
            let targets: HashMap<String, Vec<Option<usize>>> = {
                let g = self.graph.borrow();
                let mut t: HashMap<String, Vec<Option<usize>>> = HashMap::new();
                for e in g.roots.iter().chain(g.edges.iter().flatten()) {
                    t.entry(e.module.clone()).or_default().push(e.to);
                }
                t
            };
            for (p, _) in &picks {
                let Some(a) = self.repo.by_path(p) else { continue };
                let node = self.graph.borrow().index.get(p).copied();
                for (pkg, v) in a.provides() {
                    let v = v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0");
                    if r.accepts_module(pkg, v) {
                        continue;
                    }
                    // a copy of a package the walk took from another dist or from core,
                    // inside a dist picked for something else, isn't this pick's to meet
                    if node.is_none() || !targets.get(pkg).is_some_and(|ts| ts.contains(&node)) {
                        continue;
                    }
                    let want = r.get(pkg).unwrap_or("0").to_string();
                    let lines = self.why.borrow().get(pkg).cloned().unwrap_or_default();
                    if seeds.get(pkg).is_some_and(|(s, _)| s == &want) {
                        stuck.push(not_satisfied_message(pkg, &a.distname(), v, &lines, self.pin_for(pkg).is_some()));
                    } else {
                        tighter.push((pkg.clone(), (want, lines)));
                    }
                }
            }
            if !stuck.is_empty() || (!tighter.is_empty() && round >= 16) {
                stuck.extend(tighter.iter().filter_map(|(pkg, (_, lines))| {
                    let (p, _) = picks.iter().find(|(p, _)| self.repo.by_path(p).is_some_and(|a| a.provides_pkg(pkg)))?;
                    let a = self.repo.by_path(p)?;
                    Some(not_satisfied_message(pkg, &a.distname(), &a.version_str_for(pkg), lines, self.pin_for(pkg).is_some()))
                }));
                bail!("{}", stuck.concat());
            }
            if tighter.is_empty() {
                *root = r;
                for (p, d) in &picks {
                    if let Some(a) = self.repo.by_path(p) {
                        found(a, *d);
                    }
                }
                for (m, v, d) in &absent {
                    missing(m, v, *d);
                }
                return Ok(());
            }
            crate::trace::mark(|| format!("resolver: picks ruled out later, walking again with {:?}", tighter.iter().map(|(m, (v, _))| format!("{m} {v}")).collect::<Vec<_>>()));
            seeds.extend(tighter);
        }
        unreachable!()
    }

    /// One walk of the cpanfile's requirements: `seeds` narrow what's asked for from the start
    fn walk(&self, root: &mut Requirements, seeds: &Seeds, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        let clone = root.clone();
        {
            let mut why = self.why.borrow_mut();
            for (m, v) in &root.map {
                why.entry(m.clone()).or_default().push((v.clone(), "cpanfile".into()));
            }
            // they narrow what's asked for, and aren't walked themselves
            for c in &self.constraints {
                let lines = why.entry(c.module.clone()).or_default();
                lines.push((c.req.clone(), c.why.clone()));
                if root.try_add(&c.module, &c.req).is_err() {
                    bail!("{}", conflict_message(&c.module, lines));
                }
            }
            // from an earlier walk: who asked, so a conflict names them, not the seed
            for (m, (req, from)) in seeds {
                let lines = why.entry(m.clone()).or_default();
                for l in from {
                    if !lines.contains(l) {
                        lines.push(l.clone());
                    }
                }
                if root.try_add(m, req).is_err() {
                    bail!("{}", conflict_message(m, lines));
                }
            }
        }
        let mut seen = HashSet::new();
        self.recurse(&clone, &BTreeMap::new(), root, &mut seen, None, 0, found, missing)
    }

    /// Record that `parent`'s requirement on `module` resolved to `to` (None: core)
    fn add_edge(&self, parent: Option<usize>, module: &str, reqs: &Requirements, phases: &BTreeMap<String, u8>, to: Option<usize>) {
        let e = Edge { module: module.to_string(), req: reqs.map.get(module).cloned().unwrap_or_default(), phases: phases.get(module).copied().unwrap_or(0), to };
        let mut g = self.graph.borrow_mut();
        match parent {
            Some(p) => g.edges[p].push(e),
            None => g.roots.push(e),
        }
    }

    /// `parent`: the node whose requirements `reqs` are (and `phases`, which of its phases
    /// ask for each); None for the cpanfile's
    #[allow(clippy::too_many_arguments)]
    fn recurse(&self, reqs: &Requirements, phases: &BTreeMap<String, u8>, root: &mut Requirements, seen: &mut HashSet<PathBuf>, parent: Option<usize>, depth: usize, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        for module in reqs.map.keys() {
            if module == "perl" {
                continue;
            }
            let mut want = root.get(module).unwrap_or("0").to_string();
            let dist = self.find_in_snapshot(module, root);
            if !self.should_handle(module, &want, dist) {
                self.add_edge(parent, module, reqs, phases, None);
                continue;
            }
            let pin = self.pin_for(module);
            if self.frozen && dist.is_none() && self.snapshot.is_some() {
                let src = self.why.borrow().get(module).and_then(|w| w.last().map(|(_, who)| who.clone())).unwrap_or_else(|| "cpanfile".into());
                let by = if src == "cpanfile" { "the cpanfile".to_string() } else { src };
                // a core module the snapshot's perl had new enough, and this perl doesn't
                // (Carton #125): the snapshot records no core modules
                if let Some(core_v) = self.core.get(module) {
                    let core_v = if core_v.is_empty() { "0" } else { core_v.as_str() };
                    bail!(
                        "{module} {} (required by {by}) isn't in cpanfile.snapshot, which doesn't record core modules, and this perl's core has {module} {core_v}: an older perl than the snapshot was made with? It can't be installed with --frozen. Install without --frozen to add it to the snapshot.\n",
                        show_req(&want)
                    );
                }
                // the snapshot has it, at a version a requirement rules out: say which one
                if native()
                    && let Some(d) = self.snapshot.and_then(|s| s.find_module(module))
                {
                    let pinned = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into());
                    let why = self.why.borrow().get(module).cloned().unwrap_or_default();
                    let fails = why.iter().find(|(r, _)| !crate::engine::satisfy_version(&pinned, r)).cloned();
                    let msg = match fails {
                        Some((r, who)) => format!(
                            "cpanfile.snapshot pins {}, and {} needs {module} {}",
                            d.name,
                            if who == "cpanfile" { "the cpanfile".to_string() } else { who },
                            show_req(&r)
                        ),
                        None => format!("cpanfile.snapshot pins {}, which isn't the build the cpanfile asks for", d.name),
                    };
                    bail!("{msg}, so it can't be installed with --frozen. Run `bead install` without --frozen to update the snapshot, and commit it.\n");
                }
                if native() {
                    // a dist's prereqs can depend on the OS or perl (dynamic_config) (PER-47)
                    let hint = if by == "the cpanfile" { "" } else { " If the snapshot was written on another OS or perl, a dist can need other modules here: run `bead install` once on this one, and commit what it adds." };
                    bail!("{module} (required by {by}) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Run `bead install` without --frozen to add it, and commit the snapshot.{hint}\n");
                }
                bail!("{module} (required by {by}) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Install without --frozen to update the snapshot.\n");
            }
            let q = Query { module, want: &want, dist, pin, root };
            let artifact = ArtifactSource::ORDER.iter().find_map(|&src| self.lookup(src, &q)).flatten();
            match artifact {
                Some(a) => {
                    let node = {
                        let mut g = self.graph.borrow_mut();
                        match g.index.get(&a.path) {
                            Some(&i) => i,
                            None => {
                                let i = g.nodes.len();
                                g.nodes.push((a.path.clone(), depth));
                                g.index.insert(a.path.clone(), i);
                                g.edges.push(vec![]);
                                i
                            }
                        }
                    };
                    self.add_edge(parent, module, reqs, phases, Some(node));
                    if !seen.insert(a.path.clone()) {
                        continue;
                    }
                    found(a, depth);
                    let (areqs, aphases) = a.phased_requirements();
                    for (m, new) in &areqs.map {
                        let old = root.get(m).unwrap_or("0").to_string();
                        root.try_add(m, new).map_err(|e| {
                            if native() {
                                let mut lines = self.why.borrow().get(m).cloned().unwrap_or_default();
                                lines.push((new.clone(), a.distname()));
                                return anyhow!("{}", conflict_message(m, &lines));
                            }
                            anyhow!("Found conflicting requirement for {}: '{}' <=> '{}' ({}): {}\n", m, old, new, a.distname(), strip_illegal(&e))
                        })?;
                        self.why.borrow_mut().entry(m.clone()).or_default().push((new.clone(), a.distname()));
                    }
                    self.recurse(&areqs, &aphases, root, seen, Some(node), depth + 1, found, missing)?;
                }
                None => {
                    if let Some(d) = dist {
                        want = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                    }
                    missing(module, &want, depth);
                }
            }
        }
        Ok(())
    }

    /// A build from another source than the cpanfile's doesn't count, even the snapshot's
    /// (the source changed): it's built again. Nor one the engine didn't choose, once it has
    /// (`allowed`), nor one made with other build options or distroprefs.
    fn usable(&self, a: &Artifact, pin: Option<&Pin>) -> bool {
        self.allowed.is_none_or(|s| s.contains(&a.path))
            && self.build_ok(a)
            && match pin {
                Some(p) => p.matches(a),
                // and a build from a repo or a patched tarball is only for those asking for it
                None => !Pin::from_elsewhere(a),
            }
    }

    /// Ask one source for a build of `q.module`: None when it doesn't apply (the next one is
    /// asked), Some(None) when it applies and has none (the module is missing)
    fn lookup(&self, src: ArtifactSource, q: &Query<'_, 'a>) -> Option<Option<&'a Artifact>> {
        let (module, want, root) = (q.module, q.want, q.root);
        let ok = |a: &Artifact| self.usable(a, q.pin);
        let repo: &'a Repository = self.repo;
        match src {
            ArtifactSource::Snapshot => {
                let d = q.dist?;
                // the snapshot's own release: another author's dist of the same name and
                // version is another archive (PER-147)
                let ok = |a: &Artifact| ok(a) && (d.pathname.is_empty() || same_pause_path(a.pathname(), &d.pathname));
                Some(repo.find_dist_where(module, &d.name, ok).or_else(|| repo.find_dist(&d.name).filter(|a| ok(a))))
            }
            ArtifactSource::CpanfilePin => {
                q.pin?;
                Some(repo.find_match(module, ok))
            }
            // a cooldown: the engine picks each version the snapshot doesn't pin, by date
            // (PER-91); what's in the artifact repository may be too new. Not for a module the
            // cooldown exempts: refusing its fresh build failed `bead update --cooldown-exempt
            // Foo Foo` with "didn't install" (PER-119)
            ArtifactSource::Cooldown => {
                // an exemption may name the dist: the snapshot's, else a build's in the
                // artifact repository, says which it is
                let dist = || q.dist.map(|d| d.pathname.as_str()).filter(|p| !p.is_empty()).or_else(|| repo.find_match(module, ok).map(Artifact::pathname)).map(crate::cooldown::dist_name);
                if !(self.allowed.is_none() && crate::cooldown::applies(module, None) && crate::cooldown::applies(module, dist().as_deref())) {
                    return None;
                }
                Some(match self.chosen {
                    // before the engine ran: let it pick, by date
                    None => None,
                    // the fallback pass (PER-119): the engine's pick, else a build in the
                    // artifact repository released before the cooldown, by a known date (PER-202)
                    Some(c) => repo.find_match(module, |a| ok(a) && c.contains(&a.path) && accepts_all(root, a.provides())).or_else(|| {
                        let http = Http::new();
                        repo.find_match(module, |a| {
                            ok(a) && accepts_all(root, a.provides())
                                && crate::cooldown::release_date(&http, &cache_dir(), &crate::dist::expand_pause_path(a.pathname())).is_some_and(|t| !crate::cooldown::too_new(t))
                        })
                    }),
                })
            }
            ArtifactSource::Artifacts => {
                // CPAN's latest, until the engine has chosen (then its choice stands)
                let latest = self.latest().filter(|_| self.allowed.is_none()).and_then(|i| i.lookup(module)).and_then(|f| f.version).filter(|v| v != "undef" && root.accepts_module(module, v));
                let floor = latest.as_deref().and_then(Version::parse);
                let pick = |floor: Option<&Version>, fits: &dyn Fn(&Artifact) -> bool| {
                    repo.find_match(module, |a| ok(a) && accepts_all(root, a.provides()) && floor.is_none_or(|f| &a.version_for(module) == f) && fits(a))
                };
                // before the engine runs, not a release that needs a newer perl than the
                // cpanfile's (PER-35): the engine would pass it over, in a round of its own
                let ceiling = self.perl_ceiling.as_ref().filter(|_| self.allowed.is_none() && self.chosen.is_none() && !want.trim_start().starts_with("=="));
                Some(match ceiling {
                    None => pick(floor.as_ref(), &|_| true),
                    Some(c) => {
                        let fits = |a: &Artifact| artifact_perl_too_new(a, c).is_none();
                        pick(floor.as_ref(), &fits).or_else(|| {
                            // the latest needs a newer perl: the newest release that fits
                            let newest = pick(floor.as_ref(), &|_| true)?;
                            let dist = crate::cooldown::dist_name(newest.pathname());
                            let older = crate::cooldown::older_release_for_perl(&Http::new(), &cache_dir(), module, Some(&dist), Some(want), latest.as_deref()?, c)?;
                            pick(Some(&Version::parse(older.version.as_deref()?)?), &fits)
                        })
                    }
                })
            }
        }
    }

    fn latest(&self) -> Option<&crate::index::PackagesIndex> {
        let load = self.latest.as_ref()?;
        self.latest_index.get_or_init(load).as_deref()
    }

    /// Is it the project's to provide, not core's: `core` is `App::core` (the one core rule,
    /// deprecated modules left out), and core's version doesn't meet the requirement, or the
    /// snapshot pins a newer release than core has
    fn should_handle(&self, module: &str, want: &str, dist: Option<&SnapshotDist>) -> bool {
        let Some(core_v) = self.core.get(module) else { return true };
        let core_v = if core_v.is_empty() { "0" } else { core_v };
        if !Requirement::parse(want).map(|r| r.accepts_str(core_v)).unwrap_or(false) {
            return true;
        }
        match dist {
            Some(d) => {
                let dv = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                Version::parse(&dv).unwrap_or_else(Version::zero) > Version::parse(core_v).unwrap_or_else(Version::zero)
            }
            None => false,
        }
    }

    /// The build was made with the cpanfile's options for what it provides, or with none
    /// when the cpanfile has none for it (PER-73), and with the distroprefs document that
    /// applies to its release, or with none when none does: the key the engine gives it
    fn build_ok(&self, a: &Artifact) -> bool {
        let opts = self.build_opts.iter().find(|(m, _)| a.provides().contains_key(m) || m.replace("::", "-") == a.package().replace("::", "-")).map(|(_, o)| o);
        let pref = self.prefs.for_pathname(Some(a.pathname()), self.perl);
        a.build_key() == crate::distroprefs::build_key(opts, pref.as_deref()).as_deref()
    }

    /// The cpanfile's pin for a module: its own, or else that of a pinned build that provides
    /// it, so another package of a pinned dist (XML::SAX::DocumentLocator, with XML::SAX
    /// pinned to a repo) comes from that build, not from another release of the dist (PER-122)
    /// A `dist` pin's builds are found by their directory name (PER-162): only a `url` or
    /// `git` pin needs the package index, which reads every artifact in the repository.
    fn pin_for(&self, module: &str) -> Option<&Pin> {
        self.pins.get(module).or_else(|| {
            self.pins.values().filter(|p| matches!(p, Pin::Dist(..))).find(|p| {
                let Pin::Dist(d, _) = p else { return false };
                self.repo.by_distname(d).any(|a| a.provides_pkg(module) && p.matches(a))
            })
        }).or_else(|| self.pins.values().filter(|p| !matches!(p, Pin::Dist(..))).find(|p| self.repo.list(module).into_iter().any(|a| p.matches(a))))
    }

    fn find_in_snapshot(&self, module: &str, root: &Requirements) -> Option<&'a SnapshotDist> {
        let d = self.snapshot?.find_module(module)?;
        // pinned elsewhere: the snapshot's dist counts only if its build is from there
        match self.pin_for(module) {
            Some(Pin::Dist(dv, path)) if dv != &d.name || path.as_ref().is_some_and(|p| !same_pause_path(&d.pathname, p)) => return None,
            Some(p @ (Pin::Url(_) | Pin::Git(..))) if self.repo.find_dist_where(module, &d.name, |a| p.matches(a)).is_none() => return None,
            _ => {}
        }
        accepts_all(root, &d.provides).then_some(d)
    }
}

/// Two PAUSE paths for the same archive, either written short (AUTHOR/Foo-1.0.tar.gz) or in
/// full (A/AU/AUTHOR/Foo-1.0.tar.gz)
fn same_pause_path(a: &str, b: &str) -> bool {
    a == b || crate::dist::expand_pause_path(a) == crate::dist::expand_pause_path(b)
}

fn accepts_all(reqs: &Requirements, provides: &BTreeMap<String, Option<String>>) -> bool {
    provides.iter().all(|(pkg, v)| reqs.accepts_module(pkg, v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")))
}

// ---- runner (Carmel::Runner) --------------------------------------------------------

/// `bead exec`/`run`: say so when the perl they'd run (the pinned one, else PATH's) isn't the
/// version and archname the project was installed for, whose builds are on @INC (PER-81;
/// Carton #98, #128, #213). Only a different path costs a (cached) perl probe.
fn warn_other_perl(built: &serde_json::Value, requires: Option<Option<&str>>) {
    if let Some((version, arch, p, now)) = other_perl_given(built, requires) {
        eprintln!(
            "! This project was installed for perl {version} ({arch}), but this runs perl {} ({}) at {}; run `bead install` to build its modules for this perl.",
            p.cfg("version"),
            p.archname,
            now.display()
        );
    }
}

/// The perl `bead exec` would run, when it isn't the version and archname env.json's `perl`
/// says the project was installed for: (that version, that archname, this perl, its path).
pub(crate) fn other_perl(built: &serde_json::Value) -> Option<(String, String, crate::perl::Perl, PathBuf)> {
    other_perl_given(built, None)
}

/// `other_perl`, with the cpanfile's `requires 'perl'` as env.json recorded it (perls::pinned_bin_given)
pub(crate) fn other_perl_given(built: &serde_json::Value, requires: Option<Option<&str>>) -> Option<(String, String, crate::perl::Perl, PathBuf)> {
    let (Some(path), Some(version), Some(arch)) = (built["path"].as_str(), built["version"].as_str(), built["archname"].as_str()) else { return None };
    let now = match crate::perls::pinned_bin_given(requires) {
        Some(bin) => bin.join("perl"),
        None => {
            let p = crate::perl::which("perl")?;
            crate::perl::resolve_plenv_shim(&p).unwrap_or(p)
        }
    };
    if now == Path::new(path) {
        return None;
    }
    let p = crate::perl::Perl::detect_cached(&now).ok()?;
    (p.cfg("version") != version || p.archname != arch).then(|| (version.to_string(), arch.to_string(), p, now))
}

/// Where native projects keep what `bead exec` needs (`env.json`); `bead carmel` keeps
/// Carmel's `.carmel/MySetup.pm`.
pub(crate) const NATIVE_DIR: &str = ".bead";

struct Runner {
    base: String,
    path: Vec<String>,
    inc: Vec<String>,
    local: Option<String>,
    runtime: PathBuf,
    /// native: the site dirs Bead::Isolate takes off @INC; None: Carmel::Setup
    hide_inc: Option<Vec<String>>,
    /// the cpanfile's `requires 'perl'` env.json recorded, when env.json is current for the
    /// cpanfile (Some(None): it has none); None: the cpanfile is evaluated to pick the perl
    requires_perl: Option<Option<String>>,
}

impl Runner {
    fn new() -> Result<Runner> {
        // a bad BEAD_PERL or .perl-version fails here, not by running the perl on PATH
        crate::perls::check_pin()?;
        if native() {
            return Self::new_native();
        }
        let path = std::env::var("PERL_CARMEL_PATH").unwrap_or_else(|_| ".".into());
        let pm = Path::new(&path).join(".carmel/MySetup.pm");
        if !pm.exists() {
            bail!("Can't locate .carmel/MySetup.pm in '{path}'. You need to run `carmel install` first.\n");
        }
        let json = std::fs::read_to_string(Path::new(&path).join(".carmel/MySetup.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
        let inc = json.as_ref().map(|j| strs(&j["inc"])).unwrap_or_default();
        let (base, paths) = match json {
            Some(j) => (j["base"].as_str().unwrap_or(".").to_string(), strs(&j["path"])),
            None => {
                // a MySetup.pm written by Carmel itself: ask perl
                let out = std::process::Command::new("perl")
                    .arg("-e")
                    .arg(r#"require $ARGV[0]; my $e = \%Carmel::MySetup::environment; print join("\n", $e->{base}, @{$e->{path} || []}), "\n""#)
                    .arg(&pm)
                    .output()?;
                if !out.status.success() {
                    bail!("{}", String::from_utf8_lossy(&out.stderr));
                }
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                let mut lines = text.lines().map(String::from);
                (lines.next().unwrap_or_else(|| ".".into()), lines.collect())
            }
        };
        let local = Path::new(&path).join("local/.carmel").exists().then(|| format!("{base}/local"));
        // Carmel #12: say so when the cpanfile changed after the last install
        let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        if let (Some(cf), Some(setup)) = (mtime(&Path::new(&path).join("cpanfile")), mtime(&pm))
            && cf > setup
        {
            eprintln!("! cpanfile has changed since the last `carmel install`; run it to pick up the changes.");
        }
        Ok(Runner { base, path: paths, inc, local, runtime: exec_runtime("carmel", CARMEL_RUNTIME)?, hide_inc: None, requires_perl: None })
    }

    fn new_native() -> Result<Runner> {
        // this cpanfile's install, never another's
        let project = crate::project_state::project();
        let env = project.env_json();
        let text = std::fs::read_to_string(&env).map_err(|_| {
            let what = if project.default { "This project".to_string() } else { format!("{} in this project", project.name) };
            anyhow!("{what} isn't installed yet (no {}): run `bead install{}` first.\n", env.display(), project.flag())
        })?;
        let j: serde_json::Value = serde_json::from_str(&text).map_err(|e| anyhow!("reading {}: {e}\n", env.display()))?;
        let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
        let base = j["base"].as_str().unwrap_or(".").to_string();
        let local = rolled_out_for(&project, &in_root("local")).then(|| format!("{base}/local"));
        crate::project_state::warn_exec(&j);
        let requires_perl = crate::project_state::recorded_requires_perl(&j);
        warn_other_perl(&j["perl"], requires_perl.as_ref().map(|r| r.as_deref()));
        Ok(Runner { base, path: strs(&j["path"]), inc: strs(&j["inc"]), local, runtime: exec_runtime("bead", BEAD_RUNTIME)?, hide_inc: Some(strs(&j["hide_inc"])), requires_perl })
    }

    fn env(&self) -> Vec<(String, String)> {
        let join = |sep: &str, var: &str, mut list: Vec<String>| {
            if let Ok(v) = std::env::var(var)
                && !v.is_empty() {
                    list.push(v);
                }
            list.join(sep)
        };
        // bead's own commands: a rolled-out local/ comes first, then the artifacts, which also
        // have the test and develop requirements a native rollout leaves out
        let native = self.hide_inc.is_some();
        let mut path = match &self.local {
            Some(l) if native => std::iter::once(format!("{l}/bin")).chain(self.path.iter().cloned()).collect(),
            Some(l) => vec![format!("{}/bin", l)],
            None => self.path.clone(),
        };
        // the pinned perl's bin dir, after the artifacts' and ahead of the shell's PATH, so
        // `perl` is the one the artifacts were built with
        if let Some(bin) = crate::perls::pinned_bin_given(self.requires_perl.as_ref().map(|r| r.as_deref())) {
            path.push(bin.display().to_string());
        }
        // PERL5LIB too: perl runs PERL5OPT's -M after the command line's own -M switches, so
        // `bead exec perl -MPlack -e ...` needs the closure on @INC without it. The runtime
        // (Bead::Isolate, Carmel::Setup) comes first there: perl splits PERL5OPT on
        // whitespace, so a -I in it breaks every perl when BEAD_HOME has a space in it
        let mut lib = vec![self.runtime.display().to_string()];
        match &self.local {
            Some(l) => {
                lib.push(format!("{l}/lib/perl5"));
                if native {
                    lib.extend(self.inc.iter().cloned());
                }
            }
            None => lib.extend(self.inc.iter().cloned()),
        }
        // PERL5OPT also gets -I<runtime> when the path has no whitespace, so a program that
        // clears PERL5LIB but keeps PERL5OPT still loads the hook; with whitespace, PERL5LIB only
        let opt = |m: &str| {
            let rt = self.runtime.to_string_lossy();
            let mut v = vec![];
            if !rt.contains(char::is_whitespace) {
                v.push(format!("-I{rt}"));
            }
            v.push(m.to_string());
            join(" ", "PERL5OPT", v)
        };
        if let Some(hide) = &self.hide_inc {
            // the shell's PERL5LIB (a ~/perl5 local::lib, say) would let modules the cpanfile
            // doesn't declare load, as site_perl would: dropped unless BEAD_KEEP_PERL5LIB is set
            let keep = std::env::var_os("BEAD_KEEP_PERL5LIB").is_some_and(|v| !v.is_empty() && v != "0");
            let lib = if keep {
                join(":", "PERL5LIB", lib)
            } else {
                if let Some(old) = std::env::var_os("PERL5LIB").filter(|v| !v.is_empty()) {
                    crate::trace::mark(|| format!("exec: dropped the shell's PERL5LIB={} (BEAD_KEEP_PERL5LIB=1 keeps it)", old.to_string_lossy()));
                }
                lib.join(":")
            };
            return vec![
                ("PATH".into(), join(":", "PATH", path)),
                ("PERL5LIB".into(), lib),
                // -I, not -Mlib: lib.pm loads Config.pm, about 1ms per perl
                ("PERL5OPT".into(), opt("-MBead::Isolate")),
                ("BEAD_HIDE_INC".into(), hide.join(":")),
            ];
        }
        vec![
            ("PATH".into(), join(":", "PATH", path)),
            ("PERL5LIB".into(), join(":", "PERL5LIB", lib)),
            ("PERL5OPT".into(), opt("-MCarmel::Setup")),
            ("PERL_CARMEL_PATH".into(), self.base.clone()),
        ]
    }

    fn print_env(&self, export: bool) {
        let mut env = self.env();
        env.sort();
        if export {
            println!("export {}", env.iter().map(|(k, v)| format!("{k}=\"{v}\"")).collect::<Vec<_>>().join(" "));
        } else {
            for (k, v) in env {
                println!("{k}={v}");
            }
        }
    }

    fn command(&self, cmd: &[String]) -> Option<std::process::Command> {
        let cmd = if cmd.first().map(|s| s.as_str()) == Some("--") { &cmd[1..] } else { cmd };
        let (prog, rest) = cmd.split_first()?;
        // perl's exec/system with a single string goes through the shell if it has metachars
        let mut c = if rest.is_empty() && prog.contains(|c: char| c.is_whitespace() || "$&*(){}[]'\";\\|?<>~`\n".contains(c)) {
            let mut c = std::process::Command::new("/bin/sh");
            c.arg("-c").arg(prog);
            c
        } else {
            let mut c = std::process::Command::new(prog);
            if self.hide_inc.is_some() && is_perl(prog) {
                c.args(self.isolate_switches(rest));
            }
            c.args(rest);
            c
        };
        for (k, v) in self.env() {
            c.env(k, v);
        }
        Some(c)
    }

    /// Switches for a perl bead starts itself, put before the command's own (PER-145): perl
    /// runs PERL5OPT's -M after the command line's, so `perl -MFoo` would load Foo from
    /// site_perl before Bead::Isolate hid it. Under taint (-T or -t, on the command line or
    /// the script's #! line) perl ignores PERL5OPT and PERL5LIB, so the project's libs come
    /// as -I too, and a #! -T the command line lacks is added, as the kernel would.
    fn isolate_switches(&self, rest: &[String]) -> Vec<String> {
        let mut out = vec![format!("-I{}", self.runtime.display()), "-MBead::Isolate".into()];
        let line = PerlCmdline::parse(rest);
        let mut taint = line.taint.is_some();
        if !taint
            && !line.x
            && let Some(t) = line.script.and_then(|s| shebang_taint(Path::new(s)))
        {
            out.push(format!("-{t}"));
            taint = true;
        }
        if taint {
            let env = self.env();
            let lib = env.iter().find(|(k, _)| k == "PERL5LIB").map(|(_, v)| v.as_str()).unwrap_or("");
            let rt = self.runtime.to_string_lossy();
            out.extend(lib.split(':').filter(|d| !d.is_empty() && *d != rt).map(|d| format!("-I{d}")));
        }
        out
    }

    fn execute(&self, cmd: &[String]) -> Result<u8> {
        use std::os::unix::process::CommandExt;
        let Some(mut c) = self.command(cmd) else { return Ok(127) };
        let err = c.exec();
        eprintln!("Can't exec \"{}\": {}", cmd.iter().find(|s| s.as_str() != "--").cloned().unwrap_or_default(), err);
        Ok(127)
    }

    fn run(&self, cmd: &[String]) -> Result<u8> {
        let Some(mut c) = self.command(cmd) else { return Ok(0) };
        match c.status() {
            Ok(st) => Ok(st.code().map(|c| c as u8).unwrap_or(1)),
            Err(e) => {
                eprintln!("Can't exec: {e}");
                Ok(255)
            }
        }
    }
}

/// Whether a command is a perl: `perl`, `perl5`, `perl5.34.1`, by name or path.
fn is_perl(prog: &str) -> bool {
    let name = prog.rsplit('/').next().unwrap_or(prog);
    name.strip_prefix("perl").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// What a perl command line says about taint and the program, as perl reads its switches.
#[derive(Debug, Default, PartialEq)]
struct PerlCmdline<'a> {
    /// 'T' or 't', when a switch turns taint mode on
    taint: Option<char>,
    /// -x: the program's #! line is further down
    x: bool,
    /// the program file, when it isn't -e/-E code or stdin
    script: Option<&'a str>,
}

impl<'a> PerlCmdline<'a> {
    fn parse(args: &'a [String]) -> PerlCmdline<'a> {
        let mut line = PerlCmdline::default();
        let mut code = false;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--" => {
                    line.script = it.next().map(|s| s.as_str()).filter(|_| !code);
                    break;
                }
                "-" => break,
                s if s.starts_with('-') => match switch_cluster(&s[1..], &mut line) {
                    Cluster::Done => {}
                    Cluster::NextIsArg => {
                        it.next();
                    }
                    Cluster::NextIsCode => {
                        code = true;
                        it.next();
                    }
                    Cluster::Code => code = true,
                },
                s => {
                    line.script = (!code).then_some(s);
                    break;
                }
            }
        }
        line
    }
}

enum Cluster {
    Done,
    /// -I DIR: the next argument is the switch's
    NextIsArg,
    /// -e CODE
    NextIsCode,
    /// -eCODE
    Code,
}

/// One switch cluster (`wT`, `Mstrict`, `l0`), after its dash
fn switch_cluster(s: &str, line: &mut PerlCmdline) -> Cluster {
    for (i, c) in s.char_indices() {
        let rest = &s[i + c.len_utf8()..];
        match c {
            'T' | 't' => {
                line.taint.get_or_insert(c);
            }
            'e' | 'E' => return if rest.is_empty() { Cluster::NextIsCode } else { Cluster::Code },
            'I' => return if rest.is_empty() { Cluster::NextIsArg } else { Cluster::Done },
            'x' => {
                line.x = true;
                return Cluster::Done;
            }
            // the rest of the cluster is the switch's argument
            'M' | 'm' | 'd' | 'D' | 'i' | 'l' | '0' | 'C' | 'F' | 'V' => return Cluster::Done,
            _ => {}
        }
    }
    Cluster::Done
}

/// 'T' or 't' when the script's #! line names perl with a taint switch.
fn shebang_taint(path: &Path) -> Option<char> {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let first = text.strip_prefix("#!")?.lines().next()?;
    let mut words = first.split_whitespace().skip_while(|w| !w.contains("perl"));
    words.next()?;
    let mut line = PerlCmdline::default();
    for w in words {
        let Some(s) = w.strip_prefix('-') else { break };
        if s.is_empty() || s.starts_with('-') {
            break;
        }
        switch_cluster(s, &mut line);
    }
    line.taint
}

// ---- perl runtime (Carmel::Setup, Carmel::Runtime, Carmel::Preload) ------------------

/// Carmel's runtime, for `bead carmel exec` (Carmel::Setup reads .carmel/MySetup.pm)
const CARMEL_RUNTIME: &[(&str, &str)] = &[
    ("Carmel.pm", include_str!("runtime/Carmel.pm")),
    ("Carmel/Setup.pm", include_str!("runtime/Carmel/Setup.pm")),
    ("Carmel/Runtime.pm", include_str!("runtime/Carmel/Runtime.pm")),
    ("Carmel/Preload.pm", include_str!("runtime/Carmel/Preload.pm")),
];

/// bead's own, for native `bead exec`: in a directory of its own, so only it is on @INC
const BEAD_RUNTIME: &[(&str, &str)] = &[("Bead/Isolate.pm", include_str!("runtime/Bead/Isolate.pm"))];

/// Write a runtime's perl files once (per bead version and contents) and return the dir.
/// The runtime exec and run put first on PERL5LIB, which perl splits on ':', so a
/// BEAD_HOME with a colon in its path can't work there: refused, with what to do.
fn exec_runtime(name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
    let dir = runtime_lib(name, files)?;
    if dir.to_string_lossy().contains(':') {
        bail!(
            "bead's runtime directory {} has a ':' in its path, and perl's PERL5LIB can't hold it (':' separates its entries).\nSet BEAD_HOME to a directory without one.\n",
            dir.display()
        );
    }
    Ok(dir)
}

pub(crate) fn runtime_lib(name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
    // FNV-1a over the files, so changed contents get a new directory even within a version
    let hash = files.iter().flat_map(|(n, b)| n.bytes().chain(b.bytes())).fold(0xcbf29ce484222325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3));
    let dir = bead_home().join("runtime").join(format!("{}-{name}-{:08x}", env!("CARGO_PKG_VERSION"), hash as u32));
    if dir.join(".complete").exists() {
        return Ok(dir);
    }
    // one per call, not per process: parallel builds write the same runtime at once
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = dir.with_extension(format!("tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    for (name, body) in files {
        let p = tmp.join(name);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, body)?;
    }
    std::fs::write(tmp.join(".complete"), "")?;
    if dir.join(".complete").exists() {
        // another call finished first, and may be using it: keep that one
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(dir);
    }
    let _ = std::fs::remove_dir_all(&dir); // a leftover without .complete
    std::fs::create_dir_all(dir.parent().unwrap())?;
    if std::fs::rename(&tmp, &dir).is_err() {
        let _ = std::fs::remove_dir_all(&tmp); // someone else won the race
    }
    Ok(dir)
}

const HELP: &str = "Usage:
  # Run with a directory with cpanfile or cpanfile.snapshot
  carmel install

  # list all the modules to be loaded
  carmel list

  # list all the modules in a tree
  carmel tree

  # show a location where a module is installed
  carmel show Plack

  # update Plack to the latest
  carmel update Plack

  # update all the modules in the snapshot
  carmel update

  # pin modules to specific versions
  carmel update DBI@1.633 Plack@1.0000

  # show diffs for cpanfile.snapshot in a nice way
  carmel diff

  # Runs your perl script with modules from artifacts
  carmel exec perl ...

  # Requires all your modules in cpanfile in one shot
  carmel exec perl -e 'use Carmel::Preload;'

  # Roll out the currently selected modules into ./local
  carmel rollout

  # package modules tarballs and index into ./vendor/cache
  carmel package

  # use Carmel packages inside a script (without carmel exec)
  perl -e 'use Carmel::Setup; ...'

  # prints export PATH=... etc for shell scripting
  carmel export

  # find a module in a repository
  carmel find DBI

  # run the test suites of all resolved dependencies against the resolved set
  carmel test-deps [-j N] [Module ...]

  # find a module matching the version query
  carmel find Plack \">= 1.0000, < 1.1000\"
";

/// `bead debug find-build MODULE REQ`: the artifact repository path of the best matching artifact.
pub fn find_build(module: &str, req: &str) -> Option<PathBuf> {
    let app = App::new(false);
    let repo = app.repo();
    repo.find(module, req).map(|a| a.path.clone())
}


/// A snapshot dist with a newer release (`bead list --outdated`)
struct Outdated {
    dist: String,
    current: String,
    latest: String,
    /// the package `bead update` takes it by
    pkg: String,
    /// what keeps the latest release out
    blockers: Vec<String>,
    by_cpanfile: bool,
    by_cooldown: bool,
}

impl Outdated {
    /// whether `bead update` takes the latest release, or what keeps it out and how to take it
    fn hint(&self) -> String {
        let (pkg, new) = (&self.pkg, &self.latest);
        if self.blockers.is_empty() {
            return format!("`bead update {pkg}` takes it");
        }
        let mut takes = vec![];
        if self.by_cpanfile {
            takes.push(format!("`bead add '{pkg}>={new}'`"));
        }
        if self.by_cooldown {
            takes.push(format!("`bead update --cooldown-exempt {pkg} {pkg}`"));
        }
        let hint = if takes.is_empty() { String::new() } else { format!("; {} to take it", takes.join(" and ")) };
        format!("held back by {}{hint}", self.blockers.join(", "))
    }
}

/// After an update: a line for each affected dist whose newer release fixes some of its
/// advisories, or is affected too while a later fix is known, with what takes it; and how
/// many dists have no newer release, or only advisories no release fixes (`bead audit`
/// lists those, so they don't take a line each on every update)
fn still_affected(data: &crate::audit::Data, open: &[crate::audit::Hit], rows: &[Outdated]) -> (Vec<String>, usize) {
    let (mut lines, mut stuck) = (vec![], 0);
    for h in open {
        let Some(r) = rows.iter().find(|r| r.dist == h.dist).filter(|_| !h.advisories.iter().all(|a| a.unfixed())) else {
            stuck += 1;
            continue;
        };
        let left = data.affecting(&r.dist, &r.latest).iter().filter(|a| h.advisories.iter().any(|b| b.id == a.id)).count();
        let then = if left == h.advisories.len() {
            format!("{} is affected too", r.latest)
        } else {
            let what = if left == 0 { "them".to_string() } else { format!("{} of them", h.advisories.len() - left) };
            format!("{} fixes {what}: {}", r.latest, r.hint())
        };
        lines.push(format!("  {} {}: {}; {then}", h.dist, h.version, crate::audit::count(&h.advisories)));
    }
    (lines, stuck)
}

/// "! 2 dists have advisories with no fixed release yet (see `bead audit`)"
fn no_fix_line(n: usize) -> String {
    format!("! {n} {} advisories with no fixed release yet (see `bead audit`)", if n == 1 { "dist has" } else { "dists have" })
}

/// "4 advisories (1 critical, 1 high, 2 unrated) affect 1.0030; 1.0056 fixes them"
fn advisories_then(data: &crate::audit::Data, dist: &str, current: &str, now: &[&crate::audit::Advisory], latest: &str) -> String {
    let left = data.affecting(dist, latest).iter().filter(|a| now.iter().any(|b| b.id == a.id)).count();
    let then = if left == 0 {
        format!("{latest} fixes {}", if now.len() == 1 { "it" } else { "them" })
    } else if left == now.len() {
        format!("{latest} is affected too")
    } else {
        format!("{latest} fixes {} of them", now.len() - left)
    };
    format!("{} {} {current}; {then}", crate::audit::count(now), if now.len() == 1 { "affects" } else { "affect" })
}

/// bead diff (PER-115): the advisories each change fixes or brings in, by CVE (or CPANSA id
/// when there's none yet): "Plack 1.0030 -> 1.0057 fixes 4 advisories (...): CVE-...".
fn advisory_changes(data: &crate::audit::Data, changes: &[SnapshotChange]) -> Vec<String> {
    let names = |advs: &[&crate::audit::Advisory]| {
        let mut ids: Vec<String> = vec![];
        for a in advs {
            let id = a.cves.first().cloned().unwrap_or_else(|| a.id.clone());
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        const MAX: usize = 6;
        let more = if ids.len() > MAX { format!(", ... ({} more)", ids.len() - MAX) } else { String::new() };
        format!("{}{more}", ids.into_iter().take(MAX).collect::<Vec<_>>().join(", "))
    };
    let mut out = vec![];
    for c in changes {
        let old = c.old.as_ref().map(|o| data.affecting(&c.dist, &o.version)).unwrap_or_default();
        let new = c.new.as_ref().map(|n| data.affecting(&c.dist, &n.version)).unwrap_or_default();
        let fixed: Vec<&crate::audit::Advisory> = old.iter().copied().filter(|a| !new.iter().any(|b| b.id == a.id)).collect();
        let brought: Vec<&crate::audit::Advisory> = new.iter().copied().filter(|a| !old.iter().any(|b| b.id == a.id)).collect();
        let head = match (&c.old, &c.new) {
            (Some(o), Some(n)) => format!("{} {} -> {}", c.dist, o.version, n.version),
            (None, Some(n)) => format!("{} {} (added)", c.dist, n.version),
            (Some(o), None) => format!("{} {} (removed)", c.dist, o.version),
            (None, None) => continue,
        };
        if !fixed.is_empty() {
            let verb = if c.new.is_some() { "fixes" } else { "takes away" };
            out.push(format!("{head} {verb} {}: {}", crate::audit::count(&fixed), names(&fixed)));
        }
        if !brought.is_empty() {
            let verb = if c.old.is_some() { "brings in" } else { "comes with" };
            out.push(format!("{head} {verb} {}: {}", crate::audit::count(&brought), names(&brought)));
        }
    }
    out
}

/// A cpanfile as `bead add`/`remove` edit it: its bytes, and their text. A cpanfile is Perl
/// source, so it needn't be UTF-8; one that isn't is read as Latin-1, which gives every byte
/// back unchanged (PER-116: reading it as "no cpanfile" replaced it).
struct CpanfileText {
    bytes: Vec<u8>,
    text: String,
    latin1: bool,
}

impl CpanfileText {
    fn encode(&self, text: &str) -> Option<Vec<u8>> {
        if !self.latin1 {
            return Some(text.as_bytes().to_vec());
        }
        text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
    }
}

fn read_cpanfile(path: &Path) -> Result<Option<CpanfileText>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => bail!("Can't read {}: {e}\n", path.display()),
    };
    Ok(Some(match String::from_utf8(bytes.clone()) {
        Ok(text) => CpanfileText { bytes, text, latin1: false },
        Err(_) => CpanfileText { text: bytes.iter().map(|&b| char::from(b)).collect(), bytes, latin1: true },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_releases() {
        assert!(is_dev_release("Time-Local-1.33-TRIAL"));
        assert!(is_dev_release("Foo-Bar-1.23_01"));
        assert!(!is_dev_release("Time-Local-1.35"));
        assert!(!is_dev_release("Foo_Bar-1.0"));
        assert!(is_exact("== 1.33"));
        assert!(is_exact("==1.33"));
        assert!(!is_exact(">= 1.33"));
        assert!(!is_exact("== 1.33, != 2"));
    }

    #[test]
    fn rollout_target() {
        let tmp = std::env::temp_dir().join(format!("bead-rollout-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let w = |p: &str, s: &str| {
            let p = tmp.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        assert!(check_rollout_target(&tmp).is_ok(), "missing");
        std::fs::create_dir_all(tmp.join("lib/perl5")).unwrap();
        assert!(check_rollout_target(&tmp).is_ok(), "empty directories");
        // a cpanm -L or Carton lib, made somewhere else and moved here
        w("lib/perl5/Foo.pm", "");
        w("lib/perl5/darwin/auto/Foo/.packlist", "/old/local/bin/foo\n/old/local/man/man3/Foo.3pm type=file\n");
        w("bin/foo", "");
        w("man/man3/Foo.3pm", "");
        w(".DS_Store", "");
        assert!(check_rollout_target(&tmp).is_ok(), "{:?}", check_rollout_target(&tmp));
        w("bin/mine", "");
        let e = check_rollout_target(&tmp).unwrap_err().to_string();
        assert!(e.contains("bin/mine") && !e.contains("bin/foo"), "{e}");
        std::fs::remove_file(tmp.join("bin/mine")).unwrap();
        w("lib/Project.pm", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("lib/Project.pm"));
        w(".bead-rollout", "");
        assert!(check_rollout_target(&tmp).is_ok(), "made by a rollout");
        std::fs::remove_file(tmp.join(".bead-rollout")).unwrap();
        w("README", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("README"));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn perl_commands() {
        for p in ["perl", "/usr/bin/perl", "perl5", "perl5.34.1", "/opt/perl/bin/perl5.40"] {
            assert!(is_perl(p), "{p}");
        }
        for p in ["perldoc", "perlbrew", "prove", "/usr/bin/perl-x", "sh"] {
            assert!(!is_perl(p), "{p}");
        }
    }

    #[test]
    fn perl_cmdlines() {
        let parse = |a: &[&str]| {
            let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            let l = PerlCmdline::parse(&v);
            (l.taint, l.x, l.script.map(String::from))
        };
        assert_eq!(parse(&["-MFoo", "-e", "1"]), (None, false, None));
        assert_eq!(parse(&["-wT", "app.pl", "-T"]), (Some('T'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-t", "-Ilib", "app.pl"]), (Some('t'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-I", "-T", "app.pl"]), (None, false, Some("app.pl".into())), "-I's dir");
        assert_eq!(parse(&["-Mstrict", "-d", "app.pl"]), (None, false, Some("app.pl".into())), "-Mstrict isn't -t");
        assert_eq!(parse(&["-eprint 1", "x.pl"]), (None, false, None), "after -e, arguments");
        assert_eq!(parse(&["-x", "--", "app"]), (None, true, Some("app".into())));
        assert_eq!(parse(&["-", "app.pl"]), (None, false, None), "stdin");
    }

    #[test]
    fn shebang_taints() {
        let dir = std::env::temp_dir().join(format!("bead-shebang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let check = |text: &str| {
            let f = dir.join("s");
            std::fs::write(&f, text).unwrap();
            shebang_taint(&f)
        };
        assert_eq!(check("#!/usr/bin/perl -wT\n1;\n"), Some('T'));
        assert_eq!(check("#!/usr/bin/env perl -t\n"), Some('t'));
        assert_eq!(check("#!/usr/bin/perl -Mstrict\n"), None);
        assert_eq!(check("#!/usr/bin/perl\n# -T\n"), None);
        assert_eq!(check("#!/bin/sh -T\n"), None);
        assert_eq!(check("print 1;\n"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn outdated_hints() {
        let row = |cpanfile: bool, cooldown: bool| Outdated {
            dist: "Plack".into(),
            current: "1.0030".into(),
            latest: "1.0057".into(),
            pkg: "Plack".into(),
            blockers: [cpanfile.then(|| "the cpanfile's Plack < 1.0050".to_string()), cooldown.then(|| "the cooldown (2d old; cooldown 7d)".to_string())].into_iter().flatten().collect(),
            by_cpanfile: cpanfile,
            by_cooldown: cooldown,
        };
        assert_eq!(row(false, false).hint(), "`bead update Plack` takes it");
        assert_eq!(row(false, true).hint(), "held back by the cooldown (2d old; cooldown 7d); `bead update --cooldown-exempt Plack Plack` to take it");
        assert_eq!(
            row(true, true).hint(),
            "held back by the cpanfile's Plack < 1.0050, the cooldown (2d old; cooldown 7d); `bead add 'Plack>=1.0057'` and `bead update --cooldown-exempt Plack Plack` to take it"
        );
        let adv = |id: &str, affected: &str, severity: Option<&str>| crate::audit::Advisory {
            id: id.into(),
            dist: "Plack".into(),
            cves: vec![],
            severity: severity.map(String::from),
            description: String::new(),
            reported: None,
            affected: vec![affected.into()],
            fixed: vec![],
            references: vec![],
            source: "release",
        };
        let data = crate::audit::Data {
            advisories: [("Plack".to_string(), vec![adv("A", "<1.0034", None), adv("B", "<=1.0053", Some("critical")), adv("C", ">0", Some("high"))])].into_iter().collect(),
            release_date: None,
            live_newest: None,
            missing: vec![],
        };
        let now = data.affecting("Plack", "1.0030");
        assert_eq!(advisories_then(&data, "Plack", "1.0030", &now, "1.0057"), "3 advisories (1 critical, 1 high, 1 unrated) affect 1.0030; 1.0057 fixes 2 of them");
        let now = data.affecting("Plack", "1.0055");
        assert_eq!(advisories_then(&data, "Plack", "1.0055", &now, "1.0057"), "1 advisory (1 high) affects 1.0055; 1.0057 is affected too");

        // after an update: a line for a dist whose newer release fixes some, or is affected
        // too while a fix is known; one line for the rest
        let mut data = data;
        data.advisories.insert("Baz".into(), vec![adv("D", "<2.0", None)]);
        data.advisories.insert("Bar".into(), vec![adv("E", "<2.0", None)]);
        let hit = |dist: &str, version: &str| crate::audit::Hit { dist: dist.into(), version: version.into(), pathname: String::new(), advisories: data.affecting(dist, version) };
        let baz = Outdated { dist: "Baz".into(), current: "1.0".into(), latest: "1.5".into(), pkg: "Baz".into(), blockers: vec![], by_cpanfile: false, by_cooldown: false };
        let rows = [row(false, false), baz];
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0030"), hit("Baz", "1.0"), hit("Bar", "1.0")], &rows);
        assert_eq!(
            lines,
            ["  Plack 1.0030: 3 advisories (1 critical, 1 high, 1 unrated); 1.0057 fixes 2 of them: `bead update Plack` takes it", "  Baz 1.0: 1 advisory (1 unrated); 1.5 is affected too"]
        );
        assert_eq!(stuck, 1, "Bar has no newer release");
        let (lines, stuck) = still_affected(&data, &[hit("Plack", "1.0055"), hit("Bar", "1.0")], &rows);
        assert!(lines.is_empty(), "C has no fixed release, Bar no newer one: {lines:?}");
        assert_eq!(stuck, 2);
        assert_eq!(no_fix_line(1), "! 1 dist has advisories with no fixed release yet (see `bead audit`)");
        assert_eq!(no_fix_line(2), "! 2 dists have advisories with no fixed release yet (see `bead audit`)");
    }

    #[test]
    fn integrity_lines() {
        let h = "a".repeat(64);
        let ok = parse_integrity(&format!("{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n\n{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(ok.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        assert!(parse_integrity("not a hash line\n").unwrap_err().contains("line 1"));
        assert!(parse_integrity(&format!("{}  X/Foo-1.tar.gz\n", "z".repeat(64))).is_err());
        let two = format!("{h}  X/Foo-1.tar.gz\n{}  X/Foo-1.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&two).unwrap_err().contains("listed twice"));
    }

    #[test]
    fn changelog_newest_first() {
        let old = "Revision history for Foo\n\n0.30  2017-01-01\n  - old thing\n";
        let new = "Revision history for Foo\n\n0.32  2024-08-16\n  - newest\n\n0.31  2021-11-23\n  - newer\n\n0.30  2017-01-01\n  - old thing\n";
        assert_eq!(changelog_added(old, new, "0.30", "0.32"), vec!["0.32  2024-08-16", "  - newest", "", "0.31  2021-11-23", "  - newer"]);
        // markdown headings, v-prefixed versions
        let md = "# Changes\n\n## [v2.0] - 2024\n- big\n\n## [v1.9] - 2023\n- small\n";
        assert_eq!(changelog_added("", md, "1.9", "2.0"), vec!["## [v2.0] - 2024", "- big"]);
    }

    #[test]
    fn changelog_newest_last() {
        let old = "1.0 first\n  - a\n";
        let new = "1.0 first\n  - a\n1.1 second\n  - b\n";
        assert_eq!(changelog_added(old, new, "1.0", "1.1"), vec!["1.1 second", "  - b"]);
    }

    #[test]
    fn changelog_without_versions() {
        // no line starts an entry: the text that's new, up to where the old text goes on
        let old = "Changes\n\n* fixed x\n* fixed y\n* fixed z\n";
        let new = "Changes\n\n* added w\n\n* fixed x\n* fixed y\n* fixed z\n";
        assert_eq!(changelog_added(old, new, "1.0", "1.1"), vec!["* added w"]);
    }
}

/// The project resolver's rules, on a made-up artifact repository: how requirements merge,
/// what a snapshot or cpanfile pin picks, when core satisfies a requirement, conflicts and
/// what's missing. The carmel suite's resolver.t, conflict.t, subdep_clobbers_root.t,
/// submodule_dep.t and core*.t check the same through the CLI.
#[cfg(test)]
mod resolver_tests {
    use super::*;

    /// An artifact repository in a temp dir, and what the resolver needs besides
    struct Fixture {
        dir: PathBuf,
        perl: Perl,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let dir = std::env::temp_dir().join(format!("bead-resolver-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let perl = Perl { path: "/usr/bin/perl".into(), version: "5.036000".into(), archname: "test-arch".into(), config: HashMap::new(), inc: vec![] };
            Fixture { dir, perl }
        }

        /// `Dist-Version` providing `provides` (package, version; "" for undef), with runtime
        /// and build requires
        fn artifact(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)]) {
            let d = self.dir.join("AUTHOR").join(distvname);
            std::fs::create_dir_all(d.join("blib/meta")).unwrap();
            let (name, _) = distvname.rsplit_once('-').unwrap();
            let provides: serde_json::Map<String, serde_json::Value> = provides
                .iter()
                .map(|(p, v)| (p.to_string(), if v.is_empty() { serde_json::json!({}) } else { serde_json::json!({ "version": v }) }))
                .collect();
            let install = serde_json::json!({ "name": name.replace('-', "::"), "pathname": format!("A/AU/AUTHOR/{distvname}.tar.gz"), "provides": provides });
            std::fs::write(d.join("blib/meta/install.json"), install.to_string()).unwrap();
            let reqs = |r: &[(&str, &str)]| -> serde_json::Value { r.iter().map(|(m, v)| (m.to_string(), serde_json::Value::String(v.to_string()))).collect::<serde_json::Map<_, _>>().into() };
            let meta = serde_json::json!({
                "name": name, "version": distvname.rsplit_once('-').unwrap().1, "dynamic_config": 0,
                "meta-spec": { "version": 2 },
                "prereqs": { "runtime": { "requires": reqs(runtime) }, "build": { "requires": reqs(build) } },
            });
            std::fs::write(d.join("blib/meta/MYMETA.json"), meta.to_string()).unwrap();
        }

        fn repo(&self) -> Repository {
            Repository::load(&self.dir)
        }
    }

    fn resolver<'a>(f: &'a Fixture, repo: &'a Repository, snapshot: Option<&'a Snapshot>, core: &'a HashMap<String, String>) -> Resolver<'a> {
        Resolver {
            repo,
            snapshot,
            core,
            perl: &f.perl,
            prefs: crate::distroprefs::for_project(None),
            latest: None,
            latest_index: OnceLock::new(),
            pins: HashMap::new(),
            build_opts: vec![],
            why: Default::default(),
            frozen: false,
            allowed: None,
            chosen: None,
            constraints: vec![],
            perl_ceiling: None,
            graph: Default::default(),
        }
    }

    fn reqs(r: &[(&str, &str)]) -> Requirements {
        let mut out = Requirements::default();
        for (m, v) in r {
            out.add(m, v);
        }
        out
    }

    /// (dists found, in walk order; missing module => want)
    type Walk = (Vec<String>, Vec<(String, String)>);

    fn run(r: &Resolver, root: &[(&str, &str)]) -> Result<Walk> {
        let mut root = reqs(root);
        let (mut found, mut missing) = (vec![], vec![]);
        r.resolve(&mut root, &mut |a, _| found.push(a.distname()), &mut |m, v, _| missing.push((m.to_string(), v.to_string())))?;
        Ok((found, missing))
    }

    fn snapshot(dists: &[(&str, &[(&str, &str)])]) -> Snapshot {
        let mut text = String::from("# carton snapshot format: version 1.0\nDISTRIBUTIONS\n");
        for (name, provides) in dists {
            text.push_str(&format!("  {name}\n    pathname: A/AU/AUTHOR/{name}.tar.gz\n    provides:\n"));
            for (p, v) in *provides {
                text.push_str(&format!("      {p} {}\n", if v.is_empty() { "undef" } else { v }));
            }
            text.push_str("    requirements:\n      perl 5.008\n");
        }
        crate::snapshot::parse(&text).unwrap()
    }

    #[test]
    fn highest_artifact_that_satisfies() {
        let f = Fixture::new("highest");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "0")]).unwrap().0, vec!["Foo-2.0"]);
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "< 2")]).unwrap().0, vec!["Foo-1.0"]);
        // nothing fits: missing, with what was wanted
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "3.0")]).unwrap(), (vec![], vec![("Foo".into(), "3.0".into())]));
    }

    /// resolver.t: a range no build in the artifact repository meets is missing with the
    /// range as asked (`Can't find an artifact for Try::Tiny => < 0.22`), whatever newer
    /// build is there; once the older one is built both stay, and each requirement picks its own
    #[test]
    fn missing_keeps_the_range() {
        let f = Fixture::new("range");
        f.artifact("Tiny-0.31", &[("Tiny", "0.31")], &[], &[]);
        let core = HashMap::new();
        let repo = f.repo();
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "< 0.22")]).unwrap(), (vec![], vec![("Tiny".into(), "< 0.22".into())]));
        f.artifact("Tiny-0.21", &[("Tiny", "0.21")], &[], &[]);
        let repo = f.repo();
        assert_eq!(repo.list("Tiny").len(), 2);
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "< 0.22")]).unwrap().0, vec!["Tiny-0.21"]);
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "0.22")]).unwrap().0, vec!["Tiny-0.31"]);
    }

    /// core.t with a clean artifact repository: a snapshot pin newer than core that isn't
    /// built is missing at the pinned version, for the engine to build; an older or equal pin
    /// is core's, with nothing to build
    #[test]
    fn core_rule_without_builds() {
        let f = Fixture::new("core-clean");
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let newer = snapshot(&[("Tiny-0.078", &[("Tiny", "0.078")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&newer), &core), &[("App", "0")]).unwrap(), (vec!["App-1.0".into()], vec![("Tiny".into(), "0.078".into())]));
        for pin in ["Tiny-0.056", "Tiny-0.076"] {
            let v = pin.rsplit_once('-').unwrap().1;
            let snap = snapshot(&[(pin, &[("Tiny", v)])]);
            assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap(), (vec!["App-1.0".into()], vec![]));
        }
    }

    /// subdep_clobbers_root.t: a dependency's requirement merges into the cpanfile's, and
    /// the module the cpanfile asks for later in the walk is picked by both
    #[test]
    fn sub_dependency_merges_into_root() {
        let f = Fixture::new("merge");
        f.artifact("Cookie-1.0", &[("Cookie", "1.0")], &[("Uri", "1.5")], &[]);
        f.artifact("Uri-1.0", &[("Uri", "1.0")], &[], &[]);
        f.artifact("Uri-1.6", &[("Uri", "1.6")], &[], &[]);
        f.artifact("Uri-2.0", &[("Uri", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let (found, missing) = run(&r, &[("Cookie", "0"), ("Uri", "< 2")]).unwrap();
        assert_eq!(found, vec!["Cookie-1.0", "Uri-1.6"]);
        assert!(missing.is_empty());
        // the edges: the cpanfile's two, and Cookie's to the same Uri build
        let g = r.graph.borrow();
        assert_eq!(g.roots.iter().map(|e| (e.module.as_str(), g.nodes[e.to.unwrap()].0.file_name().unwrap().to_str().unwrap())).collect::<Vec<_>>(), vec![("Cookie", "Cookie-1.0"), ("Uri", "Uri-1.6")]);
        assert_eq!(g.edges[0].len(), 1);
        assert_eq!(g.edges[0][0].to, g.roots[1].to);
    }

    /// conflict.t: a dependency's requirement that rules out the cpanfile's
    #[test]
    fn conflict_names_the_requirer() {
        let f = Fixture::new("conflict");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[("Digest", "5.45")], &[]);
        f.artifact("Digest-4.0", &[("Digest", "4.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let e = run(&r, &[("Path", "0"), ("Digest", "< 5")]).unwrap_err().to_string();
        assert!(e.starts_with("Found conflicting requirement for Digest: '< 5' <=> '5.45' (Path-1.0)"), "{e}");
        // build requires count as much as runtime ones
        let f = Fixture::new("conflict-build");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[], &[("Digest", "5.45")]);
        let repo = f.repo();
        let r = resolver(&f, &repo, None, &core);
        assert!(run(&r, &[("Path", "0"), ("Digest", "< 5")]).is_err());
    }

    /// A constraint narrows a module without asking for it, and one that rules out the
    /// cpanfile's requirement is a conflict that says why
    #[test]
    fn constraints_narrow() {
        let f = Fixture::new("constraint");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        assert_eq!(run(&r, &[("Foo", "0")]).unwrap().0, vec!["Foo-1.0"]);
        // not asked for: not walked
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        assert_eq!(run(&r, &[]).unwrap().0, Vec::<String>::new());
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        let e = run(&r, &[("Foo", "2.0")]).unwrap_err().to_string();
        assert!(e.contains("no version of Foo satisfies every requirement") && e.contains("the test"), "{e}");
    }

    /// core.t, core_same.t: core satisfies a requirement it meets, unless the snapshot pins
    /// a newer release than core has
    #[test]
    fn core_rule() {
        let f = Fixture::new("core");
        f.artifact("Tiny-0.056", &[("Tiny", "0.056")], &[], &[]);
        f.artifact("Tiny-0.078", &[("Tiny", "0.078")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let found = |snap: Option<&Snapshot>, root: &[(&str, &str)]| run(&resolver(&f, &repo, snap, &core), root).unwrap().0;
        // core meets it: no artifact
        assert_eq!(found(None, &[("App", "0")]), vec!["App-1.0"]);
        // core is too old for it
        assert_eq!(found(None, &[("App", "0"), ("Tiny", "0.077")]), vec!["App-1.0", "Tiny-0.078"]);
        // the snapshot pins a newer one than core: the pin
        let newer = snapshot(&[("Tiny-0.078", &[("Tiny", "0.078")])]);
        assert_eq!(found(Some(&newer), &[("App", "0")]), vec!["App-1.0", "Tiny-0.078"]);
        // an older one, or the same version: core
        let older = snapshot(&[("Tiny-0.056", &[("Tiny", "0.056")])]);
        assert_eq!(found(Some(&older), &[("App", "0")]), vec!["App-1.0"]);
        let same = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        assert_eq!(found(Some(&same), &[("App", "0")]), vec!["App-1.0"]);
        // core can still be pinned to an exact version
        assert_eq!(found(None, &[("Tiny", "== 0.056")]), vec!["Tiny-0.056"]);
        // a core module with no version counts as 0
        let core0: HashMap<String, String> = [("Tiny".to_string(), String::new())].into();
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("App", "0")]).unwrap().0, vec!["App-1.0"]);
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("Tiny", "0.01")]).unwrap().0, vec!["Tiny-0.078"]);
    }

    /// The one core rule (PER-35): a deprecated core module counts as missing, as the engine
    /// counts it, so the project provides it and the snapshot pins it
    #[test]
    fn deprecated_core_is_missing() {
        let f = Fixture::new("deprecated");
        f.artifact("Tiny-0.076", &[("Tiny", "0.076")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0"), ("Other", "0")], &[]);
        let repo = f.repo();
        let mut list = crate::perl::CoreList { known: true, perl_version: "5.012005".into(), ..Default::default() };
        list.versions.insert("Tiny".into(), Some("0.076".into()));
        list.versions.insert("Other".into(), None);
        list.deprecated.insert("Tiny".into());
        let core = list.satisfying();
        assert_eq!(core, [("Other".to_string(), String::new())].into());
        let (found, _) = run(&resolver(&f, &repo, None, &core), &[("App", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Tiny-0.076"]);
        // and the snapshot's pin of it at core's version stands
        let pinned = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        let (found, _) = run(&resolver(&f, &repo, Some(&pinned), &core), &[("App", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Tiny-0.076"]);
    }

    /// A dist walked later tightens the requirement on a module already picked: the walk
    /// starts again with it, so one release of the dist is picked, the one that satisfies
    /// both (not the snapshot's 1.0 for App and 2.0 for Strict, with 1.0 first on @INC)
    #[test]
    fn later_requirement_replaces_a_pick() {
        let f = Fixture::new("fixpoint");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Tiny-1.0", &[("Tiny", "1.0")]), ("App-1.0", &[("App", "1.0")])]);
        let r = resolver(&f, &repo, Some(&snap), &core);
        assert_eq!(run(&r, &[("App", "0"), ("Strict", "0")]).unwrap().0, vec!["App-1.0", "Tiny-2.0", "Strict-1.0"]);
        // the graph is the last walk's: App's edge goes to Tiny-2.0 too
        let g = r.graph.borrow();
        assert_eq!(g.nodes.len(), 3);
        let tiny = g.index[&repo.list("Tiny").into_iter().find(|a| a.distname() == "Tiny-2.0").unwrap().path];
        assert!(g.edges.iter().flatten().filter(|e| e.module == "Tiny").all(|e| e.to == Some(tiny)));
        drop(g);
        // nothing ruled out: one walk, the snapshot's pick stands
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap().0, vec!["App-1.0", "Tiny-1.0"]);
        // the pick that's ruled out isn't in the artifact repository's builds that fit: missing
        // at the merged requirement, for the engine to build
        let f2 = Fixture::new("fixpoint-missing");
        f2.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f2.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f2.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo2 = f2.repo();
        let (found, missing) = run(&resolver(&f2, &repo2, Some(&snap), &core), &[("App", "0"), ("Strict", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Strict-1.0"]);
        assert_eq!(missing, vec![("Tiny".to_string(), "2.0".to_string()); 2], "for App and for Strict");
    }

    /// No release satisfies everyone: the cpanfile pins a dist, and another dist needs a newer
    /// one. An error naming the module, who requires it and how, not a second release.
    #[test]
    fn pinned_pick_that_fails_a_later_requirement() {
        let f = Fixture::new("fixpoint-pin");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        r.pins.insert("Tiny".into(), Pin::dist("AUTHOR/Tiny-1.0.tar.gz"));
        let err = run(&r, &[("App", "0"), ("Strict", "0")]).unwrap_err().to_string();
        assert!(err.contains("no version of Tiny satisfies every requirement on it"), "{err}");
        assert!(err.contains(">= 2.0  required by Strict-1.0"), "{err}");
        assert!(err.contains("but the cpanfile pins it to Tiny-1.0, which has Tiny 1.0"), "{err}");
        assert_eq!(err.matches("required by Strict-1.0").count(), 1, "{err}");
    }

    /// A dist picked for something else carries an old copy of a package the walk takes from
    /// another dist, or leaves to core: that copy isn't the pick's to meet, in the resolver
    /// or in the snapshot check
    #[test]
    fn stale_bundled_copy_is_not_the_provider() {
        let f = Fixture::new("bundled");
        f.artifact("Bundle-1.0", &[("Bundle", "1.0"), ("Tiny", "0.5")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let none = HashMap::new();
        let found = run(&resolver(&f, &repo, None, &none), &[("Bundle", "0"), ("Strict", "0")]).unwrap().0;
        assert_eq!(found, vec!["Bundle-1.0", "Strict-1.0", "Tiny-2.0"]);
        let core: HashMap<String, String> = [("Tiny".to_string(), "3.0".to_string())].into();
        let found = run(&resolver(&f, &repo, None, &core), &[("Bundle", "0"), ("Strict", "0")]).unwrap().0;
        assert_eq!(found, vec!["Bundle-1.0", "Strict-1.0"], "Tiny left to core");
        let get = |d: &str| repo.list(d.split('-').next().unwrap()).into_iter().find(|a| a.distname() == d).unwrap();
        assert!(check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0"), get("Tiny-2.0")], &none).is_ok());
        assert!(check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0")], &core).is_ok());
        let err = check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0")], &none).unwrap_err().to_string();
        assert!(err.contains("Bundle-1.0 has Tiny 0.5"), "{err}");
    }

    /// The snapshot check: one release per dist, each meeting the others' requirements
    #[test]
    fn snapshot_invariant() {
        let f = Fixture::new("invariant");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let get = |d: &str| repo.list(if d.starts_with("Tiny") { "Tiny" } else { "Strict" }).into_iter().find(|a| a.distname() == d).unwrap();
        let none = HashMap::new();
        assert!(check_one_release_each(&[get("Strict-1.0"), get("Tiny-2.0")], &none).is_ok());
        let err = check_one_release_each(&[get("Tiny-1.0"), get("Strict-1.0"), get("Tiny-2.0")], &none).unwrap_err().to_string();
        assert!(err.contains("two releases of Tiny, Tiny-1.0 and Tiny-2.0"), "{err}");
        let err = check_one_release_each(&[get("Tiny-1.0"), get("Strict-1.0")], &none).unwrap_err().to_string();
        assert!(err.contains("Tiny-1.0 has Tiny 1.0, which doesn't satisfy"), "{err}");
        assert!(err.contains(">= 2.0  required by Strict-1.0"), "{err}");
    }

    /// The snapshot's dist wins over a newer build that also satisfies the requirement; one
    /// the merged requirements rule out doesn't count
    #[test]
    fn snapshot_pin() {
        let f = Fixture::new("snapshot");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Foo-1.0", &[("Foo", "1.0")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0")]).unwrap().0, vec!["Foo-1.0"]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "1.5")]).unwrap().0, vec!["Foo-2.0"]);
        // the snapshot's build isn't in the artifact repository: missing at the pinned version
        let snap = snapshot(&[("Foo-1.5", &[("Foo", "1.5")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0")]).unwrap(), (vec![], vec![("Foo".into(), "1.5".into())]));
    }

    /// --frozen: a requirement the snapshot doesn't pin is an error, not a pick
    #[test]
    fn frozen_needs_the_snapshot() {
        let f = Fixture::new("frozen");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[("Bar", "0")], &[]);
        f.artifact("Bar-1.0", &[("Bar", "1.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Foo-1.0", &[("Foo", "1.0")])]);
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.frozen = true;
        let e = run(&r, &[("Foo", "0")]).unwrap_err().to_string();
        assert!(e.starts_with("Bar (required by Foo-1.0) isn't in cpanfile.snapshot"), "{e}");
    }

    /// A cpanfile `dist` pin picks that build over a newer one, and another package of the
    /// pinned dist comes from the same build (PER-122)
    #[test]
    fn cpanfile_pin() {
        let f = Fixture::new("pin");
        f.artifact("Sax-1.0", &[("Sax", "1.0"), ("Sax::Locator", "")], &[], &[]);
        f.artifact("Sax-2.0", &[("Sax", "2.0"), ("Sax::Locator", "")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Sax::Locator", "0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("App", "0")]).unwrap().0, vec!["App-1.0", "Sax-2.0"]);
        r = resolver(&f, &repo, None, &core);
        r.pins = [("Sax".to_string(), Pin::Dist("Sax-1.0".into(), None))].into();
        assert_eq!(run(&r, &[("App", "0"), ("Sax", "0")]).unwrap().0, vec!["App-1.0", "Sax-1.0"]);
    }

    /// A `dist` pin naming the author keeps it; the snapshot's pathname is compared in full,
    /// whether written short or not (PER-147)
    #[test]
    fn dist_pin_keeps_the_author() {
        assert!(matches!(Pin::dist("BETA/Foo-1.0.tar.gz"), Pin::Dist(d, Some(p)) if d == "Foo-1.0" && p == "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(matches!(Pin::dist("Foo-1.0.tar.gz"), Pin::Dist(d, None) if d == "Foo-1.0"));
        assert!(same_pause_path("BETA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(!same_pause_path("A/AS/ASTRA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
    }

    /// What goes on @INC: the runtime edges' closure, without build-only dependencies; a
    /// requirement left to core still reaches the project's build of that module
    #[test]
    fn runtime_closure_from_the_graph() {
        let f = Fixture::new("closure");
        f.artifact("App-1.0", &[("App", "1.0")], &[("Lib", "0"), ("Tiny", "0")], &[("Zbuilder", "0")]);
        f.artifact("Lib-1.0", &[("Lib", "1.0")], &[], &[]);
        f.artifact("Zbuilder-1.0", &[("Zbuilder", "1.0")], &[("Helper", "0"), ("Tiny", "0.077")], &[]);
        f.artifact("Helper-1.0", &[("Helper", "1.0")], &[], &[]);
        f.artifact("Tiny-0.078", &[("Tiny", "0.078")], &[], &[]);
        f.artifact("Dev-1.0", &[("Dev", "1.0")], &[], &[]);
        let repo = std::rc::Rc::new(f.repo());
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let r = resolver(&f, &repo, None, &core);
        let (found, _) = run(&r, &[("App", "0"), ("Dev", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Lib-1.0", "Zbuilder-1.0", "Helper-1.0", "Tiny-0.078", "Dev-1.0"]);
        let g = ResolvedGraph { repo: repo.clone(), rec: r.graph.into_inner() };
        // App's own requirement on Tiny was left to core when the walk reached it
        assert!(g.rec.edges[0].iter().any(|e| e.module == "Tiny" && e.to.is_none() && e.phases == crate::store::phase::RUNTIME));
        let names = |paths: Vec<PathBuf>| paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(g.runtime_closure(|m| m == "App")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|m| m != "Dev")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|_| true)), vec!["App-1.0", "Lib-1.0", "Tiny-0.078", "Dev-1.0"]);
    }

    /// submodule_dep.t: a package with an undef version comes from the build the other
    /// requirements chose for its dist, every time
    #[test]
    fn undef_submodule_follows_its_dist() {
        let f = Fixture::new("undef");
        f.artifact("Bump-0.01", &[("Bump", "0.01"), ("Bump::Undef", "")], &[], &[]);
        f.artifact("Bump-0.02", &[("Bump", "0.02"), ("Bump::Undef", "")], &[], &[]);
        f.artifact("Dep-1.0", &[("Dep", "1.0")], &[("Bump::Undef", "0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        for _ in 0..3 {
            assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Bump", "== 0.01"), ("Dep", "0")]).unwrap().0, vec!["Bump-0.01", "Dep-1.0"]);
        }
    }
}
