//! `caravan cpanm`, `caravan cpm`, `caravan carton` and `caravan carmel` (or caravan run as `cpanm`, `cpm`,
//! `carton` or `carmel`): thin aliases for the old tools' common commands, so moving to caravan
//! is easy. Each turns its arguments into a main-CLI command line ([`translate`]), which
//! `main` then runs as if it had been typed: `cpanm -L extlib Plack` is
//! `caravan lib install -t -L extlib Plack`. The output and the exit status are the main CLI's.
//!
//! What an alias keeps is listed in its help (`help::front_end_help`). Every other option or
//! command fails with exit 2 and a message naming the main-CLI form, from [`REMOVED`].

use crate::target::{legacy, Source, Target, DIST};
use std::path::Path;
use std::process::ExitCode;

/// Why an alias doesn't run a main-CLI command
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// print the alias's help
    Help,
    /// the arguments can't be translated: the message, exit 2
    Refused(String),
    /// nothing to do (`cpan-outdated -p | cpanm` with nothing outdated): exit 0
    Nothing,
}

impl Stop {
    pub fn exit(self, tool: &str) -> ExitCode {
        match self {
            Stop::Help => {
                print!("{}", crate::help::front_end_help(tool));
                ExitCode::SUCCESS
            }
            Stop::Refused(m) => {
                eprintln!("{m}");
                ExitCode::from(2)
            }
            Stop::Nothing => ExitCode::SUCCESS,
        }
    }
}

/// Options and commands the aliases don't take, and what to use instead. The message is
/// `caravan TOOL: WHAT isn't supported` and this text; `{}` stands for the option as given.
const REMOVED: &[(&str, &[&str], &str)] = &[
    ("cpanm", &["-U", "--uninstall"], ". Use `caravan lib uninstall [-l DIR] MODULE`."),
    ("cpanm", &["--skip-installed"], "; skipping installed modules is caravan lib install's default."),
    ("cpanm", &["--skip-satisfied"], "; caravan has no equivalent."),
    ("cpanm", &["--info", "--scandeps", "--format", "--showdeps"], ". Use `caravan tree` or `caravan info` in a project, or `caravan lib info` or `caravan lib install --dry-run [-v]` outside one."),
    ("cpanm", &["--look"], ". Use `caravan lib look MODULE` (in a project, `caravan look MODULE`)."),
    ("cpanm", &["--self-upgrade"], "; caravan has no equivalent."),
    ("cpanm", &["--interactive"], "; distroprefs can answer a dist's prompts."),
    ("cpanm", &["-S", "--sudo", "--no-sudo"], ". Use `sudo caravan lib install`, or `-l DIR`."),
    ("cpanm", &["--without-recommends", "--without-suggests", "--without-develop"], "; leave it out: that's the default."),
    ("cpanm", &["--without-feature"], "; leave it out: no feature is selected unless named with --with-feature."),
    ("cpanm", &["--with-configure", "--without-configure"], "; a cpanfile's configure requirements are left out by design."),
    ("cpanm", &["--configure-args", "--build-args", "--test-args", "--install-args"], ". Use distroprefs, or a cpanfile's `configure_args`."),
    ("cpanm", &["--configure-timeout", "--build-timeout", "--test-timeout"], ". Use `CARAVAN_CONFIGURE_TIMEOUT`, `CARAVAN_BUILD_TIMEOUT` or `CARAVAN_TEST_TIMEOUT`."),
    ("cpanm", &["--metacpan", "--cpanmetadb", "--mirror-index", "--cascade-search"], "; `caravan lib install -i URL` takes an index URL or directory."),
    ("cpanm", &["--save-dists"], ". Use `caravan package` in a project."),
    ("cpanm", &["--test-only"], ". Use `caravan test-deps` in a project."),
    ("cpanm", &["--man-pages", "--no-man-pages"], "; caravan installs no man pages."),
    ("cpanm", &["--uninst-shadows", "--exclude-vendor", "--skip-configure"], "; caravan has no equivalent."),
    ("cpanm", &["--self-contained"], ". Use `-L DIR`."),
    ("cpanm", &["--static-install", "--no-static-install"], ". Use `CARAVAN_DISABLE=static` to turn static installs off."),
    ("cpanm", &["--verify", "--auto-cleanup", "--prompt", "--lwp", "--no-lwp", "--wget", "--no-wget", "--curl", "--no-curl", "--report-perl-version", "-i", "--install"], "; it did nothing: leave it out."),
    ("cpm", &["--reinstall", "--use-install-command"], ". Use `caravan lib install {}`."),
    ("cpm", &["--mirror-only"], ". Use `caravan lib install --default-index URL`."),
    ("cpm", &["--dev"], ". Use `caravan lib install --dev`."),
    ("cpm", &["-r", "--resolver", "--default-resolvers", "--no-default-resolvers", "--snapshot"], ". Use `caravan lib install -i URL` or `--default-index URL` (a snapshot: `caravan install`)."),
    ("cpm", &["--target-perl"], "; `caravan lib install --perl VERSION` installs for a real perl."),
    ("cpm", &["--without-test", "--without-develop", "--with-requires", "--without-requires", "--with-configure", "--without-configure", "--with-build", "--without-build", "--with-runtime", "--without-runtime"], "; `caravan install --local` copies the runtime requirements, and --with-test and --with-develop add those phases."),
    ("cpm", &["--with-recommends", "--without-recommends", "--with-suggests", "--without-suggests"], "; for modules, `caravan lib install --with-recommends` or `--with-suggests`; a cpanfile's recommends aren't installed."),
    ("cpm", &["--static-install", "--no-static-install"], ". Use `CARAVAN_DISABLE=static` to turn static installs off."),
    ("cpm", &["--configure-timeout", "--build-timeout", "--test-timeout"], ". Use `CARAVAN_CONFIGURE_TIMEOUT`, `CARAVAN_BUILD_TIMEOUT` or `CARAVAN_TEST_TIMEOUT`."),
    ("cpm", &["--cpmfile", "--metafile", "--final-install", "--man-pages", "--progress", "--color", "--no-color", "--experimental-config"], "; caravan has no equivalent."),
    ("cpm", &["--home", "--prebuilt", "--no-prebuilt", "--retry", "--no-retry", "--show-progress", "--no-show-progress", "--exclude-vendor", "--report-perl-version", "--http-backend"], "; it did nothing: leave it out."),
    ("cpm", &["-"], " (modules from stdin). Use `xargs caravan lib install`."),
    ("carton", &["`carton check`"], "; it only checks, and caravan has no command that checks without installing. `caravan install --frozen` installs, and fails when the snapshot doesn't satisfy the cpanfile."),
    ("carton", &["--cached"], "; Carton falls back to CPAN for what vendor/cache lacks, and caravan's --cached is offline. Use `caravan install --cached --local` for an offline install from vendor/cache."),
    ("carton", &["`carton update`"], "; it would rewrite cpanfile.snapshot by caravan's rules. Run `caravan update [MODULE]`."),
    ("carton", &["`carton fatpack`"], "; caravan has no equivalent."),
    ("carton", &["--path", "-p", "PERL_CARTON_PATH"], "; a project's modules go into its local/: `caravan install --local`."),
    ("carton", &["--without"], ". `caravan install --local` copies the runtime requirements; choose features with `--feature` or `--no-features`."),
    ("carton", &["PERL_CARTON_MIRROR"], ". Use `caravan install -i URL`, or `export CARAVAN_INDEX=URL`."),
    ("carton", &["--distfile"], "; caravan has no equivalent."),
    ("carton", &["exec -I"], ". Use `caravan exec -- perl -Ilib ...`."),
    ("carmel", &["`carmel update`"], "; it would rewrite cpanfile.snapshot by caravan's rules. Run `caravan update [MODULE]`."),
    ("carmel", &["`carmel difftool`"], ". Use `caravan diff` (two snapshots: `caravan diff A B`)."),
    ("carmel", &["`carmel reinstall`"], "; in a project caravan has no equivalent, and `caravan lib install --reinstall` reinstalls into a lib."),
    ("carmel", &["`carmel env`", "`carmel export`"], ". Use `caravan exec -- CMD`."),
    ("carmel", &["`carmel find`", "`carmel index`", "`carmel inject`", "`carmel pin`"], "; caravan has no equivalent."),
    ("carmel", &["--path", "-p", "-L"], "; `carmel rollout` copies into the project's local/ (`caravan install --frozen --local`)."),
];

