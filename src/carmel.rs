//! `bead carmel`: a port of Carmel (CPAN Artifact Repository Manager).
//!
//! Distributions are built into the artifact repository and never installed; a project's
//! cpanfile + cpanfile.snapshot select artifacts, `.carmel/MySetup.pm` records them, and
//! `exec` puts their blib directories into @INC (via Carmel::Setup) at runtime.

use crate::cpanfile::CpanFile;
use crate::http::Http;
use crate::perl::Perl;
use crate::requirements::{Requirement, Requirements};
use crate::resolve::{check_one_release_each, same_pause_path, show_req, split_distvname, too_new_for_perl, Constraint, GraphRec, Pin, ResolvedGraph, Resolver};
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
mod diff;
mod exec;
mod integrity;
mod outdated;
mod test_deps;

use diff::*;
use exec::*;
use integrity::*;
use outdated::*;
pub(crate) use exec::{other_perl, other_perl_given, runtime_lib};

const DEFAULT_MIRROR: &str = "https://cpan.metacpan.org/";

/// Help for the main CLI's commands, shared by `bead help CMD` and `bead CMD --help`.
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
  --pure-perl                Build pure-Perl only, without compiled XS where a dist can
                             (kept until a plain bead install; see bead install --help)
  --no-pure-perl             Build compiled XS as usual, whatever bead.toml says
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  -i, --index URL            Ask this package index before the default, and save it to
                             bead.toml as an [[index]] (repeatable)
  --default-index URL        Use this package index in place of public CPAN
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
  --pure-perl                Build pure-Perl only, without compiled XS where a dist can
                             (kept until a plain bead install; see bead install --help)
  --no-pure-perl             Build compiled XS as usual, whatever bead.toml says
  --cooldown TIME            Skip releases younger than TIME (up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN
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
  --pure-perl                Build pure-Perl only, without compiled XS where a dist can
                             (kept until a plain bead install; see bead install --help)
  --no-pure-perl             Build compiled XS as usual, whatever bead.toml says
  --cooldown TIME            Skip releases younger than TIME (for example 12h, up to 7d)
  --cooldown-exempt Foo,Bar  Allow newer releases of these modules or dists
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN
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
  -i, --index URL            Ask this package index before the default (repeatable)
  --default-index URL        Use this package index in place of public CPAN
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
the features the last install chose (none at first), pure-Perl if the last install
chose --pure-perl; with no snapshot yet, it writes one. A change to bead.toml's
pure-perl or BEAD_PURE_PERL installs it again too. A line on stderr says why and what it installs before anything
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

A POD list or --script gives the script its own set of modules, even in a
project, and --with adds to that list. bead saves the snapshot under
~/.bead/scripts/ and reuses those versions. Outside a project, a script with no
requirements starts with just core modules.

In a project, --with without a POD list or --script adds modules to the
project's: the project's versions stay as cpanfile.snapshot pins them, and the
run stops if a module needs a version the snapshot rules out. Nothing is
written into the cpanfile or the snapshot.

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
/// end takes them (the main CLI's help is `command_help`). Carmel's own commands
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

/// The main CLI's commands (bead install/add/remove) share Carmel's machinery but not its
/// output: no "Using X" per module, a summary and the snapshot's changes at the end.
/// The front end's mode, for the whole process: a process runs the main CLI's commands or a
/// front end's, never both.
static MAIN_CLI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Written into a rolled-out lib: the artifacts in it, each with when it was built
/// (`store::artifact_stamp`: a build made again at the same path is another one, PER-150).
/// A rollout that would write the same list leaves the lib alone; the file also marks the
/// lib as made by a rollout.
const ROLLOUT_MARK: &str = ".bead-rollout";

/// What a rollout of `arts` for this perl writes as its mark; `meta`: with the install
/// records (a lib rolled out without them is rolled out again)
fn rollout_mark(archname: &str, arts: &[PathBuf], meta: bool) -> String {
    let mut list: Vec<String> = arts.iter().map(|p| format!("{}\t{}", p.display(), crate::store::artifact_stamp(p))).collect();
    list.sort();
    format!("{archname}{}\n{}\n", if meta { "\tmeta" } else { "" }, list.join("\n"))
}

/// Written into the local/ the main CLI rolls out: the name of the cpanfile it's
/// from, so a project's other cpanfile never takes it over unasked
const ROLLOUT_OWNER: &str = ".bead-cpanfile";

/// Which of the project's cpanfiles rolled out the local/ in `dir`, if the main CLI's rollout
/// did: the one `.bead-cpanfile` names; an older bead's, with none, is `cpanfile`'s
fn rollout_owner(dir: &Path) -> Option<String> {
    if !dir.join(ROLLOUT_MARK).exists() {
        return None;
    }
    Some(std::fs::read_to_string(dir.join(ROLLOUT_OWNER)).map(|o| o.trim_end().to_string()).unwrap_or_else(|_| "cpanfile".to_string()))
}

/// Whether `dir` is the local/ rolled out from this cpanfile: `bead install` keeps it in
/// sync, and `bead exec` loads from it first
fn rolled_out_for(p: &crate::project_state::Project, dir: &Path) -> bool {
    rollout_owner(dir).is_some_and(|o| o == p.name)
}

/// Add to `snap` the `candidates` (an older snapshot's dists it doesn't have) that `wants`
/// reach: one that provides a wanted module at a version that satisfies it, where `snap`
/// has none for the module, and then what that dist requires in turn. The walk over the old
/// snapshot's recorded edges that keeps its test and other-platform pins: this run's graph
/// has no node for them (nothing here was resolved to them). Returns the kept pathnames.
fn keep_reached(mut candidates: Vec<&SnapshotDist>, mut wants: Vec<(String, String)>, snap: &mut Snapshot) -> Vec<String> {
    let mut kept = vec![];
    loop {
        let before = candidates.len();
        candidates.retain(|d| {
            let wanted = wants.iter().any(|(m, r)| d.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)) && snap.find_module(m).is_none());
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

/// `bead install`'s build options, for a project install
#[derive(Clone, Default)]
pub struct ProjectOpts {
    pub jobs: Option<usize>,
    /// --test / --no-test; None: bead.toml's `test`, else off (`run_tests`)
    pub test: Option<bool>,
    pub force: bool,
    /// the command takes -f (`bead install`): a failed test's message names it
    pub force_flag: bool,
    /// Some(true/false): --show-logs / --no-show-logs
    pub show_logs: Option<bool>,
    /// the cpanfile features installed. The snapshot pins every feature; these say which go
    /// on @INC, as uv sync --extra does (`selected_features`)
    pub features: FeatureChoice,
    /// bead install --local --with-test / --with-develop: also copy the test or develop
    /// requirements into local/, which otherwise gets the runtime ones only (`deploy_set`)
    pub with_test: bool,
    pub with_develop: bool,
    /// --pure-perl / --no-pure-perl; None: what the last install chose on the command line
    /// (unless `choose_pure_perl`), else the shell, BEAD_PURE_PERL or bead.toml (`Ctx::pure_perl`)
    pub pure_perl: Option<bool>,
    /// a plain `bead install`: the pure-Perl choice follows the shell, BEAD_PURE_PERL and
    /// bead.toml again, not the last install's --pure-perl (as with its features)
    pub choose_pure_perl: bool,
}

/// Which cpanfile features a main CLI command installs
#[derive(Clone, Default)]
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
/// the command line ("explicit"), or inherited ("BEAD_FEATURES", "bead.toml", or "default":
/// none). An inherited one follows them when they change; an explicit one stays until the
/// next bead install chooses again.
pub(crate) const FEATURES_EXPLICIT: &str = "explicit";

/// The features a project inherits (`Ctx::inherited_features`), each one the cpanfile's
fn default_features(ctx: &Ctx, names: &[String]) -> Result<(Vec<String>, &'static str, String)> {
    let (want, Some(at)) = ctx.inherited_features() else {
        return Ok((vec![], "default", "default".into()));
    };
    if let Some(bad) = want.iter().find(|w| !names.contains(w)) {
        bail!("{at}: the cpanfile has no feature '{bad}'{}\n", if names.is_empty() { String::new() } else { format!(" (its features: {})", names.join(", ")) });
    }
    Ok((want, if at == "BEAD_FEATURES" { "BEAD_FEATURES" } else { "bead.toml" }, at))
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

pub(crate) fn is_main_cli() -> bool {
    MAIN_CLI.load(std::sync::atomic::Ordering::Relaxed)
}

/// [`is_main_cli`] as the renderers take it
pub(crate) fn ui() -> crate::event::Ui {
    if is_main_cli() { crate::event::Ui::MainCli } else { crate::event::Ui::Compat }
}

/// A line of progress: the main CLI's on stderr ([`crate::event::say`]), the front
/// ends' on stdout, as Carmel prints it
fn say_or_print(line: &str) {
    if is_main_cli() {
        crate::event::say(line);
    } else {
        println!("{line}");
    }
}

/// carmel::main for the main CLI's commands
pub fn run_from_main_cli(mut ctx: Ctx, args: Vec<String>) -> ExitCode {
    MAIN_CLI.store(true, std::sync::atomic::Ordering::Relaxed);
    // what reads the installed project reads the builds it was installed with
    ctx.as_installed = args.first().is_some_and(|c| matches!(c.as_str(), "list" | "tree" | "show" | "info" | "find" | "look" | "rollout" | "package" | "bundle" | "vendor" | "test-deps"));
    match args.first() {
        Some(c) if takes_verbosity(c) => set_main_cli_verbosity(&args[1..]),
        // `bead run` installs what's missing first: quietly, as it does
        _ => crate::event::set_verbosity(crate::event::Verbosity::Normal),
    }
    // BEAD_TRACE: the commands that install say how they install, and why, up front
    if args.first().is_some_and(|c| matches!(c.as_str(), "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "audit")) {
        let _ = ctx.tests_on();
        let _ = (ctx.distroprefs(), ctx.show_logs());
    }
    main_with(ctx, args)
}

/// The commands that take bead's -q, -v and -vv (the others' arguments are their own)
fn takes_verbosity(cmd: &str) -> bool {
    matches!(cmd, "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "test-deps")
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

/// bead tree's lines: a dist per line, indented under the one that requires it, with the
/// phase of a requirement that isn't needed at run time (`[build]`, `[configure]`, `[test]`)
fn print_tree(g: &crate::resolve::ResolvedGraph, starts: &[usize]) {
    use crate::store::phase;
    for (i, depth, phases) in g.tree_lines(starts) {
        let a = g.artifact(i);
        let mark = if phases == 0 || phases & phase::RUNTIME != 0 {
            String::new()
        } else {
            let names: Vec<&str> = [(phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().filter(|(b, _)| phases & b != 0).map(|(_, n)| n).collect();
            format!(" [{}]", names.join(", "))
        };
        println!("{}{} ({}){mark}", " ".repeat(depth), a.package(), a.version_str());
    }
}

/// `bead add`, `remove` or `update`'s error for an option it doesn't take, with the option
/// it most likely meant
fn unknown_option(cmd: &str, opt: &str) -> anyhow::Error {
    let mut known = vec!["--test", "--no-test", "--pure-perl", "--no-pure-perl", "--cooldown", "--cooldown-exempt", "--index", "--default-index", "--cpanfile", "--quiet", "--verbose", "--help"];
    if cmd == "add" {
        known.extend(["--develop", "--dev", "--build", "--configure", "--phase", "--ref"]);
    }
    // the main CLI's usage errors are clap's; the carmel front end's, as they were
    if !is_main_cli() {
        known.retain(|o| !matches!(*o, "--pure-perl" | "--no-pure-perl" | "--index" | "--default-index"));
        let name = opt.split('=').next().unwrap_or(opt);
        let guess = crate::did_you_mean(name, &known).map(|g| format!(" (did you mean {g}?)")).unwrap_or_default();
        return anyhow!("Unknown option: {opt}{guess}\nRun `bead {cmd} --help` for the options.\n");
    }
    anyhow::Error::new(crate::UsageError::unexpected(opt, &known, command_help(cmd).unwrap_or_default()))
}

/// A requirement as `bead add` says it changed: `any` for none (0), `>= 1.0` for a bare
/// version, which means at least that one; a range as it is
fn requirement_shown(req: &str) -> String {
    let req = req.trim();
    if req.is_empty() || req == "0" {
        "any".into()
    } else if req.chars().next().is_some_and(|c| c.is_ascii_digit() || c == 'v') {
        format!(">= {req}")
    } else {
        req.to_string()
    }
}

/// A usage error: clap's form in the main CLI, `old` (the message as it was) in the front ends
pub(super) fn usage_or(usage: crate::UsageError, old: &str) -> anyhow::Error {
    if is_main_cli() { anyhow::Error::new(usage) } else { anyhow!("{old}") }
}

/// `bead add`'s arguments, read: the phase, and the requirements to write
pub(super) struct AddArgs {
    pub(super) phase: String,
    pub(super) specs: Vec<crate::cpanfile_edit::Spec>,
    /// modules guessed from a SOURCE's name, with the SOURCE
    pub(super) guessed: Vec<(String, String)>,
}

const ADD_USAGE: &str = "Usage: bead add [--test|--develop|--dev|--build|--configure|--phase P] [--ref REF] Module[@version|>=range] | [Module=]SOURCE ...\n  SOURCE: ./Foo-1.0.tar.gz, ./dir, AUTHOR/Foo-1.0.tar.gz, https://.../Foo-1.0.tar.gz, https://github.com/me/foo.git[@ref]\n";

/// Read `bead add`'s arguments (`cpanfile`: where relative SOURCE paths are written from).
/// Everything that can be wrong with them is found here, before anything is written.
fn parse_add(args: &[String], cpanfile: &Path) -> Result<AddArgs> {
    // the section, and the option that named it: two that disagree are an error
    let mut phase: Option<(String, String)> = None;
    let mut git_ref = None;
    let mut raw = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let named = match a.as_str() {
            "--test" => "test".to_string(),
            "--develop" | "--dev" => "develop".into(),
            "--build" => "build".into(),
            "--configure" => "configure".into(),
            "--phase" => it.next().ok_or_else(|| usage_or(crate::UsageError::missing_value("--phase <NAME>"), "--phase needs a name\n"))?.clone(),
            s if s.starts_with("--phase=") => s["--phase=".len()..].to_string(),
            "--ref" => {
                git_ref = Some(it.next().ok_or_else(|| usage_or(crate::UsageError::missing_value("--ref <REF>"), "--ref needs a branch, tag or commit\n"))?.clone());
                continue;
            }
            s if s.starts_with("--ref=") => {
                git_ref = Some(s["--ref=".len()..].to_string());
                continue;
            }
            s if s.starts_with('-') => return Err(unknown_option("add", s)),
            s => {
                raw.push(s.to_string());
                continue;
            }
        };
        match &phase {
            Some((p, by)) if *p != named => bail!("{by} and {a} name two sections: give one\n"),
            _ => phase = Some((named, a.split('=').next().unwrap_or(a).to_string())),
        }
    }
    let phase = phase.map(|(p, _)| p).unwrap_or_else(|| "runtime".into());
    if raw.is_empty() {
        bail!(ADD_USAGE);
    }
    if !matches!(phase.as_str(), "runtime" | "test" | "develop" | "build" | "configure") {
        return Err(usage_or(crate::UsageError::invalid_value(&phase, "--phase <NAME>", "it's runtime, test, develop, build or configure"), &format!("--phase is runtime, test, develop, build or configure, not {phase}\n")));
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
    // bead add's: its errors are the main CLI's
    MAIN_CLI.store(true, std::sync::atomic::Ordering::Relaxed);
    let args: Vec<String> = args.iter().filter(|a| !matches!(a.as_str(), "-v" | "-vv" | "-q" | "--quiet" | "--verbose" | "--no-verbose" | "--noverbose")).cloned().collect();
    let a = parse_add(&args, &cwd().join("cpanfile")).map_err(die)?;
    // a name no index has starts no project either; looked up as the project to be started
    // here would: with its bead.toml (its indexes, a default that replaces CPAN)
    let root = cwd();
    let toml = crate::bead_toml::load(&root).map_err(|e| {
        crate::print_error(&e);
        ExitCode::from(2)
    })?;
    App::new(false, Ctx::project_at(&root, None, toml)).check_add_names(&a.specs).map_err(die)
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
        let m = crate::unpack::unpack(path, &tmp, &crate::settings::Settings::env()).ok().and_then(|d| crate::meta::Meta::load_first(&d, &["META.json", "META.yml"]).map(|(_, m)| m));
        let _ = std::fs::remove_dir_all(&tmp);
        m
    }?;
    let m = meta.name.replace('-', "::");
    (crate::module_name::is_package(&m) && (meta.provides.is_empty() || meta.provides.contains_key(&m))).then_some(m)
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

/// A snapshot's dists for [`dist_changes`]: each one's name (Foo-1.0), and the commit a
/// dist from git was built from
fn snapshot_dist_keys(s: Option<&Snapshot>) -> Vec<(String, Option<String>)> {
    s.map(|s| s.dists.iter().map(|d| (d.name.clone(), d.git.as_ref().map(|g| g.rev.clone()))).collect()).unwrap_or_default()
}

/// What changed in the snapshot, by dist name: added, removed, another version, or for a
/// dist from git, another commit. `direct`: the dists (Foo-1.0) of the cpanfile's own
/// requirements.
fn dist_changes(old: &[(String, Option<String>)], new: &[(String, Option<String>)], direct: &HashSet<String>) -> Vec<crate::event::Change> {
    let split = split_distvname;
    let olds: HashSet<&(String, Option<String>)> = old.iter().collect();
    let news: HashSet<&(String, Option<String>)> = new.iter().collect();
    let mut by_name: BTreeMap<String, crate::event::Change> = BTreeMap::new();
    for (d, is_old) in old.iter().filter(|d| !news.contains(d)).map(|d| (d, true)).chain(new.iter().filter(|d| !olds.contains(d)).map(|d| (d, false))) {
        let (dist, commit) = d;
        let (name, v) = split(dist);
        let c = by_name.entry(name.clone()).or_insert_with(|| crate::event::Change { name, old: None, new: None, direct: false, old_commit: None, new_commit: None, feature: None });
        let v = v.unwrap_or_default();
        if is_old {
            c.old = Some(v);
            c.old_commit = commit.clone();
        } else {
            c.new = Some(v);
            c.new_commit = commit.clone();
        }
        c.direct |= direct.contains(dist);
    }
    by_name.into_values().collect()
}

pub fn main(args: Vec<String>) -> ExitCode {
    main_with(Ctx::default(), args)
}

/// A command, for the project `ctx` names (the current directory's, for the front ends)
fn main_with(ctx: Ctx, mut args: Vec<String>) -> ExitCode {
    let mut verbose = false;
    if args.first().map(|a| a.as_str()) == Some("exec") {
        return match Runner::new(&ctx).and_then(|r| r.execute(&args[1..])) {
            Ok(code) => ExitCode::from(code),
            Err(e) => die(e),
        };
    }
    // `run [OPTIONS] [--] COMMAND ARGS...`: what follows the command is its own (`run perl
    // --version`), as with exec, so carmel's options are only read before it or before `--`
    // (`run --help` and `run -v perl x` are still carmel's)
    let run_args = args.iter().position(|a| !a.starts_with('-')).filter(|&i| args[i] == "run").and_then(|i| {
        let start = i + 1 + args[i + 1..].iter().position(|a| a == "--" || !a.starts_with('-'))?;
        Some(args.split_off(start))
    });
    // Getopt::Long pass_through, permute: these are taken from anywhere; the main CLI's commands
    // also take -q and -vv (set_main_cli_verbosity read them)
    let mut cmd_override = None;
    let accepts_main_cli_verbosity = is_main_cli() && args.first().is_none_or(|c| takes_verbosity(c));
    args.retain(|a| match a.as_str() {
        "-q" | "--quiet" if accepts_main_cli_verbosity => false,
        "-vv" if accepts_main_cli_verbosity => {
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
            if is_main_cli() { command_help(c) } else { carmel_command_help(c) }
        })
    {
        print!("{text}");
        return ExitCode::SUCCESS;
    }
    if let Some(c) = cmd_override {
        args.insert(0, c.to_string());
    }
    let cmd = if args.is_empty() { "install".to_string() } else { args.remove(0) };
    let app = App::new(verbose, ctx);
    // one install at a time per project; `bead run` waits on it too (PER-136). Every
    // command that writes the snapshot takes it: test-deps pins its dists there, and
    // audit --fix updates
    let writes_snapshot = match cmd.as_str() {
        "install" | "add" | "remove" | "rm" | "update" | "reinstall" | "test-deps" => true,
        "audit" => args.iter().any(|a| a == "--fix"),
        _ => false,
    };
    // bead add's arguments and names, before the lock: a bad one leaves nothing behind, not
    // even .bead/lock
    if is_main_cli() && cmd == "add"
        && let Err(e) = app.check_add(&args)
    {
        return die(e);
    }
    let _lock = if is_main_cli() && writes_snapshot {
        match crate::project_state::lock(&app.ctx) {
            Ok(l) => Some(l),
            Err(e) => return die(anyhow!("{}: {e}\n", app.ctx.in_root(PROJECT_STATE_DIR).join("lock").display())),
        }
    } else {
        None
    };
    // a recipe file that doesn't parse: stop, rather than build without its recipes
    if writes_snapshot && let Err(e) = crate::distroprefs::for_project(app.prefs_root().as_deref(), Some(app.ctx.distroprefs()), &app.ctx.settings).check() {
        return die(anyhow!("{e}\n"));
    }

    if cmd == "run" {
        let args = run_args.unwrap_or(args);
        return match Runner::new(&app.ctx).and_then(|r| r.run(&args)) {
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
        "list" if is_main_cli() && args.iter().any(|a| a == "--outdated") => app.cmd_list_outdated(args.iter().any(|a| a == "--dev")),
        "audit" if is_main_cli() => app.cmd_audit(&args),
        "list" => app.cmd_list(),
        "tree" => app.cmd_tree_args(&args),
        "show" | "info" => app.cmd_show(args.first().map(|s| s.as_str())),
        "find" => app.cmd_find(args.first().map(|s| s.as_str()), args.get(1).map(|s| s.as_str())),
        "look" => app.cmd_look(args.first().map(|s| s.as_str())),
        "env" => Runner::new(&app.ctx).map(|r| r.print_env(false)),
        "export" => Runner::new(&app.ctx).map(|r| r.print_env(true)),
        "rollout" => app.cmd_rollout_args(&args),
        "add" => app.cmd_add(&args),
        "remove" | "rm" => app.cmd_remove(&args),
        "package" | "bundle" | "vendor" => app.cmd_package(),
        "index" => app.cmd_index(),
        "diff" if is_main_cli() => app.cmd_diff(&args),
        "diff" => app.cmd_diff_carmel(),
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
    // the main CLI's usage errors, as clap's: exit 2
    if is_main_cli()
        && let Some(u) = e.downcast_ref::<crate::UsageError>()
    {
        return u.print();
    }
    let msg = e.to_string();
    // the main CLI: one `error: ` before it; Carmel's, its own wording
    if is_main_cli() && !msg.trim().is_empty() {
        crate::print_error(&msg);
    } else if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    // Carmel dies, which exits 255; the main CLI exits 1
    ExitCode::from(if is_main_cli() { 1 } else { 255 })
}

use crate::{cache_dir, bead_home};
use crate::context::Ctx;

fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

// ---- environment ------------------------------------------------------------------

/// The engine a project's resolve builds with, and its staging lib: made when a walk first
/// finds something to build, and asked again for what later walks find
struct Builder {
    engine: crate::engine::Engine,
    tmp: PathBuf,
    /// how many of its builds `BUILT` has counted
    counted: usize,
}

impl Drop for Builder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

/// A dist a rollout copied, and the files it wrote (relative to the lib)
type RolledOutDist = (String, Vec<PathBuf>);

struct App {
    verbose: bool,
    /// install --frozen: everything must come from cpanfile.snapshot
    frozen: std::cell::Cell<bool>,
    /// `install`: a requirement new to the snapshot resolves to CPAN's latest (Carmel #65);
    /// `update` pins and reuses as before
    prefer_latest: std::cell::Cell<bool>,
    /// build.log of the last build that failed
    build_failure: std::cell::RefCell<Option<PathBuf>>,
    /// the last build's modules and dists whose tests failed (Engine::tests_failed)
    tests_failed: std::cell::RefCell<HashSet<String>>,
    /// the main CLI's "Copied N dists into local/", said after the install's summary
    copied: std::cell::RefCell<Option<(PathBuf, Vec<RolledOutDist>)>>,
    /// the last build's dists that stopped because a dependency failed (Engine::bailed)
    bailed: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules whose archive or repository couldn't be fetched, and why;
    /// and those no source could be asked about, with the network errors (PER-164)
    fetch_failed: std::cell::RefCell<BTreeMap<String, String>>,
    unreachable: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// the last build's modules no release of which, in the range asked, runs on the
    /// cpanfile's requires 'perl': module => (range, the lowest perl one needs) (PER-35)
    perl_refused: std::cell::RefCell<BTreeMap<String, (String, String)>>,
    /// the Picker asked what's latest (`App::lookups`), and the mirrors' indexes it shares
    /// with each resolve's Picker
    lookups: OnceLock<std::sync::Arc<crate::resolve::Picker>>,
    indexes: crate::resolve::picker::Indexes,
    /// the main CLI's package indexes (`index_set`), worked out once
    index_set: OnceLock<std::result::Result<Option<crate::indexes::IndexSet>, String>>,
    /// the working snapshot's archives whose dist has a package pinned to an index: that
    /// index (`archive_mirrors_for`), read once
    archive_pins: OnceLock<HashMap<String, String>>,
    /// `bead update`: a package of a pinned module's release, required so the release
    /// moves on (the pinned module has no version), and pinned to the same index for the run
    update_pins: std::cell::RefCell<BTreeMap<String, crate::indexes::Index>>,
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
    /// the project, and how it installs
    ctx: Ctx,
    /// when the command started, and how many dists it built: the summary's
    started: std::time::Instant,
    built: std::rc::Rc<std::cell::Cell<usize>>,
    /// the commit each cpanfile git source builds (PER-237), shared with the Pickers: the
    /// snapshot's, a full commit ID the ref is, what `git ls-remote` said the ref names
    /// (`resolve_git_pins`), or what a clone found
    git_revs: crate::resolve::picker::GitRevs,
    /// `bead update`: which git sources ask their repository again rather than keep the
    /// snapshot's commit
    git_refresh: std::cell::RefCell<GitRefresh>,
    /// the git sources whose repository was asked this run (`git_key`)
    git_asked: std::cell::RefCell<HashSet<String>>,
    /// the snapshot's dists with no PAUSE path, read once (`snapshot_git`)
    snapshot_git: OnceLock<Vec<SnapshotDist>>,
}

/// A bead.toml `bead add -i` writes: its path, the bytes it had (None: no file), its new text
type SavedToml = (PathBuf, Option<Vec<u8>>, String);

/// Which of the cpanfile's git sources `bead update` asks for their ref's commit again
#[derive(Default)]
enum GitRefresh {
    #[default]
    None,
    All,
    /// modules named, and the snapshot dists that provide them
    Named(HashSet<String>),
}

impl App {
    /// Another App for the same command: its project, its clock and its count of builds
    fn again(&self) -> App {
        App { started: self.started, built: self.built.clone(), ..App::new(self.verbose, self.ctx.clone()) }
    }

    fn new(verbose: bool, ctx: Ctx) -> App {
        // a project's downloads retry as its bead.toml says
        let http = Http::with_retries(ctx.settings.retries());
        App { ctx, started: std::time::Instant::now(), built: Default::default(), verbose, frozen: Default::default(), prefer_latest: Default::default(), build_failure: Default::default(), tests_failed: Default::default(), copied: Default::default(), bailed: Default::default(), fetch_failed: Default::default(), unreachable: Default::default(), perl_refused: Default::default(), lookups: OnceLock::new(), indexes: Default::default(), index_set: OnceLock::new(), archive_pins: OnceLock::new(), update_pins: Default::default(), full_update: Default::default(), perl: OnceLock::new(), repo: Default::default(), core: OnceLock::new(), cpanfile: OnceLock::new(), http, carton: None, git_revs: Default::default(), git_refresh: Default::default(), git_asked: Default::default(), snapshot_git: OnceLock::new() }
    }

    fn perl(&self) -> &Perl {
        self.perl.get_or_init(|| match Perl::find_in(None, Some(&self.ctx)) {
            Ok(p) => p,
            Err(e) => {
                if is_main_cli() {
                    crate::print_error(format!("{e:#}"));
                } else {
                    eprintln!("! {e:#}");
                }
                std::process::exit(1);
            }
        })
    }

    fn perl_arch(&self) -> String {
        format!("{}-{}", self.perl().cfg("version"), self.perl().archname)
    }

    /// <BEAD_HOME>/builds/<perl version>-<archname>, with `-pp` for pure-Perl builds: an XS
    /// dist's pure-Perl build and its compiled one never stand in for each other
    fn builds_dir(&self) -> PathBuf {
        let pp = if self.ctx.pure_perl().on { "-pp" } else { "" };
        bead_home().join("builds").join(format!("{}{pp}", self.perl_arch()))
    }

    fn repo(&self) -> std::rc::Rc<Repository> {
        let mut r = self.repo.borrow_mut();
        if r.is_none() {
            crate::trace::mark(|| "loading the artifact repository".into());
            *r = Some(std::rc::Rc::new(Repository::load(&self.builds_dir(), &self.ctx.settings)));
            crate::trace::mark(|| "artifact repository loaded".into());
        }
        r.as_ref().unwrap().clone()
    }

    fn reload_repo(&self) {
        *self.repo.borrow_mut() = None;
    }

    fn cpanfile_path(&self) -> PathBuf {
        if is_main_cli() {
            return self.ctx.project().cpanfile;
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
                if !path.is_file() {
                    return Err(format!("{}: {}\n", path.display(), crate::cpanfile::NOT_A_FILE));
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
        if let Some(r) = &self.ctx.prefs_root {
            return Some(r.clone());
        }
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
            Ok(Some(Snapshot::load(&p).map_err(|e| {
                if !is_main_cli() {
                    return anyhow!("{}: {}", p.display(), e);
                }
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                anyhow!("{}: {e}\nResolve any merge conflict in it, or restore it from Git (git checkout -- {name}). Without it, bead install picks every version again.\n", p.display())
            })?))
        } else {
            Ok(None)
        }
    }

    /// cpanfile requires for runtime, test and develop, merged (as `carton`, with every
    /// feature's and the build phase's too: the snapshot pins all of them; Carmel has no
    /// features).
    fn requirements(&self) -> Result<Requirements> {
        self.requirements_without(&[], &[])
    }

    /// the main CLI: the cpanfile features installed (on @INC, in local/), as uv
    /// installs extras: bead.toml's `features`, else none, unless asked for. `bead install
    /// --feature NAME` / `--all-features` / `--no-features` choose them; the other commands
    /// keep what the last install chose explicitly (.bead/env.json), and follow bead.toml
    /// when the last install inherited them (`FeatureChoice`).
    fn selected_features(&self) -> Result<Vec<String>> {
        Ok(self.selected_features_from()?.0)
    }

    /// `selected_features`, and env.json's `features_from` for them
    fn selected_features_from(&self) -> Result<(Vec<String>, &'static str)> {
        if let Some(f) = self.ctx.features.get() {
            return Ok(f.clone());
        }
        let names: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).collect();
        let (chosen, from, why) = match &self.ctx.opts.features {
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
            FeatureChoice::Default => default_features(&self.ctx, &names)?,
            FeatureChoice::Keep => {
                let env = std::fs::read_to_string(self.ctx.project().env_json()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
                match env.as_ref().map(recorded_features) {
                    Some((last, true)) => (last.into_iter().filter(|n| names.contains(n)).collect(), FEATURES_EXPLICIT, "chosen by an earlier bead install, in env.json".to_string()),
                    _ => default_features(&self.ctx, &names)?,
                }
            }
        };
        crate::trace::mark(|| format!("setting install.features = [{}] ({why})", chosen.join(", ")));
        Ok(self.ctx.features.get_or_init(|| (chosen, from)).clone())
    }

    /// `requirements`, leaving out the given phases and features. Kept apart, so a cpanfile
    /// `feature 'test'` is not the test phase (PER-189); `carton install --without` names
    /// both in one list, as Carton does (`runtime_set`).
    fn requirements_without(&self, phases: &[&str], features: &[String]) -> Result<Requirements> {
        let cf = self.cpanfile()?;
        let prereqs = if !self.is_carmel() {
            let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).filter(|n| !features.contains(n)).collect();
            cf.prereqs_with(&feats)?
        } else {
            cf.prereqs.clone()
        };
        // Carton runs cpanm --installdeps, which installs (and pins) the build phase too;
        // Carmel and the main CLI leave it to the dists' own builds
        let build = if self.carton.is_some() { Some("build") } else { None };
        let phases: Vec<&str> = ["runtime", "test", "develop"].into_iter().chain(build).filter(|p| !phases.contains(p)).collect();
        prereqs.merged_requirements(&phases, "requires", Some("the cpanfile")).map_err(|e| anyhow!("{e}\n"))
    }

    /// The lowest perl the cpanfile's `requires 'perl'` allows, read as CPAN::Meta and the
    /// perl selection (perls::for_cpanfile) read it: 5.036 or v5.36.0; 5.36 is 5.360. For
    /// the main CLI: `bead carmel` and `bead carton` lock as Carmel and Carton do. None
    /// without one.
    fn min_perl(&self) -> Option<Version> {
        if !is_main_cli() {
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
    /// them (PER-47; the main CLI only). Not a deprecated one: it leaves core in a later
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
                            Pin::Git(g.clone(), o.git_ref.clone(), self.git_rev_known(m, g, o.git_ref.as_deref()))
                        } else if let Some(u) = &o.url {
                            Pin::Url(crate::engine::local_url(u))
                        } else {
                            Pin::dist(o.dist.as_ref()?)
                        };
                        Some((m.clone(), pin))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let build_opts = self.cpanfile().ok().map(|cf| cf.options.iter().filter(|(_, o)| o.build_key().is_some()).map(|(m, o)| (m.clone(), o.clone())).collect()).unwrap_or_default();
        let prefs = crate::distroprefs::for_project(self.prefs_root().as_deref(), Some(self.ctx.distroprefs()), &self.ctx.settings);
        Resolver { repo, snapshot, core: self.core(), perl: self.perl(), prefs, latest: false, pins, build_opts, frozen: self.frozen.get(), picked: None, deferred: HashSet::new(), unbuilt_pins: Default::default(), constraints: vec![], picker: crate::resolve::Picker::builds(), graph: Default::default(), root_why: self.ctx.locked.as_ref().map(|l| l.extras.iter().map(|m| (m.clone(), "--with".to_string())).collect()).unwrap_or_default() }
    }

    /// The snapshot's dist built from git that provides `module`
    fn snapshot_git(&self, module: &str) -> Option<&SnapshotDist> {
        self.snapshot_unindexed(module).filter(|d| d.git.is_some())
    }

    /// The snapshot's dist with no PAUSE path (from git or a url) that provides `module`
    fn snapshot_unindexed(&self, module: &str) -> Option<&SnapshotDist> {
        let dists = self.snapshot_git.get_or_init(|| self.snapshot().ok().flatten().map(|s| s.dists.into_iter().filter(|d| d.pathname.is_empty()).collect()).unwrap_or_default());
        dists.iter().find(|d| d.provides.contains_key(module))
    }

    /// Does `bead update` ask the repository of `module`'s git source again
    fn git_refreshes(&self, module: &str) -> bool {
        match &*self.git_refresh.borrow() {
            GitRefresh::None => false,
            GitRefresh::All => true,
            GitRefresh::Named(names) => names.contains(module) || self.snapshot_git(module).is_some_and(|d| names.contains(&d.name)),
        }
    }

    /// The commit a cpanfile git source builds, as far as it's known without asking its
    /// repository (PER-237): already worked out this run, the ref when it's a full commit
    /// ID, or the snapshot's commit when it was recorded for this URL and ref (not when
    /// `bead update` asks again)
    fn git_rev_known(&self, module: &str, url: &str, git_ref: Option<&str>) -> Option<String> {
        let key = crate::resolve::picker::git_key(url, git_ref);
        if let Some(c) = self.git_revs.lock().unwrap().get(&key) {
            return Some(c.clone());
        }
        let c = match git_ref.filter(|r| crate::snapshot::is_commit_id(r)) {
            Some(r) => r.to_ascii_lowercase(),
            None if self.git_refreshes(module) => return None,
            None => {
                let g = self.snapshot_git(module)?.git.as_ref()?;
                if g.url != crate::log::mask_uri_passwords(url) || g.git_ref.as_deref() != git_ref {
                    return None;
                }
                g.rev.clone()
            }
        };
        self.git_revs.lock().unwrap().insert(key, c.clone());
        Some(c)
    }

    /// Before a resolve builds anything: the commit of each cpanfile git source the snapshot
    /// doesn't record (a new one, a changed URL or ref, an older bead's snapshot) or that
    /// `bead update` asks for again, from `git ls-remote`, which clones nothing, so a commit
    /// that's built already is used as it is. A ref ls-remote can't name (an abbreviated
    /// commit ID) or a repository it can't reach is left to the clone, which finds the
    /// commit. `--frozen` takes the snapshot's commit; one recorded for another URL or ref
    /// than the cpanfile's is an error, and a snapshot with none (an older bead's) builds
    /// what the ref names now, with a warning.
    fn resolve_git_pins(&self) -> Result<()> {
        let Ok(cf) = self.cpanfile() else { return Ok(()) };
        for (m, o) in &cf.options {
            let Some(url) = &o.git else { continue };
            let git_ref = o.git_ref.as_deref();
            let key = crate::resolve::picker::git_key(url, git_ref);
            let refresh = self.git_refreshes(m);
            if git_ref.is_some_and(crate::snapshot::is_commit_id) || self.git_asked.borrow().contains(&key) || (!refresh && self.git_rev_known(m, url, git_ref).is_some()) {
                continue;
            }
            self.git_asked.borrow_mut().insert(key.clone());
            let shown = crate::log::redact_uri(url);
            let what = git_ref.map(|r| format!("'{r}'")).unwrap_or_else(|| "the default branch".into());
            let recorded = self.snapshot_git(m).and_then(|d| d.git.clone());
            let same_source = recorded.as_ref().is_some_and(|g| g.url == shown && g.git_ref.as_deref() == git_ref);
            if self.frozen.get() {
                match &recorded {
                    Some(g) if !same_source => bail!(
                        "cpanfile.snapshot has {m} from {}{} at {}, and the cpanfile asks for {shown}{}. --frozen builds only what the snapshot records: run `{} install` to update it{stop}\n",
                        g.url,
                        g.git_ref.as_deref().map(|r| format!(" '{r}'")).unwrap_or_default(),
                        crate::event::short_commit(&g.rev),
                        git_ref.map(|r| format!(" '{r}'")).unwrap_or_default(),
                        self.prog(), stop = crate::full_stop()
                    ),
                    None if self.snapshot_unindexed(m).is_some() => eprintln!("! cpanfile.snapshot records no commit for {m} ({shown}), as an older bead wrote it: building the commit {what} names now. Run `{} install` to record it.", self.prog()),
                    _ => {}
                }
            }
            match crate::engine::git_ls_remote(url, git_ref) {
                Ok(Some(c)) => {
                    if refresh && same_source && is_main_cli() {
                        let was = recorded.as_ref().map(|g| g.rev.as_str()).unwrap_or_default();
                        if was == c {
                            crate::event::say(&format!("{m} is up to date: {what} of {shown} is still at {}", crate::event::short_commit(&c)));
                        } else {
                            crate::event::say(&format!("{m}: {what} of {shown} is at {} now (was {})", crate::event::short_commit(&c), crate::event::short_commit(was)));
                        }
                    }
                    self.git_revs.lock().unwrap().insert(key, c);
                }
                // the clone checks the ref out and finds its commit
                Ok(None) => {}
                Err(e) => {
                    if refresh {
                        eprintln!("! Couldn't ask {shown} which commit {what} names: {e}");
                    }
                }
            }
        }
        Ok(())
    }

    /// The Picker the front end asks what's latest, and what the newest release that fits
    /// is (`bead update`'s floor, `bead outdated`, why a module is missing): the project's
    /// mirrors and the perl ceiling, no snapshot. A resolve's own Picker (`picker`) shares
    /// its indexes.
    fn lookups(&self) -> &crate::resolve::Picker {
        self.lookups.get_or_init(|| self.picker(None, self.mirror().as_deref(), false, true))
    }

    /// Running as the carmel front end: neither carton's nor the main CLI
    fn is_carmel(&self) -> bool {
        self.carton.is_none() && !is_main_cli()
    }

    /// The command the user ran, for the commands an error suggests: `bead` for the main
    /// CLI, `carmel` or `carton` under those front ends
    fn prog(&self) -> &'static str {
        if is_main_cli() {
            "bead"
        } else if self.carton.is_some() {
            "carton"
        } else {
            "carmel"
        }
    }

    /// What rebuilds `package`'s artifact `how`: Carmel's reinstall. The main CLI and
    /// Carton have none: the lock at `lock` is what to check
    fn reinstall_hint(&self, package: &str, how: &str, lock: &Path) -> String {
        match self.prog() {
            "carmel" => format!("`carmel reinstall {package}` rebuilds it {how}."),
            _ => format!("if {} changed by mistake, restore it from version control{}", lock.display(), crate::full_stop()),
        }
    }

    /// `bead carton` with PERL_CARTON_MIRROR: CPAN is asked after that mirror, as Carton
    /// passes both to cpanm (with --mirror-only)
    fn carton_cpan_fallback(&self) -> bool {
        self.carton.as_ref().is_some_and(|c| c.cpan_fallback)
    }

    /// Why `module` couldn't be looked up, when it's the network: the engine reached no
    /// source for it, or an index to say what's latest didn't download. Not a source the
    /// run may not ask (mirror-only, --cached): that's not asked at all.
    fn lookup_failure(&self, module: &str) -> Option<Vec<String>> {
        if let Some(e) = self.unreachable.borrow().get(module) {
            return Some(e.clone());
        }
        let lookups = self.lookups();
        let errors: Vec<String> = match self.index_set() {
            // the indexes that would own it, not the archive hosts
            Some(_) => lookups.latest_checked(module).err().into_iter().collect(),
            None => lookups.mirrors.iter().filter_map(|m| lookups.mirror_index(m).err()).collect(),
        };
        (!errors.is_empty()).then_some(errors)
    }

    /// The main CLI: where `module` was looked for, for "isn't there" messages (PER-239): the
    /// index it's pinned to, the default that replaces public CPAN, or CPAN after the indexes
    fn looked_in(&self, module: &str) -> String {
        let Some(set) = self.index_set() else { return "CPAN".to_string() };
        if let Some(pin) = set.pin(module).filter(|_| !self.ctx.cached) {
            return format!("the index {} ({module} is pinned to it, so no other index is asked)", pin.shown());
        }
        let mut names: Vec<String> = set.searched().map(|i| i.shown()).collect();
        if set.replaces_cpan() {
            let default = set.default.as_ref().map(|d| d.shown()).unwrap_or_default();
            return match names.len() {
                0 => format!("the index {default}, which replaces public CPAN"),
                _ => format!("the indexes {}, or {default}, which replaces public CPAN", names.join(", ")),
            };
        }
        match names.len() {
            0 => "CPAN".to_string(),
            _ => {
                names.push("CPAN".to_string());
                format!("the indexes {}", names.join(", "))
            }
        }
    }

    /// The main CLI: the index other than public CPAN that lists `module`, which owns it at
    /// every version (PER-239), as a message names it
    fn owning_index(&self, module: &str) -> Option<String> {
        let set = self.index_set()?;
        let o = self.lookups().latest_checked(module).ok()??;
        // the default that replaces public CPAN is asked last: nothing comes after it
        let last = set.replaces_cpan() && o.url == set.default_url();
        (o.pinned || (!o.public && !last)).then(|| set.shown(&o.url))
    }

    /// What the run may contact (PER-155): `bead install --cached` is offline; the main
    /// CLI's default index, when it isn't public CPAN, replaces public CPAN's services
    /// (PER-239); a front end's mirror-only (Carmel's cpanfile mirror, Carton's
    /// PERL_CARTON_MIRROR and --cached) keeps to its mirrors. Made the process-wide mode,
    /// which the cooldown's and the perl ceiling's lookups go by.
    fn sources(&self) -> crate::sources::Sources {
        use crate::sources::{Mode, Sources};
        let s = if self.ctx.cached || self.ctx.package_cached {
            Sources::new(Mode::Offline, None)
        } else if let Some(set) = self.index_set() {
            Sources::for_indexes(set)
        } else if self.mirror_only() {
            // the mirrors say whether it keeps to public CPAN or a DarkPAN
            let mirrors = self.front_end_mirrors(self.mirror().as_deref());
            Sources::for_mirrors(Mode::MirrorOnly, &mirrors.iter().map(String::as_str).collect::<Vec<_>>())
        } else {
            Sources::new(Mode::Normal, None)
        };
        crate::sources::restrict(&s);
        s
    }

    /// The main CLI's package indexes (PER-239, `crate::indexes`): the command line's, the
    /// environment's, then the project's (its cpanfile's `mirror` lines, its bead.toml's
    /// `[[index]]`, and the modules pinned to one). None for a front end, whose mirrors are
    /// its own (`mirror`), and for the main CLI with no index configured, or with --cached
    /// (vendor/cache, offline): those take the mirrors' path as they always did. One that's
    /// wrong (a module pinned to two indexes) ends the command, as a bad cooldown does.
    pub(super) fn index_set(&self) -> Option<&crate::indexes::IndexSet> {
        if !is_main_cli() {
            return None;
        }
        let r = self.index_set.get_or_init(|| {
            let set = crate::indexes::for_run(self.cpanfile().ok().as_ref(), self.ctx.toml())?;
            if self.ctx.cached || !set.is_custom() {
                return Ok(None);
            }
            set.trace();
            Ok(Some(set))
        });
        match r {
            Ok(set) => set.as_ref(),
            Err(e) => {
                crate::print_error(e);
                std::process::exit(2)
            }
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
                let hint = crate::module_name::source_as_name_hint(m).unwrap_or_default();
                missing_err = Some(if self.carton.is_some() {
                    format!("Can't find {m} => {v}\nYou need to run `carton install` first to get the modules installed.\n{hint}")
                } else {
                    let install = if is_main_cli() { "bead install" } else { "carmel install" };
                    format!("Can't find an artifact for {m} => {v}\nYou need to run `{install}` first to get the modules installed and artifacts built.\n{hint}")
                });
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
            None if is_main_cli() => {
                let chosen = self.selected_features()?;
                let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
                self.requirements_without(&[], &left_out)?
            }
            None => self.requirements()?,
        };
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    /// bead install --local: what goes into local/. The runtime requirements of the selected
    /// features and their runtime closure; the test and develop requirements only with
    /// --with-test and --with-develop (`carmel rollout` copies all three: `runtime_set`). The install still builds every
    /// phase, and @INC (`runtime_set`) still has them for bead exec.
    fn deploy_set(&self, g: &ResolvedGraph) -> Result<Vec<PathBuf>> {
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        let o = &self.ctx.opts;
        let phases: Vec<&str> = [("test", o.with_test), ("develop", o.with_develop)].into_iter().filter(|(_, with)| !with).map(|(p, _)| p).collect();
        let reqs = self.requirements_without(&phases, &left_out)?;
        Ok(g.runtime_closure(|m| reqs.map.contains_key(m)))
    }

    fn resolved_runtime(&self) -> Result<Vec<PathBuf>> {
        self.runtime_set(&self.graph()?)
    }

    // ---- building -------------------------------------------------------------------

    fn mirror(&self) -> Option<String> {
        if self.ctx.cached {
            let base = std::path::absolute(self.cpanfile_path()).ok()?.parent()?.to_path_buf();
            return Some(crate::http::file_url(&base.join("vendor/cache")));
        }
        if let Some(m) = self.carton.as_ref().and_then(|c| c.mirror.clone()) {
            return Some(m);
        }
        // made absolute when the cpanfile is read: see App::cpanfile
        self.cpanfile().ok().and_then(|c| c.mirrors.first().cloned())
    }

    /// A front end's mirror alone: Carmel's cpanfile mirror, as cpanm's -M; Carton's
    /// PERL_CARTON_MIRROR (with CPAN after it, `front_end_mirrors`) and --cached
    fn mirror_only(&self) -> bool {
        match &self.carton {
            Some(c) => c.mirror_only,
            // --cached: vendor/cache alone
            None => self.ctx.cached || (!is_main_cli() && self.mirror().is_some()),
        }
    }

    /// The mirrors a front end's build fetches from, in order: Carmel's cpanfile mirror
    /// alone (as `cpanm -M`); Carton's PERL_CARTON_MIRROR, then CPAN's 02packages and
    /// archives (cpan.metacpan.org, which has BackPAN's too), as real Carton; Carton's
    /// --cached, vendor/cache alone; Carton's cpanfile mirror, then CPAN; else CPAN. The main
    /// CLI's are its indexes' (`IndexSet::download_mirrors`).
    fn front_end_mirrors(&self, mirror: Option<&str>) -> Vec<String> {
        match mirror {
            Some(m) if self.carton.as_ref().is_some_and(|c| c.cpan_fallback) => vec![m.to_string(), DEFAULT_MIRROR.to_string()],
            Some(m) if self.mirror_only() => vec![m.to_string()],
            Some(m) => vec![m.to_string(), DEFAULT_MIRROR.to_string()],
            None => vec![DEFAULT_MIRROR.to_string()],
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
        self.archive_mirrors_for(pathname, None)
    }

    /// `archive_mirrors`, for a dist that provides `provides` (`bead diff`'s side of another
    /// snapshot); None: what the working snapshot says it provides
    pub(super) fn archive_mirrors_for(&self, pathname: &str, provides: Option<&[String]>) -> Vec<String> {
        let pinned = self.cpanfile().ok().and_then(|cf| {
            cf.options.values().find(|o| o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()).as_deref() == Some(pathname)).and_then(|o| o.mirror.clone())
        });
        if let Some(m) = pinned {
            return vec![m];
        }
        let Some(set) = self.index_set() else { return self.front_end_mirrors(self.mirror().as_deref()) };
        // a module the dist provides pinned to an index: that index's archive alone
        let pin = match provides {
            _ if set.pins.is_empty() => None,
            Some(p) => p.iter().find_map(|p| set.pin(p).map(|i| i.url.clone())),
            None => self
                .archive_pins
                .get_or_init(|| {
                    let s = self.snapshot().ok().flatten();
                    s.iter().flat_map(|s| &s.dists).filter_map(|d| Some((crate::dist::expand_pause_path(&d.pathname), d.provides.keys().find_map(|p| set.pin(p).map(|i| i.url.clone()))?))).collect()
                })
                .get(&crate::dist::expand_pause_path(pathname))
                .cloned(),
        };
        match pin {
            Some(url) if !self.ctx.cached => vec![url],
            _ => set.download_mirrors(),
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
                    failed = Some(anyhow!("{}", crate::log::redact_uri(&format!("{url}: {e:#}"))));
                    continue;
                }
            }
            if let Some(want) = want {
                let got = crate::perls::sha256_file(&tmp);
                if !got.as_ref().is_ok_and(|h| h == want) {
                    let _ = std::fs::remove_file(&tmp);
                    bail!(
                        "{} has sha256 {}, but {} says {want}. Check where the archive came from{stop}\n",
                        crate::log::redact_uri(&url),
                        got.map_err(|e| e.to_string()).unwrap_or_else(|e| e),
                        self.integrity_path().display(), stop = crate::full_stop()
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

    /// The options of the engine that builds for this project, its home, and the directory
    /// of the lib it's given. `has_snapshot`: the snapshot's pins are searched first.
    fn engine_options(&self, has_snapshot: bool, mirror: Option<&str>, rebuild: bool) -> (crate::options::Options, PathBuf, PathBuf) {
        let home = bead_home();
        let tmp = home.join("tmp").join(format!("carmel-{}", std::process::id()));
        let lib = tmp.join("perl5");

        let po = &self.ctx.opts;
        // the main CLI's indexes (PER-239), or a front end's mirrors
        let indexes = self.index_set().cloned().map(|mut set| {
            for (m, i) in self.update_pins.borrow().iter() {
                set.pins.entry(m.clone()).or_insert_with(|| i.clone());
            }
            set
        });
        let (mirrors, mirror_only, mirror_first) = match &indexes {
            Some(set) => (set.download_mirrors(), false, false),
            None => (self.front_end_mirrors(mirror), mirror.is_some() && self.mirror_only(), mirror.is_some() && !self.mirror_only()),
        };
        let defaults = crate::options::Options::default();
        let opts = crate::options::Options {
            quiet: !self.verbose,
            jobs: po.jobs.map(|j| j.max(1)).unwrap_or(defaults.jobs),
            force: po.force,
            force_flag: po.force_flag,
            skip_installed: !po.force,
            // a requirement core already satisfies isn't built: the lib is self-contained, so
            // only core counts, as with Carmel's `cpanm --installdeps`
            keep_satisfying_targets: if po.force { crate::options::KeepSatisfying::No } else { crate::options::KeepSatisfying::All },
            quiet_satisfied_targets: true,
            mirror_only,
            mirrors,
            indexes,
            notest: !self.ctx.tests_on(),
            // a lib of its own, which the artifact never installs into: dependencies come
            // from the artifact repository, and its path is what fix_staging_paths rewrites
            local_lib: Some(std::path::absolute(&lib).unwrap_or(lib.clone()).to_string_lossy().into_owned()),
            self_contained: true,
            pod2man: false,
            // the snapshot's pins are searched first (handed over in memory by `builder`);
            // past them, the mirrors, unless frozen
            mirror_index: has_snapshot.then(|| "cpanfile.snapshot".to_string()),
            strict_pins_no_dev: is_main_cli(),
            offline: self.ctx.cached || self.ctx.package_cached,
            // Carton passes cpanm --cascade-search outside --deployment, snapshot or not: a
            // mirror's release that doesn't fit lets CPAN's be asked
            cascade_search: (has_snapshot || self.carton.is_some()) && !self.frozen.get(),
            artifact_repo: Some(self.builds_dir()),
            // with the artifact repository it goes with (the engine doesn't read the shell's
            // PUREPERL_ONLY over it)
            pure_perl: self.ctx.pure_perl().on,
            pin_configure_deps: true,
            rebuild,
            no_summary: is_main_cli(),
            // the main CLI: its output levels; -vv streams the builds' output
            ui: ui(),
            verbose: is_main_cli() && crate::event::verbosity() == Some(crate::event::Verbosity::Raw),
            // the dists are built into the artifact repository, not installed: the main
            // CLI says so (Carmel and Carton print cpanm's "Successfully installed")
            store_install: is_main_cli(),
            mirror_first,
            // the project's own recipes (vendor/prefs); a script's or a tool's environment
            // has none
            prefs_project: self.prefs_root(),
            prefs_dirs: Some(self.ctx.distroprefs().to_vec()),
            settings: self.ctx.settings.clone(),
            ..defaults
        };
        (opts, home, tmp)
    }

    /// The Picker of a resolve: the walk asks it for builds, and the engine that builds
    /// what's missing, for releases (`builder`). `perl_ceiling`: releases that need a newer
    /// perl than the cpanfile's `requires 'perl'` are passed over (PER-35): the release's
    /// META says which perl it needs; MetaCPAN, which perl the older ones need. Not with
    /// --cached (offline, vendor/cache has what it has) or --frozen (the snapshot decides):
    /// the check after the build still stands
    fn picker(&self, snapshot: Option<&Snapshot>, mirror: Option<&str>, rebuild: bool, perl_ceiling: bool) -> std::sync::Arc<crate::resolve::Picker> {
        // the source policy holds before any lookup the Picker makes, the first walk's too
        let _ = self.sources();
        let (opts, _, _) = self.engine_options(snapshot.is_some(), mirror, rebuild);
        let mut picker = crate::resolve::Picker::from_options(&opts, cache_dir());
        picker.share_indexes(&self.indexes);
        picker.share_git_revs(&self.git_revs);
        if perl_ceiling && let Some(v) = self.perl_ceiling() {
            // the front ends' ceiling is the perl in use; the main CLI's, the cpanfile's
            let is_running_perl = !is_main_cli();
            picker.set_perl_ceiling(v, is_running_perl);
        }
        std::sync::Arc::new(picker)
    }

    /// The engine that builds what a resolve finds missing into the artifact repository
    /// (Carmel::Builder), asking `picker` for the releases
    fn builder(&self, snapshot: Option<&Snapshot>, mirror: Option<String>, rebuild: bool, picker: std::sync::Arc<crate::resolve::Picker>) -> Result<Builder> {
        let (opts, home, tmp) = self.engine_options(snapshot.is_some(), mirror.as_deref(), rebuild);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let cf = self.cpanfile().ok();
        let mut engine = crate::engine::Engine::with_picker(opts, crate::engine::Paths { home, cache_dir: cache_dir(), perl: Some(self.perl().clone()) }, Some(picker))?;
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
            // --frozen from more than one index (PER-239): an archive is checked before its
            // Makefile.PL runs, so one without its hash never gets that far
            if self.frozen.get() && is_main_cli() && self.index_set().is_some_and(|s| s.has_others()) {
                if !self.integrity_path().exists() {
                    bail!(
                        "There's no {}, and with --frozen an install from more than one package index needs it: an archive could come from either index, and its hash says which. Run `bead install` without --frozen to write it, and commit it\n",
                        self.integrity_path().display()
                    );
                }
                engine.require_hashes();
            }
            // --frozen from more than one index: a cached build is checked before a build
            // uses it, so its code doesn't run unless it's from the locked archive. Otherwise
            // the project's check after the resolve compares the builds with the lock.
            if self.frozen.get() && is_main_cli() && self.index_set().is_some_and(|s| s.has_others()) {
                engine.check_cached_builds();
            }
            engine.set_integrity(read_integrity(&self.integrity_path())?);
        }
        Ok(Builder { engine, tmp, counted: 0 })
    }

    /// What to build for `reqs`, the requirements a walk found no build for: each by its
    /// module's name. The engine takes a cpanfile `url` (Carmel #72, #96), `dist` or `git`
    /// from the module's options, with the `mirror` and build options (PER-166), and the
    /// release of a module the snapshot pins from the Picker (`Picker::pin_releases`).
    fn targets(&self, reqs: &Requirements) -> Vec<crate::engine::Target> {
        let mut targets = vec![];
        for (module, req) in &reqs.map {
            if module == "perl" {
                continue;
            }
            targets.push(crate::engine::Target { spec: module.clone(), version: Some(req.clone()).filter(|r| r != "0" && !r.is_empty()) });
        }
        targets
    }

    /// Have `b` build `targets`; what it built or reused so far. A failure is reported
    /// here and remembered (`build_failure`, `bailed`, `perl_refused`), not returned: the
    /// walk that follows says what's still missing, and why.
    fn run_builder(&self, b: &mut Builder, targets: Vec<crate::engine::Target>) -> Vec<PathBuf> {
        let ok = b.engine.build_targets(targets).ok();
        let built = b.engine.built_count();
        self.built.set(self.built.get() + built - b.counted);
        b.counted = built;
        if !ok {
            crate::log::print_failures(self.ctx.show_logs(), &self.ctx.settings);
        }
        *self.bailed.borrow_mut() = b.engine.bailed();
        *self.tests_failed.borrow_mut() = b.engine.tests_failed();
        *self.fetch_failed.borrow_mut() = b.engine.fetch_failures();
        *self.unreachable.borrow_mut() = b.engine.unreachable();
        *self.perl_refused.borrow_mut() = b.engine.perl_refused();
        self.reload_repo();
        // remembered so that a resulting "Can't find an artifact" points at the real failure
        if !ok {
            *self.build_failure.borrow_mut() = Some(b.engine.log_path());
        }
        b.engine.artifacts()
    }

    /// Build `reqs` into the artifact repository, outside a resolve (inject, reinstall)
    fn build(&self, reqs: &Requirements, snapshot: Option<&Snapshot>, mirror: Option<String>, rebuild: bool) -> Result<Vec<PathBuf>> {
        let picker = self.picker(snapshot, mirror.as_deref(), rebuild, false);
        let mut b = self.builder(snapshot, mirror, rebuild, picker)?;
        Ok(self.run_builder(&mut b, self.targets(reqs)))
    }

    /// The perl releases that need a newer one are passed over for, as they're picked
    /// (PER-35): the main CLI, the cpanfile's `requires 'perl'`; `bead carmel` and
    /// `bead carton`, the perl in use (PER-134), where Carmel and Carton would build the
    /// newest and fail. Not with --frozen (the snapshot decides) or --cached (offline:
    /// vendor/cache has what it has)
    fn perl_ceiling(&self) -> Option<Version> {
        let v = if is_main_cli() { self.min_perl() } else { Version::parse(&self.perl().version) };
        v.filter(|_| !self.frozen.get() && !self.ctx.cached)
    }

    /// How a build that left a build log failed: its tests, when they did (with -f where the
    /// command takes it), else its build
    fn failed_how(&self, names: &[&str]) -> String {
        if !names.iter().any(|n| self.tests_failed.borrow().contains(*n)) {
            return "failed to build".into();
        }
        let force = if self.ctx.opts.force_flag { " (-f installs it anyway)" } else { "" };
        format!("didn't install: its tests failed{force}")
    }

    /// The main CLI: why `module` (wanted as `req`) has no artifact after a build
    fn explain_missing(&self, module: &str, req: &str, mirror: Option<&str>) -> String {
        // a git URL or an archive where the module name goes (Carton #99): built or not,
        // nothing provides that name
        if let Some(hint) = crate::module_name::source_as_name_hint(module) {
            return format!("error: {hint}");
        }
        // its archive or repository didn't download: that's why, not its build (PER-164)
        if let Some(why) = self.fetch_failed.borrow().get(module) {
            let src = self.cpanfile().ok().and_then(|cf| cf.options.get(module).and_then(|o| o.url.clone().or_else(|| o.git.clone()).or_else(|| o.dist.clone())));
            let from = src.map(|s| format!(" (from {})", crate::log::redact_uri(&s))).unwrap_or_default();
            // it arrived, but cpanfile.snapshot.sha256 doesn't let it in
            if let Some(why) = why.strip_prefix(crate::engine::REFUSED) {
                return format!("error: {module}{from} wasn't installed: {why}\n");
            }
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
                if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                    return e;
                }
                return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
            }
            let src = crate::log::redact_uri(&src);
            return match self.build_failure.borrow().as_ref() {
                Some(log) => format!("error: {module} (from {src}) {}\n  build log: {}\n", self.failed_how(&[module]), log.display()),
                // what's there now isn't the dist the snapshot pins (a directory that moved
                // on to another version)
                None if self.frozen.get() => format!("error: {module} (from {src}) isn't the build cpanfile.snapshot pins, so it can't be installed with --frozen. Run `bead install` without --frozen to update the snapshot, and commit it\n"),
                None => format!("error: {module} (from {src}) didn't install\n"),
            };
        }
        if let Some(e) = self.explain_perl_refused(module) {
            return e;
        }
        let req = Requirement::parse(req).unwrap_or_default();
        // the main CLI's --frozen: the snapshot says which release it is; no index is asked
        // to explain it (PER-239)
        if self.frozen.get() && self.index_set().is_some() {
            let Some(name) = self.snapshot().ok().flatten().and_then(|s| s.find_module(module).map(|d| d.name.clone())) else {
                return format!("error: {module} isn't in cpanfile.snapshot, and --frozen installs only what it pins\n");
            };
            if let Some(deps) = self.bailed.borrow().get(&name) {
                let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                    return e;
                }
                return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
            }
            return match self.build_failure.borrow().as_ref() {
                Some(log) => format!("error: {name} (for {module}) {}\n  build log: {}\n", self.failed_how(&[module, &name]), log.display()),
                None => format!("error: {name} (for {module}) didn't install\n"),
            };
        }
        // --cached and mirror-only: the mirror is the only source the Picker lists;
        // explaining must not go elsewhere
        let latest = self.lookups().latest(module);
        let sources = self.sources();
        match latest {
            None if self.ctx.cached => format!("error: {module} isn't in vendor/cache (bead install --cached)\n"),
            // a mirror that couldn't be reached isn't "not on CPAN"
            None if let Some(errors) = self.lookup_failure(module) => {
                let list: String = errors.iter().map(|e| format!("  {e}\n")).collect();
                // the main CLI: an index that can't be read fails the lookup (PER-239)
                let why = if self.index_set().is_some() { "an index it may be on can't be read" } else { "no source could be reached" };
                format!("error: {module} couldn't be looked up: {why}\n{list}")
            }
            None if self.index_set().is_some() => format!("error: {module} isn't on {}\n", self.looked_in(module)),
            // Carton's PERL_CARTON_MIRROR: CPAN's index comes after it
            None if self.carton_cpan_fallback() => format!("error: {module} isn't on the project's mirror or CPAN\n"),
            None if sources.mode != crate::sources::Mode::Normal => format!("error: {module} isn't on the project's mirror, and {}: CPAN wasn't asked\n", sources.why()),
            None => format!("error: {module} isn't on CPAN{}\n", if mirror.is_some() { " or the project's mirror" } else { "" }),
            Some((f, public)) => {
                let v = f.version.clone().filter(|v| v != "undef").unwrap_or_else(|| "0".into());
                if req.accepts_str(&v) || req.is_any() {
                    let path = crate::dist::expand_pause_path(&f.distfile);
                    let name = crate::dist::DistnameInfo::new(&path).distvname;
                    // too new, or not dated though on public CPAN (PER-202)
                    let held = |date: Option<u64>| date.map_or(public, |d| self.ctx.settings.cooldown().too_new(d));
                    if self.ctx.settings.cooldown().applies(module, Some(&crate::cooldown::dist_name(&f.distfile)))
                        && held(crate::cooldown::release_date(&self.http, &cache_dir(), &path, public))
                        && crate::cooldown::older_release(self.ctx.settings.cooldown(), &self.http, &cache_dir(), module, Some(&req.as_string()), &v).is_none()
                    {
                        return format!(
                            "error: no release of {module} satisfies {} and is older than the cooldown ({}); the latest, {v}, is too new\n",
                            show_req(&req.as_string()),
                            self.ctx.settings.cooldown().human()
                        );
                    }
                    // it wasn't built because what it needs failed: that's above, not its own build
                    if let Some(deps) = self.bailed.borrow().get(&name) {
                        let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                        if let Some(e) = self.explain_frozen_unpinned(&name, &deps) {
                            return e;
                        }
                        return format!("error: {name} (for {module}) wasn't built: what it needs failed ({})\n", deps.join(", "));
                    }
                    match self.build_failure.borrow().as_ref() {
                        Some(log) => format!("error: {name} (for {module}) {}\n  build log: {}\n", self.failed_how(&[module, &name]), log.display()),
                        None => format!("error: {name} (for {module}) didn't install\n"),
                    }
                } else if self.ctx.cached {
                    // vendor/cache has only what `bead package` copied: not CPAN's latest
                    format!(
                        "error: vendor/cache has {module} {v}, which doesn't satisfy {} (run `bead package` where the project installs, to add the release it needs)\n",
                        show_req(&req.as_string())
                    )
                } else if let Some(name) = self.owning_index(module) {
                    format!("error: no release of {module} on the index {name} satisfies {} (it has {v}): that index lists {module}, so no later index or CPAN is asked for it\n", show_req(&req.as_string()))
                } else {
                    format!("error: no release of {module} satisfies {} (the latest is {v})\n", show_req(&req.as_string()))
                }
            }
        }
    }

    /// The modules of `deps` that --frozen couldn't install because cpanfile.snapshot doesn't
    /// pin them (Carton #252): a dist asked for them only when it was configured (a dynamic
    /// prerequisite), so the snapshot made without that never got them
    fn frozen_unpinned(&self, deps: &[&str]) -> Vec<String> {
        if !self.frozen.get() {
            return vec![];
        }
        let Ok(Some(snapshot)) = self.snapshot() else { return vec![] };
        deps.iter().filter(|d| snapshot.find_module(d).is_none() && !self.core().contains_key(**d)).map(|d| d.to_string()).collect()
    }

    /// The main CLI's error for `dist`, which stopped because --frozen couldn't install
    /// what it asked for when it was configured
    fn explain_frozen_unpinned(&self, dist: &str, deps: &[&str]) -> Option<String> {
        let unpinned = self.frozen_unpinned(deps);
        let (is, they, it) = if unpinned.len() > 1 { ("aren't", "they", "them") } else if unpinned.is_empty() { return None } else { ("isn't", "it", "it") };
        Some(format!(
            "error: {} (required by {dist}) {is} in cpanfile.snapshot, so {they} can't be installed with --frozen: {dist} asks for {it} when it's configured here, and didn't where the snapshot was made. Run `bead install` without --frozen to add {it}, and commit the snapshot\n",
            unpinned.join(", ")
        ))
    }

    /// The main CLI: `module` wasn't built because no release in the range asked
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
            if is_main_cli() {
                bail!("bead install --frozen installs cpanfile.snapshot, and there's none here. Run `bead install` first, and commit the snapshot\n");
            }
            bail!("{p} install --frozen needs cpanfile.snapshot. Run `{p} install` first.\n", p = self.prog());
        }
        match snapshot {
            Some(s) => self.update_dependencies(self.requirements()?, Some(&s)),
            None => {
                if !is_main_cli() {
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
        // its names were looked up before the lock (`check_add`)
        let a = parse_add(args, &path)?;
        // the command line's -i / --default-index go into bead.toml: `bead add`'s alone
        self.add_specs(a, true)
    }

    /// The main CLI's `bead add`: its arguments parsed and each module's name looked up, by
    /// an App of its own (this one reads the cpanfile after the edit)
    fn check_add(&self, args: &[String]) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        let a = parse_add(args, &path)?;
        App::new(false, self.ctx.clone()).check_add_names(&a.specs)
    }

    /// `bead add`'s edit and install, for the specs given (`bead audit --fix` widens ranges
    /// with it). `save_indexes`: the command line's indexes are saved to bead.toml.
    pub(super) fn add_specs(&self, a: AddArgs, save_indexes: bool) -> Result<()> {
        let path = self.cpanfile_path();
        let path = if path.exists() { path } else { cwd().join("cpanfile") };
        let AddArgs { phase, specs, guessed } = a;
        let old = read_cpanfile(&path)?;
        let old_text = old.as_ref().map_or("", |o| o.text.as_str());
        let adds: Vec<(String, crate::cpanfile_edit::Spec)> = specs.iter().map(|s| (phase.clone(), s.clone())).collect();
        let text = crate::cpanfile_edit::edit(&path, old_text, &self.edit_perl()?.path, &adds, &[]).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = specs.iter().map(|s| crate::cpanfile_edit::Change::Add { phase: phase.clone(), spec: s.clone() }).collect();
        self.verify_edit(&path, old.as_ref().map_or("", |o| o.text.as_str()), &text, &changes, "add")?;
        // the main CLI: a module the section requires already is a change of its requirement
        let before = if is_main_cli() && old.is_some() { CpanFile::load(&path, Some(&self.edit_perl()?.path)).ok() } else { None };
        for s in &specs {
            let v = s.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
            let from = s.opts.first().map(|(_, v)| format!(" from {}", crate::log::redact_uri(v))).unwrap_or_default();
            let had = before.as_ref().and_then(|cf| cf.prereqs.get(&phase, "requires")?.get(&s.module).cloned());
            if let Some(had) = had {
                crate::event::say(&format!("Changing {}'s requirement: {} -> {}{from}", s.module, requirement_shown(&had), requirement_shown(s.version.as_deref().unwrap_or("0"))));
            } else if is_main_cli() {
                crate::event::say(&format!("Adding {}{v}{from} to {}", s.module, path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
            } else {
                println!("---> Adding {}{v}{from} to {}", s.module, path.display());
            }
        }
        if is_main_cli() && matches!(phase.as_str(), "build" | "configure") {
            let them = if specs.len() == 1 { "it" } else { "them" };
            crate::event::say(&format!("A project install uses only runtime, test and develop requirements, so it doesn't install {them}: {phase} requirements are for a dist's own build"));
        }
        let toml = if is_main_cli() && save_indexes { self.saved_indexes()? } else { None };
        let res = self.edit_and_install_with(&path, old, &text, toml);
        if res.is_err() {
            // a source that didn't download isn't about the name (PER-164)
            let fetch = |m: &str| self.fetch_failed.borrow().contains_key(m) || self.unreachable.borrow().contains_key(m);
            for (m, src) in guessed.iter().filter(|(m, _)| !fetch(m)) {
                eprintln!("! {m} was guessed from {src}'s name; if the dist's main module is another, name it: bead add Its::Module={src}");
            }
        }
        res
    }

    /// The main CLI's `bead add`: each module named without a source is looked up before the
    /// cpanfile is touched (by an App that's thrown away after: what it reads is from before
    /// the edit), and one no index has fails the add with nothing written. An index that
    /// couldn't be read isn't a miss: the install says so.
    pub(super) fn check_add_names(&self, specs: &[crate::cpanfile_edit::Spec]) -> Result<()> {
        if !is_main_cli() {
            return Ok(());
        }
        let mut errors = String::new();
        for s in specs.iter().filter(|s| s.opts.is_empty()) {
            let m = s.module.as_str();
            if m == "perl" || self.core().contains_key(m) || self.lookup_failure(m).is_some() || self.lookups().has_release(m, s.version.as_deref()) {
                continue;
            }
            errors.push_str(&self.explain_missing(m, "0", self.mirror().as_deref()));
        }
        if errors.is_empty() { Ok(()) } else { Err(anyhow!("{errors}")) }
    }

    /// The cpanfile line for a `bead add` SOURCE (PER-82), and whether its module name is a
    /// guess from a file or repo name (rather than named, or read from the dist's META).
    fn source_spec(cpanfile: &Path, named: Option<String>, src: &str, source: crate::cpanfile_edit::Source, git_ref: Option<&str>) -> Result<(crate::cpanfile_edit::Spec, bool)> {
        use crate::cpanfile_edit::Source;
        let from_dist = |name: &str| -> Option<String> {
            let d = crate::dist::DistnameInfo::new(name);
            let m = d.dist.replace('-', "::");
            crate::module_name::is_package(&m).then_some(m)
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
                (opts, crate::module_name::is_package(&m).then_some(m), true)
            }
        };
        let (module, guess) = match named {
            Some(m) => (m, false),
            None => (found.ok_or_else(|| anyhow!("Can't tell which module {src} provides: name it, as in bead add Foo::Bar={src}\n"))?, guess),
        };
        Ok((crate::cpanfile_edit::Spec { module, version: None, opts, keep_source: false }, guess))
    }

    /// `remove MODULE...`: drop their requires lines from the cpanfile, then install.
    fn cmd_remove(&self, args: &[String]) -> Result<()> {
        if is_main_cli()
            && let Some(o) = args.iter().find(|a| a.starts_with('-'))
        {
            return Err(unknown_option("remove", o));
        }
        if args.is_empty() || args.iter().any(|a| a.starts_with('-')) {
            bail!("Usage: {} remove {}\n", self.prog(), if is_main_cli() { "MODULE..." } else { "Module..." });
        }
        let path = self.cpanfile_path();
        let old = read_cpanfile(&path)?.ok_or_else(|| anyhow!("Can't read {}: no such file\n", path.display()))?;
        let text = crate::cpanfile_edit::edit(&path, &old.text, &self.edit_perl()?.path, &[], args).map_err(|e| anyhow!("{e}\n"))?;
        let changes: Vec<_> = args.iter().map(|m| crate::cpanfile_edit::Change::Remove(m.clone())).collect();
        self.verify_edit(&path, &old.text, &text, &changes, "remove")?;
        for m in args {
            if is_main_cli() {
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
            .map_err(|e| anyhow!("{}{}\nbead {cmd} left {name} as it is; edit it by hand, then run bead install.\n", e.trim_end_matches('.'), crate::full_stop()))
    }

    /// The perl that reads the cpanfile for an edit: the project's, found without exiting
    fn edit_perl(&self) -> Result<&Perl> {
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        Ok(self.perl())
    }

    /// `bead add -i URL`: the bead.toml that saves the command line's indexes as `[[index]]`
    /// entries, as uv's `add --index` does (PER-239): its path, the bytes it had (None: no
    /// file) and its new text. None when it has them all.
    fn saved_indexes(&self) -> Result<Option<SavedToml>> {
        let urls = crate::indexes::cli_list();
        let Some(config) = self.ctx.toml().filter(|_| !urls.is_empty()) else { return Ok(None) };
        let path = config.path.clone();
        let old = match std::fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => bail!("{}: {e}\n", path.display()),
        };
        let text = old.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
        // the cpanfile as it is before the add (not kept: the install reads the edited one)
        let cpanfile = self.cpanfile_path();
        let cf = match cpanfile.is_file() {
            true => {
                let mut cf = CpanFile::load(&cpanfile, Some(&self.edit_perl()?.path))?;
                cf.absolute_mirrors(&cpanfile)?;
                Some(cf)
            }
            false => None,
        };
        let mirrors = cf.as_ref().map(|c| c.mirrors.clone()).unwrap_or_default();
        let Some(new) = crate::indexes::toml_with_indexes(&text, &urls, config, &mirrors).map_err(|e| anyhow!("{e}\n"))? else { return Ok(None) };
        crate::bead_toml::parse(&path, &new).map_err(|e| anyhow!("bead add -i would leave {} broken, so it's left as it is: {e}\n", path.display()))?;
        // bead.toml's indexes are asked after the cpanfile's mirror lines
        if crate::indexes::for_run(cf.as_ref(), None).is_ok_and(|s| s.searched().any(|i| i.from == "cpanfile")) {
            eprintln!("! {} lists its indexes after the cpanfile's mirror lines: where both have a module, the cpanfile's wins on the next run", path.display());
        }
        crate::event::say(&format!("Adding the index{} {} to {}", if urls.len() == 1 { "" } else { "es" }, urls.iter().map(|u| crate::log::redact_uri(u)).collect::<Vec<_>>().join(", "), path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
        Ok(Some((path, old, new)))
    }

    fn edit_and_install(&self, path: &Path, old: Option<CpanfileText>, new: &str) -> Result<()> {
        self.edit_and_install_with(path, old, new, None)
    }

    /// Write the cpanfile (and `toml`: bead.toml's path, old bytes, new text), then
    /// install; both are put back as they were if either write or the install fails
    fn edit_and_install_with(&self, path: &Path, old: Option<CpanfileText>, new: &str, toml: Option<SavedToml>) -> Result<()> {
        let bytes = match &old {
            Some(o) => o.encode(new).ok_or_else(|| anyhow!("{} isn't UTF-8, and the edit adds characters Latin-1 can't hold; not changing it\n", path.display()))?,
            None => new.as_bytes().to_vec(),
        };
        // what can exit or fail outside the install's Result is settled before the edit, so
        // a failure never leaves the edited cpanfile behind (PER-116)
        let _ = self.ctx.settings.cooldown().secs();
        if self.perl.get().is_none() {
            let _ = self.perl.set(Perl::find_in(None, Some(&self.ctx)).map_err(|e| anyhow!("{e:#}\n"))?);
        }
        // an interrupt is a failure too (the signal handler ends bead, so it restores)
        let mut files: Vec<(&Path, Option<&[u8]>)> = vec![(path, old.as_ref().map(|o| o.bytes.as_slice()))];
        if let Some((p, b, _)) = &toml {
            files.push((p.as_path(), b.as_deref()));
        }
        let guard = crate::runner::restore_on_signal(&files);
        let restore = |toml_written: bool| -> Result<()> {
            match &old {
                Some(o) => std::fs::write(path, &o.bytes)?,
                None => std::fs::remove_file(path)?,
            }
            CpanFile::forget(path);
            eprintln!("! Restored {}", path.display());
            if toml_written && let Some((p, b, _)) = &toml {
                match b {
                    Some(b) => std::fs::write(p, b)?,
                    None => std::fs::remove_file(p)?,
                }
                eprintln!("! Restored {}", p.display());
            }
            Ok(())
        };
        std::fs::write(path, &bytes)?;
        CpanFile::forget(path);
        if let Some((p, _, text)) = &toml
            && let Err(e) = crate::atomic::write_atomic(p, text, false)
        {
            drop(guard);
            restore(false)?;
            bail!("{}: {e}\n", p.display());
        }
        // the edited files' indexes are checked before the install reads them, which would
        // exit on a bad one without restoring them
        if is_main_cli() && !self.ctx.cached {
            let check = || -> Result<(), String> {
                let mut cf = CpanFile::load(path, Some(&self.perl().path)).map_err(|e| e.to_string())?;
                cf.absolute_mirrors(path).map_err(|e| e.to_string())?;
                let edited = match &toml {
                    Some((p, _, text)) => Some(crate::bead_toml::parse(p, text)?),
                    None => None,
                };
                crate::indexes::for_run(Some(&cf), edited.as_ref().or(self.ctx.toml())).map(|_| ())
            };
            if let Err(e) = check() {
                drop(guard);
                restore(toml.is_some())?;
                bail!("{}\n", e.trim_end());
            }
        }
        let res = self.cmd_install(&[]);
        drop(guard);
        if res.is_err() {
            restore(true)?;
        }
        res
    }

    fn cmd_update(&self, args: &[String]) -> Result<()> {
        if is_main_cli()
            && let Some(o) = args.iter().find(|a| a.starts_with('-'))
        {
            return Err(unknown_option("update", o));
        }
        let snapshot = self.snapshot()?.ok_or_else(|| {
            if is_main_cli() { anyhow!("There's no cpanfile.snapshot to update yet: run `bead install` first\n") } else { anyhow!("Can't run carmel update without snapshot. Run `carmel install` first.\n") }
        })?;
        if !is_main_cli() {
            println!("---> Checking updates...");
        }
        self.full_update.set(args.is_empty());
        self.update_or_install(Some(&snapshot), args)?;
        if is_main_cli() && crate::audit::passive_enabled() {
            match self.advisory_data(crate::audit::Fetch::Refresh) {
                Ok(data) => self.report_advisories(&data, &snapshot),
                Err(e) => eprintln!("! Can't check advisories: {e:#}"),
            }
        }
        Ok(())
    }

    fn update_or_install(&self, snapshot: Option<&Snapshot>, args: &[String]) -> Result<()> {
        // an update asks the git sources it updates for their ref's commit again (PER-237)
        if snapshot.is_some() {
            *self.git_refresh.borrow_mut() = if args.is_empty() {
                GitRefresh::All
            } else {
                let mut names: HashSet<String> = HashSet::new();
                for a in args {
                    let m = a.split_once('@').map_or(a.as_str(), |(m, _)| m);
                    names.insert(m.to_string());
                    if let Some(d) = snapshot.and_then(|s| s.find_module(m)) {
                        names.insert(d.name.clone());
                    }
                }
                GitRefresh::Named(names)
            };
        }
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
                None if !self.is_carmel() => requirements.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from),
                _ => None,
            };
            // the newest release on CPAN (or the project's mirror) that fits, and that the
            // cooldown and the perl ceiling allow
            let found = self.lookups().newest(module, version.as_deref().or(range.as_deref()), &mut |line| say_or_print(line));
            let Ok(found) = found else {
                // no release it allows is known to run on the perl ceiling: the requirement
                // stays as asked, and the engine or the check after the build says why
                let unfit = matches!(found, Err(crate::resolve::picker::Unfit::Perl));
                // mirror-only or --cached: CPAN wasn't asked, so it's not "on CPAN" (PER-155)
                let sources = self.sources();
                let place = match (self.index_set().is_some(), self.mirror().filter(|_| sources.mode != crate::sources::Mode::Normal)) {
                    (true, _) => match self.owning_index(module) {
                        Some(name) => format!("on the index {name}, which lists {module}, so no later index or CPAN is asked for it"),
                        None => format!("on {}", self.looked_in(module)),
                    },
                    (false, Some(m)) if self.carton_cpan_fallback() => format!("on the mirror {} or CPAN", crate::log::redact_uri(&m)),
                    (false, Some(m)) => format!("on the mirror {}, and {}: CPAN wasn't asked", crate::log::redact_uri(&m), sources.why()),
                    (false, None) => "on CPAN".to_string(),
                };
                if let Err(crate::resolve::picker::Unfit::Unreachable(e)) = &found {
                    bail!("Can't look {module} up: {e}\n");
                }
                if let Some(v) = version {
                    bail!("Can't find {module} ({v}) {place}\n");
                }
                if !is_main_cli() && !unfit {
                    eprintln!("Can't find {module} {place}");
                }
                return Ok(());
            };
            let distvname = |distfile: &str| crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(distfile)).distvname;
            let found_dist = distvname(&found.distfile);
            if is_perl_dist(&found_dist) {
                return Ok(());
            }
            let pinned = snapshot.and_then(|s| s.find_module(module));
            // the index the module is pinned to (PER-239): it owns the module's release, so a
            // package of that release is looked up there too, in a full update as well
            let pin = self.index_set().and_then(|set| set.pin(module)).cloned();
            let pin_url = pin.as_ref().map(|i| i.url.clone());
            if version.is_none() && (in_args || pin_url.is_some()) {
                // a named module the snapshot has at the newest release it can take: say so,
                // rather than finishing with no change listed (Carton #218)
                if pinned.is_some_and(|d| d.name == found_dist) {
                    if in_args && is_main_cli() {
                        let within = range.as_deref().map(|r| format!(" the cpanfile's {r} allows")).unwrap_or_default();
                        crate::event::say(&format!("{module} is up to date: {found_dist} is the newest release{within}"));
                    }
                    return Ok(());
                }
                // a module with no version of its own (Data::Printer::Common): no requirement
                // on it rules the snapshot's release out, so require a package of the newer
                // release that has one, the dist's main package first (Carton #218)
                if found.version.as_deref().is_none_or(|v| v == "undef")
                    && let Some(d) = pinned
                {
                    let main = d.name.rsplit_once('-').map(|(n, _)| n.replace('-', "::")).unwrap_or_default();
                    let mut packages: Vec<&String> = d.provides.keys().filter(|p| **p != module).collect();
                    packages.sort_by_key(|p| **p != main);
                    let newer = packages.into_iter().find_map(|p| {
                        let f = match &pin_url {
                            // the release the pinned index lists, on that index
                            Some(u) => self.lookups().index(u).ok()?.lookup(p)?,
                            None => self.lookups().newest(p, None, &mut |_| {}).ok()?,
                        };
                        let v = f.version.filter(|v| v != "undef" && distvname(&f.distfile) == found_dist)?;
                        Some((p.clone(), v))
                    });
                    match newer {
                        Some((p, v)) => {
                            requirements.try_add(&p, &v).map_err(|e| anyhow!("The update for {module} ({found_dist}) conflicts with version required in cpanfile for {p}: {}\n", strip_illegal(&e)))?;
                            // the pinned index owns the release: the package comes from it too
                            if let Some(i) = pin {
                                self.update_pins.borrow_mut().entry(p).or_insert(i);
                            }
                        }
                        None if is_main_cli() => crate::event::say(&format!("{module} stays at {}: it has no version, and no package of {found_dist} has one to update to", d.name)),
                        None => {}
                    }
                    return Ok(());
                }
            }
            // another package of the newest release that a requirement rules out (URI ==
            // 1.76, with URI::Escape reached through Plack: URI-5.40 is URI::Escape's newest):
            // no floor, which would ask for that release; the walk and the engine take the
            // release of the dist that fits
            if version.is_none()
                && requirements.map.iter().any(|(p, want)| {
                    p != module
                        && !want.is_empty()
                        && want != "0"
                        && self.lookups().latest(p).is_some_and(|(f, _)| f.distfile == found.distfile && f.version.as_deref().is_some_and(|v| v != "undef" && !requirements.accepts_module(p, v)))
                })
            {
                return Ok(());
            }
            let dist_version = found.version.unwrap_or_else(|| "0".into());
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
                        // a package the dist provides that's pinned to an index: that index has
                        // its releases, whichever package names them (PER-239)
                        let pinned = self.index_set().and_then(|set| a.provides().keys().find(|p| set.pin(p).is_some()).cloned());
                        checks.push(pinned.unwrap_or_else(|| a.package().to_string()));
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
                None => !self.is_carmel(),
                Some(_) => is_main_cli(),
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
            if ceiling || self.ctx.settings.cooldown().active() {
                let lookups = self.lookups();
                let wanted = |m: &str, f: &crate::index::Found| ceiling || self.ctx.settings.cooldown().applies(m, Some(&crate::cooldown::dist_name(&f.distfile)));
                let paths: std::collections::BTreeSet<String> = match self.index_set() {
                    // the main CLI's indexes: each module's latest, from the index that has it (PER-239)
                    Some(_) => checks.iter().filter_map(|m| lookups.latest(m).map(|(f, _)| f).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect(),
                    // the mirrors: the first index that loads, for them all
                    None => {
                        let index = lookups.mirrors.iter().find_map(|m| lookups.mirror_index(m).ok());
                        checks.iter().filter_map(|m| index.as_ref()?.lookup(m).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect()
                    }
                };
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
        let local = std::path::absolute("local")?;
        if let Some(dir) = self.carton.as_ref().map(|c| &c.install_path).or(self.ctx.rollout_local.then_some(&local)) {
            self.check_rollout_owner(dir)?;
            check_rollout_target(dir)?;
        }
        let graph = self.install(root, snapshot)?;
        crate::trace::mark(|| "resolved".into());
        let repo = self.repo();
        let arts: Vec<&Artifact> = graph.paths().iter().filter_map(|p| repo.by_path(p)).collect();
        // the main CLI's pure-Perl install: a build of it that compiled XS anyway, built now
        // or reused, is said, and installs as it is
        if is_main_cli() && self.ctx.pure_perl().on {
            crate::store::warn_compiled(&arts, self.perl().cfg("dlext"));
        }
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
        if !is_main_cli() {
            self.dump_bootstrap(&runtime)?;
            crate::trace::mark(|| "MySetup written".into());
        }
        // --frozen lists no changes: the snapshot before is only needed without it
        let before_snapshot = if self.frozen.get() { None } else { self.snapshot().ok().flatten() };
        let before = snapshot_dist_keys(before_snapshot.as_ref());
        let after_snapshot = if self.frozen.get() {
            // the lock is the input; check it, don't rewrite it
            self.check_integrity_only(&arts, snapshot)?;
            None
        } else {
            Some(self.stage_snapshot(&arts, &mut publication)?)
        };
        if is_main_cli() && !self.frozen.get() {
            // what this run adds to the snapshot, or moves to another release: a pin from
            // before stays quiet, so a no-op install doesn't repeat it
            let had: HashSet<&str> = before.iter().map(|(d, _)| d.as_str()).collect();
            note_dev_releases(&graph, |name| !had.contains(name));
        }
        // the main CLI's summary, said once the rollout into local/ and the snapshot
        // are done, so a failed rollout doesn't follow "Installed N dists" (PER-206)
        let mut summary = None;
        if is_main_cli() {
            // after the snapshot: env.json records its hash (PER-136)
            self.stage_env(&runtime, &mut publication)?;
            // what the snapshot now holds (test pins kept, PER-75); --frozen leaves it as it
            // was, so there's no change to list (a dist the cpanfile dropped just isn't installed)
            let changes = if self.frozen.get() {
                vec![]
            } else {
                let mut after = snapshot_dist_keys(after_snapshot.as_ref());
                after.sort();
                // the dists of the cpanfile's own requirements, before and after
                let direct: HashSet<String> = self
                    .requirements()?
                    .map
                    .keys()
                    .flat_map(|m| [&before_snapshot, &after_snapshot].into_iter().flatten().filter_map(move |s| s.find_module(m).map(|d| d.name.clone())))
                    .collect();
                let mut changes = dist_changes(&before, &after, &direct);
                self.mark_unselected_features(&graph, &mut changes)?;
                changes
            };
            let built = self.built.get();
            summary = Some((arts.len(), runtime.len(), built, changes));
        }
        let runtime: Vec<PathBuf> = runtime.iter().map(|a| a.path.clone()).collect();
        drop(repo);
        // the main CLI copies the runtime phase only, unless --with-test / --with-develop
        let runtime = if is_main_cli() { self.deploy_set(&graph)? } else { runtime };
        // local/ was rolled out before; for the main CLI, from this cpanfile (another
        // cpanfile's stays as it is)
        let sync_local = if is_main_cli() {
            let p = self.ctx.project();
            p.default && Path::new("local/.carmel").exists() || rolled_out_for(&p, &local)
        } else {
            Path::new("local/.carmel").exists()
        };
        if self.ctx.rollout_local {
            self.rollout_into(local, &runtime, false)?;
        } else if sync_local {
            // local/ was rolled out before: keep it in sync (Carmel #93)
            if !is_main_cli() {
                println!("---> Updating the rolled out local/");
            }
            self.rollout_into(local, &runtime, false)?;
        }
        publication.publish()?;
        crate::trace::mark(|| "snapshot and env.json written".into());
        if let Some((dists, runtime, built, changes)) = summary {
            // the rollout's time counts
            let secs = self.started.elapsed().as_secs_f64();
            self.report(&crate::event::Event::Summary { dists, runtime, built, secs, changes: &changes, pure_perl: self.ctx.pure_perl().on });
        }
        self.report_copied();
        Ok(())
    }

    /// The main CLI's install summary: a dist added or changed in the snapshot only for a
    /// cpanfile feature the install didn't select (so not on @INC) says which, as
    /// `+ Cpanel-JSON-XS 4.86 (feature json, not selected)`
    fn mark_unselected_features(&self, graph: &ResolvedGraph, changes: &mut [crate::event::Change]) -> Result<()> {
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        if left_out.is_empty() || changes.is_empty() {
            return Ok(());
        }
        let on_inc: HashSet<PathBuf> = self.runtime_set(graph)?.into_iter().collect();
        for f in &left_out {
            let others: Vec<String> = left_out.iter().filter(|n| *n != f).cloned().collect();
            let reqs = self.requirements_without(&[], &others)?;
            for p in graph.runtime_closure(|m| reqs.map.contains_key(m)).into_iter().filter(|p| !on_inc.contains(p)) {
                let Some(file) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
                let (name, _) = split_distvname(&file);
                if let Some(c) = changes.iter_mut().find(|c| c.name == name && c.new.is_some() && c.feature.is_none()) {
                    c.feature = Some(f.clone());
                }
            }
        }
        Ok(())
    }

    /// The main CLI's "Copied N dists into local/" a rollout held back
    fn report_copied(&self) {
        if let Some((into, done)) = self.copied.borrow_mut().take() {
            self.report(&crate::event::Event::RolledOut { into: &into, dists: &done, lines: crate::event::RolloutLines::Count });
        }
    }

    fn install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        let graph = self.resolve_and_build(root, snapshot, false)?;
        {
            // before anything is written (MySetup, snapshot, local/)
            let arts: Vec<&Artifact> = graph.artifacts().map(|(a, _)| a).collect();
            self.locked_hashes(&arts)?;
        }
        let n = self.requirements()?.map.keys().filter(|m| m.as_str() != "perl").count();
        if self.is_carmel() {
            println!("---> Complete! {} cpanfile dependencies. {} modules installed.", n, graph.rec.nodes.len());
        }
        Ok(graph)
    }

    /// Resolve `root` to a graph of builds: one run of the resolver, which walks the
    /// requirements over its sources (the engine's picks so far, the snapshot, the cpanfile's
    /// pins, the artifact repository) and hands what no build satisfies to the engine, which
    /// picks releases from the rest (the snapshot's pins, the mirrors, MetaDB, MetaCPAN) and
    /// builds them, seeing every requirement and pick of the walk. The walk then goes on
    /// through the new builds, and asks again for what they need that isn't built, until
    /// nothing is missing or the engine couldn't build what it was asked for.
    /// `test_deps`: the extra requirements `carmel test-deps` puts on @INC (no "latest"
    /// floor, no Using lines).
    fn resolve_and_build(&self, mut root: Requirements, snapshot: Option<&Snapshot>, test_deps: bool) -> Result<ResolvedGraph> {
        self.resolve_git_pins()?;
        if !test_deps {
            self.check_vendor_cache(snapshot, &root)?;
        }
        let mirror = self.mirror();
        // what keeps out the releases that need a newer perl than the cpanfile's requires
        // 'perl', added as the walks find them (PER-35), and the modules they narrow
        // and, for `bead run --with` in a project, the project's versions, which it keeps
        let mut constraints: Vec<Constraint> = self.ctx.locked.as_ref().map(|l| l.constraints()).unwrap_or_default();
        let mut deferred: HashSet<String> = HashSet::new();
        let mut builder: Option<Builder> = None;
        // what the engine built or reused so far: its picks
        let mut picked: Option<HashSet<PathBuf>> = None;
        // what the engine was already asked for: (module, requirement)
        let mut asked: HashSet<(String, String)> = HashSet::new();
        if let Some(s) = snapshot {
            self.repo().preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        // one list of sources for the run: the walk asks it for builds, the engine's tasks
        // for the releases of what's missing
        let picker = self.picker(snapshot, mirror.as_deref(), false, !test_deps);
        loop {
            let (artifacts, missing, using, graph, merged, pins) = {
                let mut merged = root.clone();
                let mut missing = Requirements::default();
                let mut artifacts = vec![];
                let mut using = vec![];
                let repo = self.repo();
                // new requirements (all of them, without a snapshot) resolve to the latest (Carmel #65)
                let mut resolver = self.resolver(&repo, snapshot);
                resolver.picked = picked.as_ref();
                resolver.deferred = deferred.clone();
                resolver.constraints = constraints.clone();
                resolver.picker = &picker;
                resolver.latest = self.prefer_latest.get() && !self.frozen.get() && !test_deps;
                resolver.resolve(
                    &mut merged,
                    &mut |a, _| {
                        using.push(format!("Using {} ({})", a.package(), a.version_str()));
                        artifacts.push(a.path.clone());
                    },
                    &mut |m, v, _| missing.add(m, v),
                )?;
                let pins = resolver.unbuilt_pins.take();
                let rec = resolver.graph.into_inner();
                (artifacts, missing, using, ResolvedGraph { repo: repo.clone(), rec }, merged, pins)
            };
            if missing.map.is_empty() && !test_deps && !self.frozen.get() && self.narrow_for_perl(&artifacts, &graph.rec, &mut root, &mut constraints, &mut deferred)? {
                // walked again with the new constraints: the engine picks the narrowed
                // modules, as it knows what's on CPAN, where the artifact repository may have
                // no older release at all
                continue;
            }
            if missing.map.is_empty() {
                // Carmel's; Carton never printed them
                if self.is_carmel() && !test_deps {
                    for l in &using {
                        println!("{l}");
                    }
                }
                return Ok(graph);
            }
            let keys: Vec<String> = missing.map.keys().cloned().collect();
            // what the engine hasn't been asked for yet; when there's none, it couldn't build
            // what's missing
            let new: Requirements = Requirements { map: missing.map.iter().filter(|(m, v)| !asked.contains(&((*m).clone(), (*v).clone()))).map(|(m, v)| (m.clone(), v.clone())).collect() };
            let stalled = new.map.is_empty();
            if test_deps {
                if stalled {
                    bail!("! Couldn't build test dependencies: {}\n{}", keys.join(", "), self.unexplained_fetch_failures(&Requirements::default()).concat());
                }
                println!("{}Building test dependencies: {}", if is_main_cli() { "" } else { "---> " }, keys.join(", "));
            } else if self.frozen.get()
                && let Some(s) = snapshot
            {
                let new: Vec<&str> = keys.iter().map(String::as_str).filter(|m| s.find_module(m).is_none()).collect();
                if !new.is_empty() {
                    if is_main_cli() {
                        bail!("{} not in cpanfile.snapshot, and --frozen installs only what it pins. Run `bead install` without --frozen to update the snapshot\n", new.join(", "));
                    }
                    bail!("{} not in cpanfile.snapshot (install --frozen). Run `{} install` to update the snapshot.\n", new.join(", "), self.prog());
                }
            }
            if !test_deps && stalled && is_main_cli() {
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
                // a dependency the engine found whose archive didn't download (the walk's
                // missing modules say only that what they need failed): its cause, once
                lines.extend(self.unexplained_fetch_failures(&missing));
                lines.sort_by_key(|l| {
                    if l.contains(" wasn't built: ") {
                        2
                    } else if l.contains(" failed to build\n") || l.contains(" didn't install\n") || l.contains(": its tests failed") {
                        1
                    } else {
                        0
                    }
                });
                bail!("{}", lines.concat());
            }
            if !test_deps && stalled {
                let list = missing.map.iter().map(|(m, v)| format!("{} => {}", m, if v.is_empty() { "0" } else { v })).collect::<Vec<_>>().join(", ");
                let mut hints: String = missing.map.keys().filter_map(|m| crate::module_name::source_as_name_hint(m)).collect();
                // --deployment (--frozen) and a dist that asks, when it's configured, for a
                // module the snapshot doesn't pin (Carton #252)
                for (dist, deps) in self.bailed.borrow().iter() {
                    let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                    let unpinned = self.frozen_unpinned(&deps);
                    if !unpinned.is_empty() {
                        let flag = if self.carton.is_some() { "--deployment" } else { "--frozen" };
                        let (is, it) = if unpinned.len() > 1 { ("aren't", "them") } else { ("isn't", "it") };
                        hints.push_str(&format!(
                            "{} (required by {dist}) {is} in cpanfile.snapshot, and {flag} doesn't add {it}: {dist} asks for {it} when it's configured here, and didn't where the snapshot was made. Run `{} install` to update the snapshot.\n",
                            unpinned.join(", "),
                            self.prog()
                        ));
                    }
                }
                let log = self.build_failure.borrow().clone();
                // Carton has no artifacts: what Carmel says about them isn't Carton's
                if self.carton.is_some() {
                    match log {
                        Some(log) => bail!("Installing {list} failed. See {} for details.\n{hints}", log.display()),
                        None => bail!("Couldn't install {list}.\n{hints}"),
                    }
                }
                if let Some(log) = log {
                    bail!("Can't find an artifact for {list}\nInstalling them failed. See {} for details.\n{hints}", log.display());
                }
                bail!(
                    "Can't find an artifact for {list}\nYou need to run `{} install` first to get the modules installed and artifacts built.\n{hints}",
                    self.prog()
                );
            }
            if !is_main_cli() && !test_deps {
                println!("---> Installing new dependencies: {}", new.map.keys().cloned().collect::<Vec<_>>().join(", "));
            }
            asked.extend(new.map.iter().map(|(m, v)| (m.clone(), v.clone())));
            let b = match &mut builder {
                Some(b) => b,
                None => builder.insert(self.builder(snapshot, mirror.clone(), false, picker.clone())?),
            };
            // the snapshot's release for each module the walk found pinned and unbuilt
            picker.pin_releases(pins);
            // the engine sees what the walk merged and picked: one version of a module for
            // every requirer, and the walk's builds reused as they are
            b.engine.seed(&merged, graph.picks());
            picked = Some(self.run_builder(b, self.targets(&new)).into_iter().collect());
        }
    }

    /// The main CLI: why each module whose archive or repository didn't download, other than
    /// `missing`'s (whose errors say it), couldn't be fetched: the engine's fetch warning
    /// leaves the reason to these errors
    fn unexplained_fetch_failures(&self, missing: &Requirements) -> Vec<String> {
        if !is_main_cli() {
            return vec![];
        }
        let failed: Vec<String> = self.fetch_failed.borrow().keys().filter(|m| !missing.map.contains_key(*m)).cloned().collect();
        failed.iter().map(|m| self.explain_missing(m, "0", None)).collect()
    }

    /// The main CLI's --cached: every CPAN release the snapshot pins for this install's
    /// requirements (`root`, and what those pins require in turn; core's own left out, as the
    /// resolver leaves them) that has no build the resolver would take must be in
    /// vendor/cache, or nothing is built, and the error lists each one missing, rather than a
    /// failed fetch and a cascade of dists that couldn't be built for it. An entry nothing
    /// requires any more isn't needed.
    fn check_vendor_cache(&self, snapshot: Option<&Snapshot>, root: &Requirements) -> Result<()> {
        let (true, true, Some(s)) = (self.ctx.cached, is_main_cli(), snapshot) else { return Ok(()) };
        let Some(base) = std::path::absolute(self.cpanfile_path()).ok().and_then(|p| p.parent().map(|d| d.join("vendor/cache/authors/id"))) else { return Ok(()) };
        let repo = self.repo();
        let r = self.resolver(&repo, Some(s));
        // the pins reachable from the requirements
        let mut todo: Vec<(String, String)> = root.map.iter().map(|(m, v)| (m.clone(), v.clone())).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut needed: Vec<&SnapshotDist> = vec![];
        while let Some((m, v)) = todo.pop() {
            let Some(d) = s.find_module(&m) else { continue };
            if m == "perl" || !r.should_handle(&m, &v, Some(d)) || !seen.insert(d.name.as_str()) {
                continue;
            }
            needed.push(d);
            todo.extend(d.requirements.iter().map(|(m, v)| (m.clone(), v.clone())));
        }
        // a build the Snapshot source would take: of this release, with the project's build
        // options and distroprefs, from the cpanfile's source for it
        let built = |d: &SnapshotDist| {
            let pin = d.provides.keys().find_map(|m| r.pins.get(m));
            repo.by_distname(&d.name).any(|a| r.usable(a, pin) && same_pause_path(a.pathname(), &d.pathname))
        };
        let mut gone: Vec<&str> = needed
            .into_iter()
            .filter(|d| d.git.is_none() && crate::dist::check_pause_path(&d.pathname).is_ok())
            .filter(|d| !built(d) && !base.join(crate::dist::expand_pause_path(&d.pathname)).is_file())
            .map(|d| d.name.as_str())
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        gone.sort();
        let them = if gone.len() == 1 { "it" } else { "them" };
        bail!("vendor/cache has no {}, which cpanfile.snapshot pins. Run `bead package` again where the project installs, to add {them}{stop}\n", gone.join(", "), stop = crate::full_stop());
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
        let built = self.build(&reqs, None, None, false)?;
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
        self.build(&reqs, Some(&snapshot), self.mirror(), true)?;
        self.cmd_install(&[])
    }

    // ---- outputs --------------------------------------------------------------------

    /// PER-35: a release in this pass that needs a newer perl than the cpanfile's
    /// `requires 'perl'` allows gets a constraint below it on each module it was picked for,
    /// so the next pass picks an older release. Not for a module the cpanfile pins (`dist`,
    /// `url`, `git`) or asks for at a version only that release has (`== 3.24`): those stay,
    /// and the snapshot check says why it isn't written. True if a constraint was added.
    fn narrow_for_perl(&self, artifacts: &[PathBuf], graph: &GraphRec, root: &mut Requirements, constraints: &mut Vec<Constraint>, deferred: &mut HashSet<String>) -> Result<bool> {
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
                deferred.insert(m.to_string());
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
                git: self.snapshot_git_source(a),
            });
        }
        let mut kept = self.keep_test_pins(artifacts, &mut snap);
        kept.extend(self.keep_other_platform_pins(&mut snap));
        self.stage_integrity(artifacts, &kept, publication)?;
        publication.add(self.snapshot_path(), snap.emit());
        Ok(snap)
    }

    /// What the snapshot records for a build from git (PER-237): its repository (credentials
    /// masked), the ref the cpanfile asks for it at, and the commit. None for a build an
    /// older bead made, which didn't record its commit.
    fn snapshot_git_source(&self, a: &Artifact) -> Option<crate::snapshot::GitSource> {
        let (url, built_ref) = a.git()?;
        let rev = a.git_rev()?.to_string();
        // the ref of the cpanfile's source for it: one build serves every ref naming its commit
        let cf = self.cpanfile().ok();
        let git_ref = match cf.as_ref().and_then(|cf| cf.options.iter().find(|(m, o)| o.git.as_deref() == Some(url) && a.provides_pkg(m))) {
            Some((_, o)) => o.git_ref.clone(),
            None => built_ref.map(str::to_string),
        };
        Some(crate::snapshot::GitSource { url: crate::log::mask_uri_passwords(url), git_ref, rev })
    }

    /// The old snapshot's dists that `bead test-deps` pinned for the dependencies' test
    /// suites (PER-75): an install doesn't resolve test requirements, so they'd drop out.
    /// Kept while a dist in the snapshot still asks for them (a test requirement of a built
    /// dist, or any requirement of a kept one) and they still satisfy it; a full `bead update`
    /// lets them go. Returns the kept dists' pathnames, for the .sha256.
    fn keep_test_pins(&self, artifacts: &[&Artifact], snap: &mut Snapshot) -> Vec<String> {
        if !is_main_cli() || self.full_update.get() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let candidates: Vec<&SnapshotDist> = old.dists.iter().filter(|d| !snap.dists.iter().any(|n| n.name == d.name)).collect();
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
        keep_reached(candidates, wants, snap)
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
        if !is_main_cli() {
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
        let candidates: Vec<&SnapshotDist> = old.dists.iter().filter(|d| !snap.dists.iter().any(|n| n.name == d.name)).collect();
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
        keep_reached(candidates, wants, snap)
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

    /// The main CLI: `.bead/env.json` and Bead/Setup.pm for these runtime artifacts,
    /// staged in `publication` after the snapshot, whose hash env.json records
    fn stage_env(&self, artifacts: &[&Artifact], publication: &mut Publication) -> Result<()> {
        let inc: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_libs()).map(|p| p.display().to_string()).collect();
        let path: Vec<String> = artifacts.iter().flat_map(|a| a.nonempty_paths()).map(|p| p.display().to_string()).collect();
        // two dists on @INC with the same file: the first one's is loaded (Carton #293); said
        // when @INC changes, not at every install
        let last_inc = crate::project_state::read_env(&self.ctx).map(|e| e["inc"].clone());
        if last_inc.as_ref().and_then(|v| v.as_array()).is_none_or(|v| v.iter().filter_map(|s| s.as_str()).ne(inc.iter().map(String::as_str))) {
            let dirs: Vec<&Path> = artifacts.iter().map(|a| a.path.as_path()).collect();
            let manifests: Vec<crate::store::Manifest> = dirs.iter().map(|d| crate::store::Manifest::load(d).unwrap_or_default()).collect();
            crate::store::warn_clashes(&dirs, &manifests, false);
        }
        // bead exec/run: PERL5LIB, PATH, and the site dirs Bead::Isolate hides
        let perl = self.perl();
        let hide = perl.hidden_inc(self.core().keys());
        let hide: Vec<&str> = hide.iter().map(String::as_str).collect();
        // and the perl it was built for: exec warns when it would run another (PER-81)
        // and the cpanfile's `requires 'perl'` (null: none), so exec and run pick the same perl
        // without evaluating the cpanfile while env.json's inputs match
        let built_with = serde_json::json!({"path": perl.path.display().to_string(), "version": perl.cfg("version"), "archname": perl.archname, "requires": self.cpanfile()?.requires_perl()});
        let (features, features_from) = self.selected_features_from()?;
        // what it was installed from, so `bead run` knows when to install again (PER-136):
        // the snapshot this install publishes, or the one there (--frozen)
        let inputs = crate::project_state::inputs_with(&self.ctx, publication.get(&self.snapshot_path()));
        // pure-Perl builds or not: `bead run` installs again when what's inherited changes,
        // and a choice made on the command line is kept by the next add, update or run
        let pp = self.ctx.pure_perl();
        let json = serde_json::json!({"version": crate::project_state::ENV_VERSION, "inc": inc, "path": path, "base": cwd().display().to_string(), "hide_inc": hide, "perl": built_with, "features": features, "features_from": features_from, "pure_perl": pp.on, "pure_perl_from": pp.from, "inputs": inputs});
        // this cpanfile's own: another's install leaves it alone
        let state = self.ctx.project().state;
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
        // the same, for the main CLI's exec/env (no perl start needed)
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

    fn cmd_tree(&self) -> Result<()> {
        let g = self.graph()?;
        if is_main_cli() {
            print_tree(&g, &g.root_nodes());
            return Ok(());
        }
        for (a, depth) in g.artifacts() {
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
            bail!("Can't find a module named '{module}' in the cpanfile dependencies{stop}\n", stop = crate::full_stop());
        };
        print_tree(&g, &[i]);
        Ok(())
    }

    /// Who requires `module`: the dists whose requirements (any phase) name one of its
    /// dist's packages, up to the cpanfile. Every path, not only the first the tree takes.
    fn cmd_tree_invert(&self, module: &str) -> Result<()> {
        let g = self.graph()?;
        let Some(target) = g.find(module) else {
            bail!("Can't find a module named '{module}' in the cpanfile dependencies{stop}\n", stop = crate::full_stop());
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
            .ok_or_else(|| anyhow!("Can't find a module named '{module}' in the cpanfile dependencies{stop}\n", stop = crate::full_stop()))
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

    /// `rollout`: into local/, as Carmel's does (Carton's install path under carton). It
    /// takes no directory: a project's copy only goes there (PER-207).
    fn cmd_rollout_args(&self, args: &[String]) -> Result<()> {
        if !args.is_empty() {
            bail!("Usage: carmel rollout\n(it copies into local/. To install modules into another directory: bead lib install -L DIR MODULE)\n");
        }
        self.cmd_rollout()
    }

    fn cmd_rollout(&self) -> Result<()> {
        let base = match &self.carton {
            Some(c) => c.install_path.clone(),
            None => std::path::absolute("local")?,
        };
        self.rollout_into(base, &self.resolved_runtime()?, true)?;
        self.report_copied();
        Ok(())
    }

    /// An event after the engine's run, rendered as the run's are (the main CLI: the
    /// status line's summary)
    fn report(&self, ev: &crate::event::Event) {
        crate::event::report(self.verbose, ui(), ev);
    }

    /// local/ is one cpanfile's: another of the project's cpanfiles doesn't replace it
    /// unasked. The owner a rollout into `base` records (None: not the main CLI).
    fn check_rollout_owner(&self, base: &Path) -> Result<Option<String>> {
        if !is_main_cli() {
            return Ok(None);
        }
        let p = self.ctx.project();
        if let Some(o) = rollout_owner(base)
            && o != p.name
        {
            bail!("{} holds the modules copied from {o}; not replacing them with {}'s. A project has one local/: remove it first to give it to {}.\n", base.display(), p.name, p.name);
        }
        Ok(Some(p.name.clone()))
    }

    /// Copy the artifacts' files into `base` (a local::lib layout), replacing what's there,
    /// unless it already holds exactly these artifacts (`force`: `carmel rollout` asked for it).
    fn rollout_into(&self, base: PathBuf, arts: &[PathBuf], force: bool) -> Result<()> {
        // cpanm's install records (`<arch>/.meta/<dist>/install.json` and MYMETA.json): Carton
        // builds cpanfile.snapshot from them, and drops every dist without one, so a project
        // can go back to `carton install` over this local/. Carmel's rollout writes none.
        let meta = !self.is_carmel();
        let mark = rollout_mark(&self.perl().archname, arts, meta);
        let owner = self.check_rollout_owner(&base)?;
        if !force && std::fs::read_to_string(base.join(ROLLOUT_MARK)).is_ok_and(|m| m == mark) {
            return Ok(());
        }
        check_rollout_target(&base)?;
        // build next to it and swap its entries in with renames, so local/ never has a
        // half-written lib/perl5 (Carmel #67); next to the directory itself when local/ is a
        // link, so the renames stay on its file system
        let real = std::fs::canonicalize(&base).unwrap_or_else(|_| base.clone());
        let tmp = real.with_file_name(format!(".local.tmp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let archname = self.perl().archname.clone();
        use crate::event::RolloutLines;
        let lines = if self.is_carmel() || self.verbose {
            RolloutLines::Each
        } else if is_main_cli() {
            RolloutLines::Count
        } else {
            RolloutLines::Nothing
        };
        // as Carmel's rollout: ExtUtils::Install from each artifact, no packlists
        let layout = crate::store::Layout::base(&tmp, &archname);
        let jobs: Vec<crate::store::Rollout> = arts
            .iter()
            .map(|p| crate::store::Rollout { dir: p.clone(), packlist: None, meta: meta.then(|| layout.arch.join(".meta").join(p.file_name().unwrap_or_default())), meta_only: false })
            .collect();
        let results = crate::store::rollout_all(&self.perl().path, &jobs, &layout, &self.ctx.settings);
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
                    // nothing of the half-made lib stays next to local/
                    let _ = std::fs::remove_dir_all(&tmp);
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
        if self.is_carmel() {
            std::fs::write(tmp.join(".carmel"), "")?;
        }
        std::fs::write(tmp.join(ROLLOUT_MARK), &mark)?;
        if let Some(o) = &owner {
            std::fs::write(tmp.join(ROLLOUT_OWNER), format!("{o}\n"))?;
        }
        if lines == RolloutLines::Count {
            *self.copied.borrow_mut() = Some((base.clone(), done));
        } else {
            self.report(&crate::event::Event::RolledOut { into: &base, dists: &done, lines });
        }
        // what's in bin/ and man/ that no artifact of the last rollout installed is kept
        // (Carton #248): moved into the new lib unless the new one writes the same path
        for rel in kept_files(&base) {
            let to = tmp.join(&rel);
            if std::fs::symlink_metadata(&to).is_err() {
                if let Some(d) = to.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::rename(base.join(&rel), &to)?;
            }
        }
        let swapped = swap_rollout(&base, &tmp);
        let _ = std::fs::remove_dir_all(&tmp);
        swapped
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
            let source = match locked.get(&crate::dist::expand_pause_path(pathname)) {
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
                    if !is_main_cli() {
                        println!("Fetching {pathname}");
                    }
                    self.fetch_archive(pathname, locked.get(&crate::dist::expand_pause_path(pathname)))?
                }
            };
            let source = source
                .ok_or_else(|| {
                    if !is_main_cli() {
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
                        return anyhow!("{pathname} not found in {} (with --cached, nothing is downloaded: run without it to fetch it from its mirror){stop}\n", cache.display(), stop = crate::full_stop());
                    }
                    let mirrors: Vec<String> = self.archive_mirrors(pathname).iter().map(|m| crate::log::redact_uri(m)).collect();
                    anyhow!(
                        "{pathname} not found in {}, nor on its mirror{} ({}){stop}\nThe snapshot pins a release its mirror no longer has: put the archive back there, or run `bead update` to pin one it has.\n",
                        cache.display(),
                        if mirrors.len() == 1 { "" } else { "s" },
                        mirrors.join(", "), stop = crate::full_stop()
                    )
                })?;
            copies.push((pathname.clone(), source));
        }
        for (pathname, source) in &copies {
            if !is_main_cli() {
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
        if !is_main_cli() {
            eprintln!("Writing {}", index_file.display());
        }
        // Carton::Index's generator names the tool that wrote it
        let generator = if self.carton.is_some() { "Carton" } else { "Carmel" };
        let text = packages_index(&pkgs, &format!("{generator} v{}", env!("CARGO_PKG_VERSION")));
        let f = std::fs::File::create(&index_file)?;
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        std::io::Write::write_all(&mut gz, text.as_bytes())?;
        gz.finish()?;
        for d in &unpackaged {
            eprintln!("! {d} comes from a url or git, not CPAN: it isn't in vendor/cache, and `install --cached` needs its source");
        }
        if is_main_cli() {
            println!("Packaged {} dists and their index into vendor/cache", copies.len());
            println!("Ship vendor/cache with the project (commit it, or copy it at deploy time); then `bead install --frozen --cached` installs from it, without CPAN");
        } else {
            println!("---> Complete! {} distributions are packaged in vendor/cache", copies.len());
        }
        Ok(())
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

/// The main CLI: a note for each exact `== V` requirement (the cpanfile's, `bead add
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

pub(crate) fn strip_illegal(e: &str) -> String {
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
/// older bead), or a Perl lib an installer made (what Carton and cpanm -L leave, so a
/// project's local/ from Carton or cpanm is taken over): in lib/, bin/, man/ and share/,
/// only files under lib/perl5/ or listed in one of its .packlists. Another file there, such
/// as a lib/Project.pm or a bin/mine, says the directory isn't a lib, and it isn't taken
/// over. Entries next to those (a notes.txt, the vendor/cache of Carton's --path vendor) are
/// never the rollout's and don't count: swap_rollout leaves them alone. The same for the
/// main CLI and the front ends: the lib is the project's local/ (or Carton's --path), which
/// is theirs to replace.
fn check_rollout_target(dir: &Path) -> Result<()> {
    let names: Vec<String> = match std::fs::read_dir(dir) {
        Ok(d) => d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => bail!("Can't read {}: {e}\n", dir.display()),
    };
    if dir.join(".carmel").exists() || dir.join(ROLLOUT_MARK).exists() {
        return Ok(());
    }
    let foreign = foreign_files(dir, &names);
    if !foreign.is_empty() {
        let more = if foreign.len() > 3 { ", ..." } else { "" };
        bail!(
            "{} isn't empty and wasn't made by bead or a Perl installer (it has {}{more}); not replacing it. Move those files out, or remove it{stop}\n",
            dir.display(),
            foreign.iter().take(3).cloned().collect::<Vec<_>>().join(", "), stop = crate::full_stop()
        );
    }
    Ok(())
}

/// What a rollout puts in a lib, the only entries of it that a rollout replaces: anything
/// else (a vendor/cache next to Carton's --path vendor, a notes.txt, a lib/App.pm) is left
/// where it is. The mark goes last, so a lib half-swapped isn't taken for a finished one.
const ROLLOUT_ENTRIES: [&str; 6] = ["lib/perl5", "bin", "man", ".carmel", ROLLOUT_OWNER, ROLLOUT_MARK];

/// Swap the rollout's entries of `base` for the new lib's in `tmp`: the old ones are moved
/// aside and put back if a rename fails, so a failed swap leaves `base` as it was.
fn swap_rollout(base: &Path, tmp: &Path) -> Result<()> {
    let old = tmp.with_file_name(format!(".local.old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&old);
    std::fs::create_dir_all(old.join("lib"))?;
    let mut moved: Vec<&str> = vec![];
    let mut placed: Vec<&str> = vec![];
    let res = (|| -> Result<()> {
        std::fs::create_dir_all(base.join("lib"))?;
        for e in ROLLOUT_ENTRIES {
            if std::fs::symlink_metadata(base.join(e)).is_ok() {
                std::fs::rename(base.join(e), old.join(e))?;
                moved.push(e);
            }
        }
        for e in ROLLOUT_ENTRIES {
            if std::fs::symlink_metadata(tmp.join(e)).is_ok() {
                std::fs::rename(tmp.join(e), base.join(e))?;
                placed.push(e);
            }
        }
        Ok(())
    })();
    if let Err(e) = res {
        // the old lib goes back rather than staying moved aside
        for p in placed {
            let _ = std::fs::rename(base.join(p), tmp.join(p));
        }
        for m in moved {
            let _ = std::fs::rename(old.join(m), base.join(m));
        }
        let _ = std::fs::remove_dir_all(&old);
        bail!("Can't move the new lib into {}: {e}\n", base.display());
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// The files under `base`'s bin/ and man/, relative to it, that the rollout it holds didn't
/// install: those its `.bead-rollout` names no artifact for. Every file is the installer's in
/// a lib without one (check_rollout_target refused it otherwise) or with Carmel's `.carmel`.
/// An artifact that's gone since leaves its files unknown, and they're kept.
fn kept_files(base: &Path) -> Vec<String> {
    let Ok(mark) = std::fs::read_to_string(base.join(ROLLOUT_MARK)) else { return vec![] };
    let mut known = std::collections::HashSet::new();
    for line in mark.lines().skip(1) {
        let art = Path::new(line.split('\t').next().unwrap_or_default());
        let Some(m) = crate::store::Manifest::load(art) else { continue };
        for (d, to) in [("script", "bin"), ("bin", "bin"), ("libdoc", "man/man3"), ("bindoc", "man/man1")] {
            known.extend(m.files(d).iter().map(|f| format!("{to}/{f}")));
        }
    }
    let mut kept = vec![];
    for d in ["bin", "man"] {
        let mut files = vec![];
        crate::store::walk_files(&base.join(d), &mut files);
        kept.extend(files.iter().filter_map(|f| f.strip_prefix(base).ok()).map(|r| r.to_string_lossy().into_owned()).filter(|r| !known.contains(r) && !r.ends_with("/.DS_Store")));
    }
    kept
}

/// The files in `dir` (top-level `names`), relative to it: everything under lib/, bin/, man/
/// and share/ but empty directories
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
            "lib" | "bin" | "man" | "share" => {
                if is_dir {
                    walk(&p, n, &mut files)
                } else {
                    files.push(n.clone())
                }
            }
            // left as they are by the rollout
            _ => {}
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

/// Where the main CLI's projects keep what `bead exec` needs (`env.json`); `bead carmel` keeps
/// Carmel's `.carmel/MySetup.pm`.
pub(crate) const PROJECT_STATE_DIR: &str = ".bead";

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
    let app = App::new(false, Ctx::default());
    let repo = app.repo();
    repo.find(module, req).map(|a| a.path.clone())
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
    fn requirement_shown_as_bead_add_says_it() {
        assert_eq!(requirement_shown("0"), "any");
        assert_eq!(requirement_shown("1.0"), ">= 1.0");
        assert_eq!(requirement_shown("v1.2.3"), ">= v1.2.3");
        assert_eq!(requirement_shown(">= 1.0, < 2"), ">= 1.0, < 2");
        assert_eq!(requirement_shown("== 0.30"), "== 0.30");
    }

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
        // entries next to the lib directories are left alone, so they don't count
        std::fs::remove_file(tmp.join("lib/Project.pm")).unwrap();
        w("README", "");
        w("cache/modules/02packages.details.txt", "");
        assert!(check_rollout_target(&tmp).is_ok(), "{:?}", check_rollout_target(&tmp));
        w("share/mine", "");
        assert!(check_rollout_target(&tmp).unwrap_err().to_string().contains("share/mine"));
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
            ..Default::default()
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
        // a short PAUSE path is the same archive: keyed by the full one, and a second
        // spelling with another hash is a conflict
        let short = parse_integrity(&format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(short.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        let both = format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n{}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&both).unwrap_err().contains("listed twice"));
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