/// The refusal of `what` (an option as given, or a command) by `tool`'s alias
fn refused(tool: &str, what: &str) -> Stop {
    let name = what.split('=').next().unwrap_or(what);
    let (shown, tail) = match REMOVED.iter().find(|(t, names, _)| *t == tool && names.contains(&name)) {
        Some((_, _, tail)) => (name.to_string(), tail.replace("{}", name)),
        None if name.starts_with('`') => (name.to_string(), format!(". Run `caravan {tool} --help` for the commands the alias takes.")),
        None => (name.to_string(), format!(". Run `caravan {tool} --help` for the options the alias takes.")),
    };
    Stop::Refused(crate::log::redact_uri(&format!("caravan {tool}: {shown} isn't supported{tail}")))
}

/// A message about the arguments; a URL in it has its login and query masked
fn usage(tool: &str, msg: &str) -> Stop {
    Stop::Refused(crate::log::redact_uri(&format!("caravan {tool}: {msg}")))
}

/// The alias `prog` names, when caravan runs as one (a `cpanm` symlink) or is given one as its
/// command (`caravan cpanm ...`): the tool and its arguments
pub fn named<'a>(prog: &'a str, argv: &'a [String]) -> Option<(&'a str, &'a [String])> {
    let tool = |s: &str| crate::help::FRONT_ENDS.contains(&s);
    if tool(prog) {
        return Some((prog, argv.get(1..).unwrap_or_default()));
    }
    argv.get(1).filter(|c| tool(c)).map(|c| (c.as_str(), &argv[2..]))
}

/// `tool`'s arguments as main-CLI arguments (without the program's name)
pub fn translate(tool: &str, args: &[String]) -> Result<Vec<String>, Stop> {
    match tool {
        "cpanm" => {
            // split on whitespace, as cpanm splits it
            let mut all: Vec<String> = std::env::var("PERL_CPANM_OPT").unwrap_or_default().split_whitespace().map(String::from).collect();
            all.extend(args.iter().cloned());
            cpanm(&all, stdin_targets)
        }
        "cpm" => cpm(args),
        "carton" => carton(args, env_cpanfile("PERL_CARTON_CPANFILE").as_deref()),
        _ => carmel(args, env_cpanfile("PERL_CARMEL_CPANFILE").as_deref()),
    }
}

/// `cpan-outdated -p | cpanm`: the targets on a stdin that isn't a terminal, split on
/// whitespace, `#` starting a comment
fn stdin_targets() -> Option<Vec<String>> {
    use std::io::{BufRead, IsTerminal};
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None;
    }
    let lines = stdin.lock().lines().map_while(Result::ok);
    Some(lines.flat_map(|l| l.split('#').next().unwrap_or("").split_whitespace().map(String::from).collect::<Vec<_>>()).collect())
}

/// One option of a command line, Getopt::Long's way: `--name=V` / `--name V`, `-x V` /
/// `-xV`, and short flags bundled (`-nq`, `-nL DIR`)
enum Arg {
    Opt(String, Option<String>),
    Word(String),
}

/// `args` read as options and words. `with_value`: the options that take a value.
/// Everything after `--` is a word.
fn getopt(tool: &str, args: &[String], with_value: &[&str]) -> Result<Vec<Arg>, Stop> {
    let mut out = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.extend(it.by_ref().map(|w| Arg::Word(w.clone())));
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (format!("--{n}"), Some(v.to_string())),
                None => (a.clone(), None),
            };
            let value = match inline {
                Some(v) => Some(v),
                None if with_value.contains(&name.as_str()) => Some(it.next().cloned().ok_or_else(|| usage(tool, &format!("{name} needs a value")))?),
                None => None,
            };
            out.push(Arg::Opt(name, value));
        } else if a.len() > 1 && a.starts_with('-') {
            let chars: Vec<char> = a[1..].chars().collect();
            for (i, c) in chars.iter().enumerate() {
                let name = format!("-{c}");
                if with_value.contains(&name.as_str()) {
                    let rest: String = chars[i + 1..].iter().collect();
                    let v = if rest.is_empty() { it.next().cloned().ok_or_else(|| usage(tool, &format!("{name} needs a value")))? } else { rest };
                    out.push(Arg::Opt(name, Some(v)));
                    break;
                }
                out.push(Arg::Opt(name, None));
            }
        } else {
            out.push(Arg::Word(a.clone()));
        }
    }
    Ok(out)
}

/// A front end's target, spelled as the main CLI's: `./path` (an absolute path), `dist:`,
/// `git+URL#REF`, `'Foo>=1.0'`, `Foo@1.2`. A `file:` URL is read as a path; one that
/// can't be read as one fails, its login masked
fn spell(tool: &str, arg: &str) -> Result<String, Stop> {
    let path = |p: &Path| p.to_string_lossy().into_owned();
    Ok(match legacy(arg) {
        Target::Module { name, version: None } => name,
        Target::Module { name, version: Some(v) } => match v.strip_prefix("== ").filter(|v| !v.contains(',')) {
            Some(exact) => format!("{name}@{}", exact.trim()),
            None => {
                let r = v.replace(' ', "");
                if r.starts_with(['<', '>', '=', '!']) { format!("{name}{r}") } else { format!("{name}>={r}") }
            }
        },
        Target::Source(Source::Dist(p)) => format!("{DIST}{p}"),
        Target::Source(Source::Git { url, git_ref }) => match git_ref {
            Some(r) => format!("git+{url}#{r}"),
            None => format!("git+{url}"),
        },
        Target::Source(Source::Url(u)) => match crate::http::file_url_path(&u) {
            // a rooted path (`/srv/x` on Windows has a root but no drive) is passed on as one
            Some(Ok(p)) if p.has_root() || p.starts_with(".") || p.starts_with("..") => path(&p),
            Some(Ok(p)) => format!("./{}", path(&p)),
            Some(Err(e)) => return Err(usage(tool, &e.to_string())),
            None => u,
        },
        // as given when the main CLI reads it as a path too (`./x`, `../x`, `/x`): its messages
        // then name it as typed
        Target::Source(Source::File(_) | Source::Dir(_)) if arg.starts_with("./") || arg.starts_with("../") || arg.starts_with('/') || matches!(arg, "." | "..") => arg.to_string(),
        Target::Source(Source::File(p) | Source::Dir(p)) => path(&p),
        Target::Named { name, source: _ } => name,
    })
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The mirrors as index options, searched in the order given: without `--mirror-only`
/// ahead of public CPAN (`-i`); with it, the last replaces public CPAN (`--default-index`,
/// which caravan asks last) and the ones before it go ahead of it
fn indexes(mirrors: &[String], only: bool) -> Vec<String> {
    let mut out = vec![];
    for (i, m) in mirrors.iter().enumerate() {
        out.push(if only && i + 1 == mirrors.len() { "--default-index" } else { "-i" }.to_string());
        out.push(m.clone());
    }
    if only && mirrors.is_empty() {
        out.extend(s(&["--default-index", "https://www.cpan.org/"]));
    }
    out
}

/// A lib DIR that's the project's local/
fn is_local(dir: &str) -> bool {
    let d = dir.trim_end_matches('/');
    d == "local" || d == "./local" || std::env::current_dir().is_ok_and(|c| Path::new(d) == c.join("local"))
}

/// Options an alias passes on: to both caravan lib install and caravan install, or to one of
/// them (with the other, refused naming why)
#[derive(Default)]
struct Extra {
    both: Vec<String>,
    lib: Vec<(String, Vec<String>)>,
    project: Vec<(String, Vec<String>)>,
}

impl Extra {
    fn lib(&mut self, name: &str, args: &[&str]) {
        self.lib.push((name.to_string(), args.iter().map(|a| a.to_string()).collect()));
    }

    fn project(&mut self, name: &str, args: &[&str]) {
        self.project.push((name.to_string(), args.iter().map(|a| a.to_string()).collect()));
    }

    /// `out` with the options caravan install (`project`) or caravan lib install takes
    fn finish(self, tool: &str, project: bool, out: &mut Vec<String>) -> Result<(), Stop> {
        let (kept, other) = if project { (self.project, self.lib) } else { (self.lib, self.project) };
        if let Some((name, _)) = other.first() {
            let why = match (project, name.as_str()) {
                (true, "--perl") => "; a project's perl is its .perl-version: `caravan perl pin VERSION`".to_string(),
                (true, "--with-recommends" | "--with-suggests") => {
                    let rel = name.trim_start_matches("--with-");
                    format!(", which is for installing modules: caravan install installs what the cpanfile requires, not what it {rel}. {}", crate::project::optional_advice(&format!("`{rel}`")))
                }
                (true, _) => ", which is for installing modules: caravan install installs what the cpanfile requires".to_string(),
                (false, _) => ", which is for an install from a cpanfile (caravan install)".to_string(),
            };
            return Err(usage(tool, &format!("{name} isn't supported here{why}")));
        }
        out.extend(self.both);
        out.extend(kept.into_iter().flat_map(|(_, a)| a));
        Ok(())
    }
}

/// cpanm: `caravan lib install -t [-l|-L DIR] [-i URL | --default-index URL] [-v|-vv]
/// [--reinstall] TARGET...`; `--installdeps .` is `caravan install [--local]`, which runs no tests (-n and -f do nothing)
fn cpanm(args: &[String], stdin: impl FnOnce() -> Option<Vec<String>>) -> Result<Vec<String>, Stop> {
    let t = "cpanm";
    let (mut lib, mut mirrors, mut targets, mut extra) = (None::<(String, String)>, vec![], vec![], Extra::default());
    let (mut notest, mut only, mut force, mut reinstall, mut installdeps, mut verbose, mut quiet) = (false, false, false, false, false, false, false);
    let with_value = ["-l", "-L", "--local-lib", "--local-lib-contained", "--mirror", "-M", "--from", "-j", "--jobs", "--perl", "--cooldown", "--cooldown-exempt", "--with-feature", "--cpanfile"];
    for a in getopt(t, args, &with_value)? {
        match a {
            Arg::Word(w) => targets.push(w),
            Arg::Opt(n, v) => match (n.as_str(), v.as_deref()) {
                ("-l" | "--local-lib", Some(d)) => lib = Some(("-l".into(), d.to_string())),
                ("-L" | "--local-lib-contained", Some(d)) => lib = Some(("-L".into(), d.to_string())),
                ("--mirror", Some(m)) => mirrors.push(m.to_string()),
                // the only mirror: any given before it (PERL_CPANM_OPT's too) is dropped
                ("-M" | "--from", Some(m)) => {
                    mirrors = vec![m.to_string()];
                    only = true;
                }
                ("--mirror-only", None) => only = true,
                ("-n" | "--notest", None) => notest = true,
                ("-v" | "--verbose", None) => verbose = true,
                ("-q" | "--quiet", None) => quiet = true,
                ("-f" | "--force", None) => force = true,
                // for a module install only: refused with --installdeps, by name
                ("--reinstall", None) => {
                    reinstall = true;
                    extra.lib(&n, &[]);
                }
                ("--installdeps", None) => installdeps = true,
                ("-j" | "--jobs", Some(j)) => extra.both.extend(s(&["-j", j])),
                ("--cooldown" | "--cooldown-exempt", Some(c)) => extra.both.extend(s(&[&n, c])),
                ("--pp" | "--pureperl" | "--pureperl-only", None) => extra.both.push("--pure-perl".into()),
                ("--with-feature", Some(f)) => extra.both.extend(s(&["--feature", f])),
                ("--with-all-features", None) => extra.both.push("--all-features".into()),
                ("--perl", Some(p)) => extra.lib(&n, &[&n, p]),
                ("--dev" | "--with-recommends" | "--with-suggests", None) => extra.lib(&n, &[&n]),
                ("--with-develop", None) => extra.project(&n, &[&n]),
                ("--cpanfile", Some(f)) => extra.project(&n, &[&n, f]),
                ("-h" | "--help", None) => return Err(Stop::Help),
                ("-V" | "--version", None) => return Ok(s(&["--version"])),
                (n, _) => return Err(refused(t, n)),
            },
        }
    }
    if targets.is_empty() && !installdeps {
        targets = stdin().ok_or_else(|| usage(t, "no modules to install. Usage: caravan cpanm [options] Module [...]"))?;
        // nothing outdated: nothing to do
        if targets.is_empty() {
            return Err(Stop::Nothing);
        }
    }
    let mut out = vec![];
    if installdeps {
        if targets.iter().any(|d| !matches!(d.as_str(), "." | "./")) {
            return Err(usage(t, "--installdeps takes `.`: run it in the project's directory (caravan install)"));
        }
        let cpanfile = extra.project.iter().find(|(n, _)| n == "--cpanfile").map_or("cpanfile".to_string(), |(_, a)| a[1].clone());
        if !Path::new(&cpanfile).is_file() {
            return Err(usage(t, "--installdeps needs a cpanfile; write one listing the dependencies, then run caravan install"));
        }
        out.push("install".into());
        match &lib {
            Some((f, d)) if f == "-L" && is_local(d) => out.push("--local".into()),
            None => {}
            Some((f, d)) => return Err(usage(t, &format!("--installdeps with {f} {d} isn't supported. Use `caravan install --local`, which copies the project's modules into its local/"))),
        }
    } else {
        out.extend(s(&["lib", "install"]));
        if force || reinstall {
            out.push("--reinstall".into());
        }
        if let Some((f, d)) = lib {
            out.extend([f, d]);
        }
        if !notest {
            out.push("--test".into());
        }
    }
    if !installdeps && !notest && force {
        out.push("-f".into());
    }
    // cpanm's levels, one up: its default is the main CLI's -v (each dist's steps), its -q
    // the main CLI's default (what's up to date, and what was installed), and its -v, which
    // wins over -q, -vv
    match (verbose, quiet) {
        (true, _) => out.push("-vv".into()),
        (false, false) => out.push("-v".into()),
        (false, true) => {}
    }
    out.extend(indexes(&mirrors, only));
    extra.finish(t, installdeps, &mut out)?;
    if !installdeps {
        for a in &targets {
            out.push(spell(t, a)?);
        }
    }
    Ok(out)
}

/// cpm install: modules are `caravan lib install -L DIR` (default local/, or the site library
/// with -g); none are `caravan install --local [--cpanfile FILE]`
fn cpm(args: &[String]) -> Result<Vec<String>, Stop> {
    let t = "cpm";
    match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => return Err(Stop::Help),
        Some("-V" | "--version" | "version") => return Ok(s(&["--version"])),
        Some("install") => {}
        Some(c) if c.starts_with('-') => return Err(usage(t, &format!("{c} goes after the command: caravan cpm install {c}"))),
        Some(c) => return Err(refused(t, &format!("`cpm {c}`"))),
    }
    let (mut lib, mut global, mut cpanfile, mut test, mut mirrors, mut targets, mut extra) = (None::<String>, false, None, None::<bool>, vec![], vec![], Extra::default());
    let mut verbose = false;
    let with_value = ["-L", "--local-lib-contained", "--cpanfile", "-w", "--workers", "--mirror", "--perl", "--cooldown", "--cooldown-exempt", "--feature"];
    for a in getopt(t, &args[1..], &with_value)? {
        match a {
            Arg::Word(w) if w == "-" => return Err(refused(t, "-")),
            // a module's developer release (a git URL's @dev is its branch)
            Arg::Word(w) if w.ends_with("@dev") && !w.contains(['/', ':']) => return Err(usage(t, &format!("{w} isn't supported. Use `caravan lib install --dev {}`.", w.trim_end_matches("@dev")))),
            Arg::Word(w) => targets.push(w),
            Arg::Opt(n, v) => match (n.as_str(), v.as_deref()) {
                ("-L" | "--local-lib-contained", Some(d)) => lib = Some(d.to_string()),
                ("-g" | "--global", None) => global = true,
                ("--cpanfile", Some(f)) => cpanfile = Some(f.to_string()),
                ("-w" | "--workers", Some(j)) => extra.both.extend(s(&["-j", j])),
                ("--test", None) => test = Some(true),
                ("--no-test", None) => test = Some(false),
                ("--mirror", Some(m)) => mirrors.push(m.to_string()),
                ("--cooldown" | "--cooldown-exempt" | "--feature", Some(c)) => extra.both.extend(s(&[&n, c])),
                ("--pp" | "--pureperl" | "--pureperl-only", None) => extra.both.push("--pure-perl".into()),
                ("--show-build-log-on-failure", None) => extra.both.push("--show-logs".into()),
                // cpm's -v adds each dist's resolve and fetch, not the commands' output
                ("-v" | "--verbose", None) => verbose = true,
                ("--perl", Some(p)) => extra.lib(&n, &[&n, p]),
                ("--with-develop" | "--with-test", None) => extra.project(&n, &[&n]),
                ("-h" | "--help", None) => return Err(Stop::Help),
                (n, _) => return Err(refused(t, n)),
            },
        }
    }
    let mut out = vec![];
    let project = targets.is_empty();
    if project {
        if global {
            return Err(usage(t, "install -g needs modules; a cpanfile's go into the project with `caravan install`"));
        }
        if let Some(d) = lib.as_ref().filter(|d| !is_local(d)) {
            return Err(usage(t, &format!("install -L {d} without modules isn't supported. Use `caravan install --local`, which copies the cpanfile's modules into the project's local/")));
        }
        // one that isn't a regular file (a pipe) is caravan install's to refuse
        if !Path::new(cpanfile.as_deref().unwrap_or("cpanfile")).exists() {
            return Err(usage(t, "install needs a cpanfile; write one listing the dependencies, then run caravan install"));
        }
        out.extend(s(&["install", "--local"]));
        if let Some(f) = cpanfile {
            out.extend(["--cpanfile".into(), f]);
        }
        // caravan install runs no dependency tests: --no-test asks for nothing, --test for
        // what it doesn't do
        if test == Some(true) {
            return Err(usage(t, "--test with a cpanfile isn't supported. Run caravan test-deps after caravan install"));
        }
    } else {
        if cpanfile.is_some() {
            return Err(usage(t, "--cpanfile is for an install without modules (caravan install --cpanfile FILE)"));
        }
        out.extend(s(&["lib", "install"]));
        if !global {
            out.extend(["-L".into(), lib.unwrap_or_else(|| "local".into())]);
        }
        if test == Some(true) {
            out.push("--test".into());
        }
    }
    if verbose {
        out.push("-v".into());
    }
    out.extend(indexes(&mirrors, false));
    extra.finish(t, project, &mut out)?;
    for a in &targets {
        out.push(spell(t, a)?);
    }
    Ok(out)
}

/// A carton or carmel environment setting caravan doesn't take: set, not empty and not "0" (as
/// Carton reads them)
fn env_set(v: &str) -> bool {
    std::env::var_os(v).is_some_and(|x| !x.is_empty() && x != "0")
}

/// `exec [--] CMD...`: `caravan exec -- CMD...`
fn exec(args: &[String]) -> Vec<String> {
    let rest = if args.first().is_some_and(|a| a == "--") { &args[1..] } else { args };
    s(&["exec", "--"]).into_iter().chain(rest.iter().cloned()).collect()
}

/// PERL_CARTON_CPANFILE (PERL_CARMEL_CPANFILE for carmel), the alias's --cpanfile: Carton and
/// Carmel test it for truth, so "" and "0" are unset
fn env_cpanfile(var: &str) -> Option<String> {
    std::env::var(var).ok().filter(|f| !f.is_empty() && f != "0")
}

/// `out` (a main-CLI command) with `--cpanfile FILE` after its name, ahead of a `--`
fn with_cpanfile(mut out: Vec<String>, cpanfile: Option<&str>) -> Vec<String> {
    if let Some(f) = cpanfile {
        out.splice(1..1, ["--cpanfile".to_string(), f.to_string()]);
    }
    out
}

/// carton: install (`caravan install --local`; --deployment is `--frozen`), exec, list, tree,
/// show and bundle (`caravan package`), each with its cpanfile
/// (`--cpanfile`, else `cpanfile`: PERL_CARTON_CPANFILE's)
fn carton(args: &[String], cpanfile: Option<&str>) -> Result<Vec<String>, Stop> {
    let t = "carton";
    let cmd = args.first().map(String::as_str).unwrap_or("install");
    let rest = args.get(1..).unwrap_or_default();
    if matches!(cmd, "help" | "-h" | "--help") {
        return Err(Stop::Help);
    }
    if matches!(cmd, "version" | "-v" | "--version") {
        return Ok(s(&["--version"]));
    }
    for v in ["PERL_CARTON_PATH", "PERL_CARTON_MIRROR"] {
        if env_set(v) {
            return Err(refused(t, v));
        }
    }
    // `max` arguments that aren't options
    let words = |out: Vec<String>, max: usize| match rest.iter().find(|a| a.starts_with('-')) {
        Some(o) => Err(refused(t, o)),
        None if rest.len() > max => Err(usage(t, &format!("carton {cmd} takes {} here ({}). Run `caravan {} --help` for the main CLI's", if max == 0 { "no arguments" } else { "one module" }, rest.join(" "), out[0]))),
        None => Ok(with_cpanfile(out.into_iter().chain(rest.iter().cloned()).collect(), cpanfile)),
    };
    match cmd {
        "install" => {
            let mut out = s(&["install", "--local"]);
            let mut file = cpanfile.map(String::from);
            for a in getopt(t, rest, &["--path", "-p", "--without", "--cpanfile"])? {
                match a {
                    Arg::Opt(n, None) if n == "--deployment" => out.push("--frozen".into()),
                    Arg::Opt(n, Some(f)) if n == "--cpanfile" => file = Some(f),
                    Arg::Opt(n, _) => return Err(refused(t, &n)),
                    Arg::Word(w) => return Err(usage(t, &format!("carton install takes no modules ({w}): add them to the cpanfile, or run caravan add {w}"))),
                }
            }
            Ok(with_cpanfile(out, file.as_deref()))
        }
        "exec" | "run" => match rest.iter().find(|a| *a != "--") {
            Some(a) if a.starts_with("-I") => Err(refused(t, "exec -I")),
            _ => Ok(with_cpanfile(exec(rest), cpanfile)),
        },
        "list" | "tree" => words(vec![cmd.to_string()], 0),
        "bundle" => words(s(&["package"]), 0),
        "show" => words(s(&["info"]), 1),
        c => Err(refused(t, &format!("`carton {c}`"))),
    }
}

/// carmel: install (`caravan install`), exec (`caravan exec --`), rollout (`caravan install --frozen
/// --local --with-test --with-develop`: Carmel copies the test and develop requirements too)
/// `cpanfile`: PERL_CARMEL_CPANFILE's, passed on as --cpanfile
fn carmel(args: &[String], cpanfile: Option<&str>) -> Result<Vec<String>, Stop> {
    let t = "carmel";
    let cmd = args.first().map(String::as_str).unwrap_or("install");
    let rest = args.get(1..).unwrap_or_default();
    let options = |out: Vec<String>, kept: &[&str]| -> Result<Vec<String>, Stop> {
        let mut out = out;
        for a in rest {
            if kept.contains(&a.as_str()) {
                out.push(a.clone());
            } else if a.starts_with('-') {
                return Err(refused(t, a));
            } else {
                return Err(usage(t, &format!("carmel {cmd} takes no arguments ({a})")));
            }
        }
        Ok(out)
    };
    // the caravan command of the same name, with up to `max` arguments that aren't options
    // (`caravan info` for carmel's show and info)
    let words = |caravan: &str, max: usize| match rest.iter().find(|a| a.starts_with('-')) {
        Some(o) => Err(refused(t, o)),
        None if rest.len() > max => Err(usage(t, &format!("carmel {cmd} takes {} here ({}). Run `caravan {caravan} --help` for the main CLI's", if max == 0 { "no arguments" } else { "one module" }, rest.join(" ")))),
        None => Ok(with_cpanfile(std::iter::once(caravan.to_string()).chain(rest.iter().cloned()).collect(), cpanfile)),
    };
    let cpanfile: Vec<String> = cpanfile.map(|f| vec!["--cpanfile".into(), f.to_string()]).unwrap_or_default();
    let with = |cmd: &[&str]| s(cmd).into_iter().chain(cpanfile.iter().cloned()).collect::<Vec<_>>();
    match cmd {
        "help" | "-h" | "--help" => Err(Stop::Help),
        "version" | "--version" => Ok(s(&["--version"])),
        "install" => options(with(&["install"]), &["--frozen", "-v", "--verbose", "-q", "--quiet"]),
        "rollout" => options(with(&["install", "--frozen", "--local", "--with-test", "--with-develop"]), &["-v", "--verbose", "-q", "--quiet"]),
        "exec" => Ok(with(&["exec"]).into_iter().chain(exec(rest).into_iter().skip(1)).collect()),
        // Carmel's run is exec with its modules preloaded: caravan exec loads them as used
        "run" => Ok(with(&["exec"]).into_iter().chain(exec(rest).into_iter().skip(1)).collect()),
        "list" | "tree" | "diff" | "package" => words(cmd, 0),
        "show" | "info" => words("info", 1),
        "look" => words(cmd, 1),
        c => Err(refused(t, &format!("`carmel {c}`"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &str) -> Vec<String> {
        a.split_whitespace().map(String::from).collect()
    }
    fn cpanm_(a: &str) -> Result<Vec<String>, Stop> {
        cpanm(&v(a), || None)
    }
    fn ok(r: Result<Vec<String>, Stop>) -> String {
        r.unwrap().join(" ")
    }
    fn msg(r: Result<Vec<String>, Stop>) -> String {
        match r {
            Err(Stop::Refused(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn cpanm_targets_and_flags() {
        assert_eq!(ok(cpanm_("Plack")), "lib install --test -v Plack");
        assert_eq!(ok(cpanm_("-n Plack")), "lib install -v Plack");
        assert_eq!(ok(cpanm_("-nL extlib Plack")), "lib install -L extlib -v Plack");
        assert_eq!(ok(cpanm_("-nLextlib Plack")), "lib install -L extlib -v Plack");
        assert_eq!(ok(cpanm_("-qn -l ~/perl5 Plack")), "lib install -l ~/perl5 Plack");
        // -v wins over -q, as in cpanm
        assert_eq!(ok(cpanm_("-q -v -n Plack")), "lib install -vv Plack");
        assert_eq!(ok(cpanm_("-v -q -n Plack")), "lib install -vv Plack");
        assert_eq!(ok(cpanm_("-n --reinstall Plack")), "lib install --reinstall -v Plack");
        assert_eq!(ok(cpanm_("--reinstall -f Plack")), "lib install --reinstall --test -f -v Plack");
        assert_eq!(ok(cpanm_("-v -n --local-lib-contained=x Plack")), "lib install -L x -vv Plack");
        assert_eq!(ok(cpanm_("-f Plack")), "lib install --reinstall --test -f -v Plack");
        assert_eq!(ok(cpanm_("-n -f Plack")), "lib install --reinstall -v Plack");
        assert_eq!(ok(cpanm(&s(&["-n", "Plack@1.0", "Foo~1.2", "Bar~>= 1, < 2", "Baz~== 3"]), || None)), "lib install -v Plack@1.0 Foo>=1.2 Bar>=1,<2 Baz@3");
        assert_eq!(ok(cpanm_("-n MIYAGAWA/Plack-1.0.tar.gz Foo/Bar.pm")), "lib install -v dist:MIYAGAWA/Plack-1.0.tar.gz Foo::Bar");
        assert_eq!(ok(cpanm_("-n https://github.com/me/Foo.git@v1 git://h/r.git")), "lib install -v git+https://github.com/me/Foo.git#v1 git+git://h/r.git");
        assert_eq!(ok(cpanm_("-n https://x.org/Foo-1.tar.gz file:///srv/Foo-1.tar.gz")), "lib install -v https://x.org/Foo-1.tar.gz /srv/Foo-1.tar.gz");
        // a file: URL is read as one: localhost, a login, percent-encoding, relative
        assert_eq!(cpanm(&v("-n file://localhost/srv/My%20Dist-1.tar.gz file://me:pw@localhost/x.tar.gz file:rel/y.tar.gz"), || None).unwrap(), s(&["lib", "install", "-v", "/srv/My Dist-1.tar.gz", "/x.tar.gz", "./rel/y.tar.gz"]));
        let bad = msg(cpanm_("-n file://me:s3cret@localhost/a%2Fb.tar.gz"));
        assert!(bad.starts_with("caravan cpanm: file://me:*****@localhost/a%2Fb.tar.gz: ") && !bad.contains("s3cret"), "{bad}");
        // a path the main CLI reads as one is passed on as typed
        assert_eq!(ok(cpanm_("-n . /")), "lib install -v . /");
        assert_eq!(ok(cpanm_("-V")), "--version");
        assert_eq!(cpanm_("-n --help Plack"), Err(Stop::Help));
    }

    #[test]
    fn cpanm_mirrors() {
        assert_eq!(ok(cpanm_("-n --mirror http://m Foo")), "lib install -v -i http://m Foo");
        // searched in the order given: the last replaces public CPAN, which caravan asks last
        assert_eq!(ok(cpanm_("-n --mirror http://a --mirror-only --mirror=file:///b --mirror http://c Foo")), "lib install -v -i http://a -i file:///b --default-index http://c Foo");
        assert_eq!(ok(cpanm_("-n --from http://m Foo")), "lib install -v --default-index http://m Foo");
        // -M is the only mirror: one given before it (PERL_CPANM_OPT's) goes
        assert_eq!(ok(cpanm_("--mirror https://public -n -M https://private Foo")), "lib install -v --default-index https://private Foo");
        assert_eq!(ok(cpanm_("-n --mirror-only Foo")), "lib install -v --default-index https://www.cpan.org/ Foo");
    }

    #[test]
    fn cpanm_refusals() {
        assert_eq!(msg(cpanm_("--scandeps Foo")), "caravan cpanm: --scandeps isn't supported. Use `caravan tree` or `caravan info` in a project, or `caravan lib info` or `caravan lib install --dry-run [-v]` outside one.");
        assert_eq!(msg(cpanm_("--interactive Foo")), "caravan cpanm: --interactive isn't supported; distroprefs can answer a dist's prompts.");
        assert_eq!(ok(cpanm_("-n --perl=5.36 -j 8 --cooldown 7d --cooldown-exempt Foo --pp --with-feature=pg --with-recommends --dev Foo")), "lib install -v -j 8 --cooldown 7d --cooldown-exempt Foo --pure-perl --feature pg --perl 5.36 --with-recommends --dev Foo");
        assert!(msg(cpanm_("-n --with-develop Foo")).contains("--with-develop isn't supported here, which is for an install from a cpanfile"));
        assert_eq!(msg(cpanm_("-Sn Foo")), "caravan cpanm: -S isn't supported. Use `sudo caravan lib install`, or `-l DIR`.");
        assert!(msg(cpanm_("--bogus Foo")).contains("`caravan cpanm --help`"));
        assert!(msg(cpanm_("-n")).contains("no modules"));
        assert_eq!(cpanm(&v("-n"), || Some(vec![])), Err(Stop::Nothing));
        assert_eq!(ok(cpanm(&v("-n"), || Some(v("Foo Bar")))), "lib install -v Foo Bar");
        for (opt, rel) in [("--with-recommends", "recommends"), ("--with-suggests", "suggests")] {
            let mut extra = Extra::default();
            extra.lib(opt, &[opt]);
            let want = format!("caravan cpanm: {opt} isn't supported here, which is for installing modules: caravan install installs what the cpanfile requires, not what it {rel}. To install them, change the `{rel}` lines to `requires`, inside a cpanfile `feature` if they're optional");
            assert_eq!(msg(extra.finish("cpanm", true, &mut vec![]).map(|()| vec![])), want);
        }
    }

    #[test]
    fn cpm_forms() {
        let c = |a: &str| cpm(&v(a));
        assert_eq!(ok(c("install Foo")), "lib install -L local Foo");
        assert_eq!(ok(c("install -L extlib -w 4 --test --mirror http://m Foo")), "lib install -L extlib --test -i http://m -j 4 Foo");
        assert_eq!(ok(c("install -g Foo")), "lib install Foo");
        assert_eq!(msg(c("install --resolver 02packages,http://m Foo")), "caravan cpm: --resolver isn't supported. Use `caravan lib install -i URL` or `--default-index URL` (a snapshot: `caravan install`).");
        assert!(msg(c("install Foo@dev")).contains("caravan lib install --dev Foo"));
        // a git URL's @dev is its branch; a refusal masks a URL's login
        assert_eq!(ok(c("install https://alice:pw@h/Foo.git@dev")), "lib install -L local git+https://alice:pw@h/Foo.git#dev");
        assert!(!msg(c("install --bogus=https://alice:pw@h/x Foo")).contains(":pw@"));
        assert_eq!(ok(c("install --perl 5.40 --cooldown 3d --feature pg --pp --show-build-log-on-failure Foo")), "lib install -L local --cooldown 3d --feature pg --pure-perl --show-logs --perl 5.40 Foo");
        assert!(msg(c("install --with-develop Foo")).contains("which is for an install from a cpanfile"));
        assert_eq!(ok(c("install -v Foo")), "lib install -L local -v Foo");
        // cpm's -v is on or off: -vv isn't the main CLI's -vv
        assert_eq!(ok(c("install -vv --verbose Foo")), "lib install -L local -v Foo");
        assert!(msg(c("upgrade")).contains("`cpm upgrade` isn't supported"));
        assert_eq!(c("--help"), Err(Stop::Help));
    }

    #[test]
    fn carton_forms() {
        let c = |a: &str| carton(&v(a), None);
        assert_eq!(ok(c("")), "install --local");
        assert_eq!(ok(c("install --deployment")), "install --local --frozen");
        assert!(msg(c("install --cached")).contains("caravan install --cached --local"));
        assert_eq!(ok(c("install --cpanfile cpanfile.dev")), "install --cpanfile cpanfile.dev --local");
        assert_eq!(ok(c("exec -- perl -e 1")), "exec -- perl -e 1");
        assert_eq!(ok(c("exec perl -e 1")), "exec -- perl -e 1");
        assert_eq!(ok(c("list")), "list");
        assert_eq!(ok(c("tree")), "tree");
        assert_eq!(ok(c("show Plack")), "info Plack");
        assert!(msg(c("check")).contains("`caravan install --frozen` installs"));
        assert_eq!(ok(c("bundle")), "package");
        assert!(msg(c("show Plack URI")).contains("takes one module"));
        assert!(msg(c("list --distfile")).contains("--distfile isn't supported"));
        assert_eq!(msg(c("update Plack")), "caravan carton: `carton update` isn't supported; it would rewrite cpanfile.snapshot by caravan's rules. Run `caravan update [MODULE]`.");
        assert!(msg(c("install --path x")).contains("caravan install --local"));
        assert!(msg(c("exec -Ilib perl")).contains("caravan exec -- perl -Ilib"));
        // PERL_CARTON_CPANFILE's cpanfile; --cpanfile wins
        let f = |a: &str| carton(&v(a), Some("cpanfile.dev"));
        assert_eq!(ok(f("install")), "install --cpanfile cpanfile.dev --local");
        assert_eq!(ok(f("install --cpanfile other")), "install --cpanfile other --local");
        assert_eq!(ok(f("exec perl -v")), "exec --cpanfile cpanfile.dev -- perl -v");
        assert_eq!(ok(f("list")), "list --cpanfile cpanfile.dev");
        assert_eq!(ok(f("show Plack")), "info --cpanfile cpanfile.dev Plack");
    }

    #[test]
    fn carmel_forms() {
        let c = |a: &str| carmel(&v(a), None);
        assert_eq!(ok(c("")), "install");
        assert_eq!(ok(c("install --frozen")), "install --frozen");
        assert_eq!(ok(c("rollout")), "install --frozen --local --with-test --with-develop");
        assert_eq!(ok(c("exec -- perl -v")), "exec -- perl -v");
        assert_eq!(ok(c("exec perl -v")), "exec -- perl -v");
        assert_eq!(msg(c("rollout -L elsewhere")), "caravan carmel: -L isn't supported; `carmel rollout` copies into the project's local/ (`caravan install --frozen --local`).");
        assert_eq!(ok(c("diff")), "diff");
        assert_eq!(ok(c("list")), "list");
        assert_eq!(ok(c("tree")), "tree");
        assert_eq!(ok(c("package")), "package");
        assert_eq!(ok(c("show Plack")), "info Plack");
        assert_eq!(ok(c("info Plack")), "info Plack");
        assert!(msg(c("show Plack URI")).contains("carmel show takes one module here (Plack URI). Run `caravan info --help`"));
        assert_eq!(ok(c("look Plack")), "look Plack");
        assert_eq!(ok(c("run perl -v")), "exec -- perl -v");
        assert!(msg(c("list -v")).contains("-v isn't supported"));
        assert_eq!(msg(c("update")), "caravan carmel: `carmel update` isn't supported; it would rewrite cpanfile.snapshot by caravan's rules. Run `caravan update [MODULE]`.");
        // PERL_CARMEL_CPANFILE's cpanfile
        let f = |a: &str| carmel(&v(a), Some("cpanfile.dev"));
        assert_eq!(ok(f("install --frozen")), "install --cpanfile cpanfile.dev --frozen");
        assert_eq!(ok(f("rollout")), "install --frozen --local --with-test --with-develop --cpanfile cpanfile.dev");
        assert_eq!(ok(f("exec perl -v")), "exec --cpanfile cpanfile.dev -- perl -v");
        assert_eq!(ok(f("tree")), "tree --cpanfile cpanfile.dev");
    }
}
