//! `bead cpm` (or bead invoked as `cpm`): cpm's `install` command on the library install it
//! shares with `bead lib install` (src/lib_install.rs).
//!
//! A thin shim: cpm's options are mapped onto that install's arguments (`-L DIR` or `-g`).
//! With no modules it installs the project's requirements (cpm.yml, cpanfile or META; all
//! phases' requires by default, as cpm does), preferring the versions in cpanfile.snapshot
//! when there is one. --sudo, which needs machinery bead doesn't have, is refused.
//!
//! It prints what cpm prints (src/event/cpm.rs): "DONE build Foo-1.0" per dist, "FAIL ..."
//! per failure, or the terminal progress, and "N distributions installed.", on stderr.

use std::path::Path;
use std::process::ExitCode;

use crate::cpanfile::CpanFile;
use crate::meta::Prereqs;
use crate::options::KeepSatisfying;
use crate::lib_install::{InstallArgs, InstallExtra};


pub fn main(argv: &[String]) -> ExitCode {
    match argv.first().map(String::as_str) {
        Some("install") => install(&argv[1..]),
        Some("version" | "--version" | "-V") => {
            println!("cpm (bead {}) {}", env!("CARGO_PKG_VERSION"), crate::NAME);
            ExitCode::SUCCESS
        }
        Some("help" | "--help" | "-h") => {
            print!("{}", crate::help::front_end_help("cpm"));
            ExitCode::SUCCESS
        }
        // cpm dies on these: exit 255
        None | Some("" | "0") => {
            eprintln!("Need subcommand, try `cpm --help`");
            ExitCode::from(255)
        }
        Some(c) => {
            let message = if c.starts_with('-') { "Missing subcommand".to_string() } else { format!("Unknown subcommand '{c}'") };
            eprintln!("{message}, try `cpm --help`");
            ExitCode::from(255)
        }
    }
}

fn install(args: &[String]) -> ExitCode {
    let mut a = InstallArgs::default();
    let mut x = InstallExtra { cascade: true, ..Default::default() };
    let mut local = "local".to_string();
    // --cpmfile / --cpanfile / --metafile: as in cpm, the last one given counts
    let mut dep_file: Option<DepFile> = None;
    let mut snapshot_resolver = false;
    let mut snapshot = "cpanfile.snapshot".to_string();
    // the top level's phases and relationships (cpm: all phases, requires only); they
    // don't change what dependencies pull in
    let mut with: std::collections::BTreeMap<&str, bool> =
        [("requires", true), ("recommends", false), ("suggests", false), ("configure", true), ("build", true), ("test", true), ("runtime", true), ("develop", true)].into_iter().collect();
    // cpm's own output: -v is its lines' detail, not the build commands' output
    let (mut verbose, mut progress, mut color) = (false, "auto".to_string(), None);
    let (mut top_level_phase, mut top_level_relationship) = (None, None);
    // as Getopt::Long: every bad option is reported, then the command exits 1
    let (opts, positional, mut bad) = getopt(args);
    let mut positional = positional;
    for (name, value) in opts {
        let k = name.as_str();
        macro_rules! need {
            () => {
                value.unwrap_or_default()
            };
        }
        match k {
            "--local-lib-contained" => local = need!(),
            "--global" => a.global = true,
            // bead's own: the perl to install for (a path or a version)
            "--perl" => a.perl = Some(need!()),
            "--workers" => a.jobs = need!().parse().ok(),
            "--test" => a.test = true,
            "--no-test" => a.test = false,
            "--cpmfile" => dep_file = Some(DepFile::Cpmfile(need!())),
            "--cpanfile" => dep_file = Some(DepFile::Cpanfile(need!())),
            "--metafile" => dep_file = Some(DepFile::Metafile(need!())),
            "--final-install" => match need!().as_str() {
                "all" => x.final_install_all = true,
                "runtime" => x.final_install_all = false,
                v => {
                    eprintln!("Unknown --final-install mode '{v}' (expected: runtime, all)");
                    bad = true;
                }
            },
            "--snapshot" => snapshot = need!(),
            "--resolver" => {
                let spec = need!();
                // `snapshot`: the snapshot's packages, looked up where it's listed
                if spec.eq_ignore_ascii_case("snapshot") {
                    snapshot_resolver = true;
                    a.resolver.push("snapshot".into());
                } else {
                    a.resolver.push(spec);
                }
            }
            "--mirror" => a.mirror.push(need!()),
            "--mirror-only" => a.mirror_only = true,
            "--dev" => x.dev = true,
            // as cpm: the targets are installed even if satisfied, from a build there is (cpm
            // #309); what they need to build isn't built again
            "--reinstall" => {
                a.reinstall = true;
                x.reinstall_from_builds = true;
            }
            "--pp" => x.pure_perl = true,
            "--man-pages" => x.man_pages = true,
            "--feature" => a.features.push(need!()),
            "--show-build-log-on-failure" => a.show_logs = true,
            "--verbose" => verbose = true,
            "--progress" => match need!().as_str() {
                p @ ("auto" | "tty" | "plain") => progress = p.to_string(),
                p => {
                    eprintln!("Unknown --progress mode '{p}' (expected: auto, tty, plain)");
                    bad = true;
                }
            },
            "--color" => color = Some(true),
            "--no-color" => color = Some(false),
            "--configure-timeout" => x.configure_timeout = need!().parse().ok(),
            "--build-timeout" => x.build_timeout = need!().parse().ok(),
            "--test-timeout" => x.test_timeout = need!().parse().ok(),
            "--with-all" => {
                eprintln!("{k} is deprecated; use --top-level-phase and/or --top-level-relationship instead.");
                with.values_mut().for_each(|v| *v = true)
            }
            // the last one given counts, and replaces what the deprecated options chose
            "--top-level-phase" => top_level_phase = Some(need!()),
            "--top-level-relationship" => top_level_relationship = Some(need!()),
            "--home" => {
                need!();
            }
            "--no-static-install" => x.no_static_install = true,
            "--static-install" => x.no_static_install = false,
            "--use-install-command" => x.use_install_command = true,
            "--no-use-install-command" => x.use_install_command = false,
            "--default-resolvers" => x.default_resolvers = Some(true),
            "--no-default-resolvers" => x.default_resolvers = Some(false),
            // cpm's own machinery, which bead has no counterpart of
            "--prebuilt" | "--no-prebuilt" | "--retry" | "--no-retry" | "--show-progress" | "--no-show-progress" | "--exclude-vendor" | "--no-exclude-vendor"
            | "--report-perl-version" | "--no-report-perl-version" | "--http-backend" => {}
            "--target-perl" => x.target_perl = Some(need!()),
            "--experimental-config" => {
                if let Err(e) = experimental_config(&need!()) {
                    eprintln!("{e}");
                    return ExitCode::from(1);
                }
            }
            "--sudo" => {
                eprintln!("{k} isn't supported by bead's cpm");
                return ExitCode::from(2);
            }
            "--help" => {
                print!("{}", crate::help::front_end_help("cpm"));
                return ExitCode::SUCCESS;
            }
            _ => {
                let on = k.starts_with("--with-");
                let name = k.trim_start_matches("--with-").trim_start_matches("--without-");
                eprintln!("{k} is deprecated; use --top-level-phase and/or --top-level-relationship instead.");
                *with.get_mut(name).expect("a phase or relationship: the only other options") = on;
            }
        }
    }
    if bad {
        return ExitCode::from(1);
    }
    for (given, phases) in [(top_level_phase, true), (top_level_relationship, false)] {
        let Some(given) = given else { continue };
        let known: &[&str] = if phases { &["configure", "build", "test", "runtime", "develop"] } else { &["requires", "recommends", "suggests"] };
        known.iter().for_each(|n| *with.get_mut(n).unwrap() = false);
        for n in given.split(',') {
            match with.get_mut(n).filter(|_| known.contains(&n)) {
                Some(v) => *v = true,
                // cpm dies here
                None => {
                    eprintln!("Unknown --top-level-{} '{n}' (expected: {})", if phases { "phase" } else { "relationship" }, known.join(", "));
                    return ExitCode::from(255);
                }
            }
        }
    }
    // `-` first: the modules are read from stdin, the rest of the arguments ignored, as cpm
    // reads them (blank lines and # comments skipped, whitespace between them); none: done
    if positional.first().is_some_and(|p| p == "-") {
        let mut text = String::new();
        if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text) {
            eprintln!("reading the modules from stdin: {e}");
            return ExitCode::from(1);
        }
        positional = modules_from(&text);
        if positional.is_empty() {
            return ExitCode::SUCCESS;
        }
    }
    for p in &positional {
        push_target(p, &mut a, &mut x);
    }
    let tty = match progress.as_str() {
        "tty" => true,
        "plain" => false,
        _ => crate::event::cpm::tty_default(verbose),
    };
    crate::event::cpm::set_mode(crate::event::cpm::Mode {
        verbose,
        tty,
        color: color.unwrap_or_else(|| std::io::IsTerminal::is_terminal(&std::io::stdout())),
        test: a.test,
        workers: a.jobs.unwrap_or_else(|| crate::options::Options::default().jobs).max(1),
    });
    // the snapshot's index, in memory: no 02packages file is written for it
    if snapshot_resolver {
        match crate::project::snapshot_index(Path::new(&snapshot)) {
            Ok(idx) => x.resolver_pins = Some(idx),
            Err(e) => {
                eprintln!("{e:#}");
                return ExitCode::from(1);
            }
        }
    }
    // --reinstall installs a target even if what's there satisfies it
    let from_cpanfile = a.targets.is_empty();
    x.keep_satisfying_targets = match (a.reinstall, from_cpanfile) {
        (true, _) => KeepSatisfying::No,
        (false, true) => KeepSatisfying::All,
        (false, false) => KeepSatisfying::Ranged,
    };
    if a.global && x.target_perl.is_some() {
        eprintln!("--target-perl option conflicts with --global option");
        return ExitCode::from(255);
    }
    if !a.global {
        a.local_lib = Some(local);
    }

    if a.targets.is_empty() {
        // the project's requirements become the targets
        // like cpm: the satisfied requirements aren't news; it says when they all are
        x.quiet_satisfied_targets = true;
        let (_, prereqs, cf) = match dependency_file(dep_file, &a) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{e:#}");
                return ExitCode::from(1);
            }
        };
        let mut reqs = crate::requirements::Requirements::default();
        for phase in ["configure", "build", "test", "runtime", "develop"].into_iter().filter(|p| with[p]) {
            for rel in ["requires", "recommends", "suggests"].into_iter().filter(|r| with[r]) {
                for (m, v) in prereqs.get(phase, rel).into_iter().flatten() {
                    reqs.add(m, v);
                }
            }
        }
        x.perl_req = reqs.map.get("perl").filter(|v| !v.is_empty() && *v != "0").cloned();
        if a.mirror.is_empty()
            && let Some(cf) = &cf
        {
            a.mirror = cf.mirrors.clone();
        }
        x.cpanfile = cf;
        a.targets = reqs.map.iter().filter(|(m, _)| *m != "perl").map(|(m, v)| if v.is_empty() || v == "0" { m.clone() } else { format!("{m}~{v}") }).collect();
        if a.targets.is_empty() {
            // a perl requirement alone is still checked, against --target-perl's
            if x.perl_req.is_none() {
                eprintln!("All requirements are satisfied.");
                return ExitCode::SUCCESS;
            }
            x.nothing_to_install = Some("All requirements are satisfied.".into());
        }
        // like cpm: the snapshot's versions first, then the usual lookups
        if Path::new(&snapshot).is_file() {
            eprintln!("Loading distributions from {snapshot}...");
            match crate::project::snapshot_index(Path::new(&snapshot)) {
                Ok(idx) => x.pins = Some(idx),
                Err(e) => {
                    eprintln!("{e:#}");
                    return ExitCode::from(1);
                }
            }
        }
    }
    // cpm's default mirror, which keeps every release (a snapshot can pin deleted ones)
    if a.mirror.is_empty() {
        a.mirror.push("https://cpan.metacpan.org/".into());
    }
    crate::lib_install::install_with(a, x)
}

/// cpm's --experimental-config FILE: a JSON file whose `distribution_custom` list gives
/// build settings by a pattern on the dist's URL. It's read and checked as cpm reads it (a
/// file that isn't there or isn't JSON is an error), and its settings are ignored with a
/// warning: bead's per-distribution build settings are distroprefs (BEAD_DISTROPREFS), and
/// a cpanfile's configure_args and env.
fn experimental_config(path: &str) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("invalid json file, {path}: {e}"))?;
    let n = v.get("distribution_custom").and_then(|c| c.as_array()).map_or(0, Vec::len);
    if n > 0 {
        eprintln!("WARN bead ignores --experimental-config's distribution_custom ({n} {}); use distroprefs (BEAD_DISTROPREFS) for per-distribution build settings", if n == 1 { "entry" } else { "entries" });
    }
    Ok(())
}

/// The modules `cpm install -` reads from stdin: every word of each line, but for blank lines
/// and `#` comment lines (App::cpm::CLI's read_argv_from_stdin)
fn modules_from(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).flat_map(str::split_whitespace).map(String::from).collect()
}

/// A module argument; `Module@dev`: that module's dev releases count
fn push_target(arg: &str, a: &mut InstallArgs, x: &mut InstallExtra) {
    match arg.strip_suffix("@dev") {
        Some(m) if !m.contains('/') => {
            x.dev_modules.push(m.to_string());
            a.targets.push(m.to_string());
        }
        _ => a.targets.push(arg.to_string()),
    }
}

/// A requirements file named on the command line
enum DepFile {
    Cpmfile(String),
    Cpanfile(String),
    Metafile(String),
}

/// Where a project's requirements come from, as cpm looks (App::cpm::CLI's
/// locate_dependency_file): --cpmfile / --cpanfile / --metafile, else ./cpm.yml,
/// ./cpanfile, a static ./META.json, or Build.PL / Makefile.PL run in place (MYMETA.json).
fn dependency_file(file: Option<DepFile>, a: &InstallArgs) -> anyhow::Result<(String, Prereqs, Option<CpanFile>)> {
    // the real perl, once: a plenv shim on PATH costs a shell and plenv per run (~40ms)
    let perl = match a.perl.as_deref() {
        Some(p) => crate::perls::resolve(p, None)?,
        None => None,
    }
    .or_else(|| crate::perl::which("perl"))
    .map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p));
    let loading = |path: &str| eprintln!("Loading requirements from {path}...");
    let from_cpanfile = |path: String| -> anyhow::Result<_> {
        loading(&path);
        let mut cf = CpanFile::load(Path::new(&path), perl.as_deref())?;
        // a relative file: mirror in it is next to the cpanfile's real path, as its file:
        // urls are; --mirror stays relative to the working directory
        cf.absolute_mirrors(Path::new(&path))?;
        let prereqs = cf.prereqs_with(&a.features).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
        Ok((path, prereqs, Some(cf)))
    };
    let from_meta = |path: &str, meta: crate::meta::Meta| -> anyhow::Result<_> {
        loading(path);
        let chosen: Vec<String> = meta.features.iter().map(|f| f.name.clone()).filter(|n| a.all_features || a.features.contains(n)).collect();
        let p = meta.effective_prereqs(&chosen).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
        Ok((path.to_string(), p, None))
    };
    // a cpmfile goes into the model a cpanfile does, so its sources, features and pins work the same
    let from_cpmfile = |path: String| -> anyhow::Result<_> {
        loading(&path);
        let cf = crate::cpmfile::load(Path::new(&path))?;
        let prereqs = cf.prereqs_with(&a.features).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
        Ok((path, prereqs, Some(cf)))
    };
    match file {
        Some(DepFile::Cpmfile(path)) => return from_cpmfile(path),
        Some(DepFile::Cpanfile(path)) => return from_cpanfile(path),
        Some(DepFile::Metafile(path)) => return from_meta(&path, crate::meta::Meta::load(Path::new(&path))?),
        None => {}
    }
    if Path::new("cpm.yml").is_file() {
        return from_cpmfile("cpm.yml".into());
    }
    if Path::new("cpanfile").is_file() {
        return from_cpanfile("cpanfile".into());
    }
    if let Ok(meta) = crate::meta::Meta::load(Path::new("META.json"))
        && meta.dynamic_config == Some(false)
    {
        return from_meta("META.json", meta);
    }
    for script in ["Build.PL", "Makefile.PL"] {
        if Path::new(script).is_file() {
            let perl = perl.clone().ok_or_else(|| anyhow::anyhow!("Running {script} needs perl"))?;
            eprintln!("Executing {script} to generate MYMETA.json and to determine requirements...");
            let mut cmd = std::process::Command::new(&perl);
            cmd.arg(script).env("PERL_MM_USE_DEFAULT", "1").stdout(std::process::Stdio::null());
            // like cpm: what's already in -L DIR (Module::Build, say) is there for the script
            if let Some(lib) = &a.local_lib {
                let dir = format!("{}/lib/perl5", std::path::absolute(lib).unwrap_or_else(|_| lib.into()).display());
                let old = std::env::var("PERL5LIB").unwrap_or_default();
                cmd.env("PERL5LIB", if old.is_empty() { dir } else { format!("{dir}:{old}") });
            }
            let ok = cmd.status()?.success();
            if !ok {
                anyhow::bail!("{script} failed");
            }
            // MYMETA.yml when that's all the configure wrote (an old Module::Install or MakeMaker)
            let name = if Path::new("MYMETA.json").is_file() || !Path::new("MYMETA.yml").is_file() { "MYMETA.json" } else { "MYMETA.yml" };
            return from_meta(name, crate::meta::Meta::load(Path::new(name))?);
        }
    }
    anyhow::bail!("There's no cpm.yml or cpanfile here (or a static META.json, Build.PL or Makefile.PL) to install from")
}

/// What a `cpm install` option takes
#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Nothing,
    /// `!`: --no-NAME and --noNAME turn it off
    Negatable,
    Str,
    Int,
}

/// cpm install's options, as App::cpm::CLI gives them to Getopt::Long: the names (a
/// one-letter name is the short option), and what each takes. The first long name is the
/// one `getopt` reports. `perl`, `sudo` and `h|help` are bead's own.
const OPTIONS: &[(&[&str], Takes)] = {
    use Takes::*;
    &[
        (&["L", "local-lib-contained"], Str),
        (&["color"], Negatable),
        (&["g", "global"], Nothing),
        (&["mirror"], Str),
        (&["v", "verbose"], Nothing),
        (&["w", "workers"], Int),
        (&["target-perl"], Str),
        (&["test"], Negatable),
        (&["cpanfile"], Str),
        (&["cpmfile"], Str),
        (&["metafile"], Str),
        (&["snapshot"], Str),
        (&["r", "resolver"], Str),
        (&["default-resolvers"], Negatable),
        (&["mirror-only"], Nothing),
        (&["dev"], Nothing),
        (&["man-pages"], Nothing),
        (&["home"], Str),
        (&["retry"], Negatable),
        (&["exclude-vendor"], Negatable),
        (&["configure-timeout"], Int),
        (&["build-timeout"], Int),
        (&["test-timeout"], Int),
        (&["final-install"], Str),
        (&["progress"], Str),
        (&["show-progress"], Negatable),
        (&["prebuilt"], Negatable),
        (&["reinstall"], Nothing),
        (&["pp", "pureperl", "pureperl-only"], Nothing),
        (&["static-install"], Negatable),
        (&["use-install-command"], Negatable),
        (&["report-perl-version"], Negatable),
        (&["top-level-phase"], Str),
        (&["top-level-relationship"], Str),
        (&["with-all"], Nothing),
        (&["with-requires"], Nothing),
        (&["without-requires"], Nothing),
        (&["with-recommends"], Nothing),
        (&["without-recommends"], Nothing),
        (&["with-suggests"], Nothing),
        (&["without-suggests"], Nothing),
        (&["with-configure"], Nothing),
        (&["without-configure"], Nothing),
        (&["with-build"], Nothing),
        (&["without-build"], Nothing),
        (&["with-test"], Nothing),
        (&["without-test"], Nothing),
        (&["with-runtime"], Nothing),
        (&["without-runtime"], Nothing),
        (&["with-develop"], Nothing),
        (&["without-develop"], Nothing),
        (&["feature"], Str),
        (&["show-build-log-on-failure"], Nothing),
        (&["experimental-config"], Str),
        (&["http-backend"], Str),
        (&["perl"], Str),
        (&["sudo"], Nothing),
        (&["h", "help"], Nothing),
    ]
};

/// `args` read as Getopt::Long reads them for cpm (`no_auto_abbrev no_ignore_case bundling`):
/// long options take `--name value` or `--name=value`, one-letter options bundle after one
/// dash with a value right behind its letter or in the next argument (`-gv`, `-w4`,
/// `-Llocal`), options and modules mix, and `--` ends the options. Each option comes back
/// as `--NAME` (or `--no-NAME`), NAME its first long name, with its value; then the other
/// arguments; then whether an option was refused, each said on stderr as Getopt::Long does.
fn getopt(args: &[String]) -> (Vec<(String, Option<String>)>, Vec<String>, bool) {
    let long = |name: &str| OPTIONS.iter().find(|(names, _)| names.iter().any(|n| n.len() > 1 && *n == name));
    let short = |c: char| OPTIONS.iter().find(|(names, _)| names.iter().any(|n| n.len() == 1 && n.starts_with(c)));
    let canonical = |names: &[&str]| format!("--{}", names.iter().find(|n| n.len() > 1).unwrap_or(&names[0]));
    let (mut opts, mut rest, mut bad) = (vec![], vec![], false);
    let mut it = args.iter();
    // an option's value: what's behind it in the same argument, else the next argument
    let value = |typed: &str, takes: Takes, inline: Option<&str>, it: &mut std::slice::Iter<String>| -> Option<String> {
        let Some(v) = inline.map(str::to_string).or_else(|| it.next().cloned()) else {
            eprintln!("Option {typed} requires an argument");
            return None;
        };
        let digits = v.strip_prefix(['-', '+']).unwrap_or(&v);
        if takes == Takes::Int && (digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit())) {
            eprintln!("Value \"{v}\" invalid for option {typed} (number expected)");
            return None;
        }
        Some(v)
    };
    while let Some(arg) = it.next() {
        if arg == "--" {
            rest.extend(it.by_ref().cloned());
        } else if let Some(body) = arg.strip_prefix("--") {
            let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v)));
            let negated = name.strip_prefix("no-").or_else(|| name.strip_prefix("no")).and_then(long).filter(|(_, t)| *t == Takes::Negatable);
            match (long(name), negated) {
                (Some((names, takes @ (Takes::Str | Takes::Int))), _) => match value(name, *takes, inline, &mut it) {
                    Some(v) => opts.push((canonical(names), Some(v))),
                    None => bad = true,
                },
                (Some(_), _) | (None, Some(_)) if inline.is_some() => {
                    eprintln!("Option {name} does not take an argument");
                    bad = true;
                }
                (Some((names, _)), _) => opts.push((canonical(names), None)),
                (None, Some((names, _))) => opts.push((canonical(names).replacen("--", "--no-", 1), None)),
                (None, None) => {
                    eprintln!("Unknown option: {name}");
                    bad = true;
                }
            }
        } else if let Some(bundle) = arg.strip_prefix('-').filter(|b| !b.is_empty()) {
            let mut chars = bundle.char_indices();
            while let Some((i, c)) = chars.next() {
                match short(c) {
                    Some((names, takes @ (Takes::Str | Takes::Int))) => {
                        let behind = &bundle[i + c.len_utf8()..];
                        match value(&c.to_string(), *takes, (!behind.is_empty()).then_some(behind), &mut it) {
                            Some(v) => opts.push((canonical(names), Some(v))),
                            None => bad = true,
                        }
                        break;
                    }
                    Some((names, _)) => opts.push((canonical(names), None)),
                    None => {
                        eprintln!("Unknown option: {c}");
                        bad = true;
                    }
                }
            }
        } else {
            rest.push(arg.clone());
        }
    }
    (opts, rest, bad)
}

/// Split like a POSIX shell (ExtUtils::Helpers::split_like_shell): whitespace separates
/// words; single quotes, double quotes and backslashes quote.
fn split_like_shell(s: &str) -> Vec<String> {
    let mut words = vec![];
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                in_word = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(n @ ('"' | '\\' | '$' | '`')) => cur.push(n),
                            Some(n) => {
                                cur.push('\\');
                                cur.push(n);
                            }
                            None => cur.push('\\'),
                        },
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                in_word = true;
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    words
}

/// The install base an active local::lib gives (cpm's implicit_install_base): PERL_MM_OPT's
/// INSTALL_BASE=DIR, then PERL_MB_OPT's --install_base DIR, which wins, as in cpm.
pub(crate) fn implicit_install_base(mm_opt: Option<&str>, mb_opt: Option<&str>) -> Option<String> {
    let mut base = None;
    for w in split_like_shell(mm_opt.unwrap_or("")) {
        if let Some(b) = w.strip_prefix("INSTALL_BASE=").filter(|b| !b.is_empty()) {
            base = Some(b.to_string());
        }
    }
    let mut it = split_like_shell(mb_opt.unwrap_or("")).into_iter();
    while let Some(w) = it.next() {
        if w == "--install_base" {
            if let Some(b) = it.next() {
                base = Some(b);
            }
        } else if let Some(b) = w.strip_prefix("--install_base=").filter(|b| !b.is_empty()) {
            base = Some(b.to_string());
        }
    }
    base
}

#[cfg(test)]
mod install_base_tests {
    #[test]
    fn getopt_as_cpm_reads_it() {
        let run = |args: &[&str]| {
            let (opts, rest, bad) = getopt(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
            (opts.into_iter().map(|(n, v)| v.map_or(n.clone(), |v| format!("{n}={v}"))).collect::<Vec<_>>().join(" "), rest.join(" "), bad)
        };
        assert_eq!(run(&["-gv", "-w4", "-Llocal", "Foo", "-w", "2", "--workers=3"]), ("--global --verbose --workers=4 --local-lib-contained=local --workers=2 --workers=3".into(), "Foo".into(), false));
        assert_eq!(run(&["--notest", "--no-color", "--test", "--pureperl-only", "--", "-g"]), ("--no-test --no-color --test --pp".into(), "-g".into(), false));
        // not negatable, an abbreviation, another case, a long name after one dash
        for bad in [&["--no-dev"][..], &["--verb"], &["-G"], &["-pp"], &["-w", "x"], &["--workers"], &["--global=1"]] {
            assert!(run(bad).2, "{bad:?}");
        }
        assert_eq!(run(&["-", "-x", "A"]), (String::new(), "- A".into(), true));
    }

    use super::*;

    #[test]
    fn implicit_install_base_from_local_lib() {
        assert_eq!(implicit_install_base(None, None), None);
        assert_eq!(implicit_install_base(Some("INSTALL_BASE=/home/u/perl5"), None).as_deref(), Some("/home/u/perl5"));
        // local::lib's PERL_MB_OPT quotes the path
        assert_eq!(implicit_install_base(None, Some("--install_base \"/home/u/my perl5\"")).as_deref(), Some("/home/u/my perl5"));
        assert_eq!(implicit_install_base(None, Some("--install_base=/b")).as_deref(), Some("/b"));
        assert_eq!(implicit_install_base(Some("INSTALL_BASE=/a"), Some("--install_base /b")).as_deref(), Some("/b"));
        assert_eq!(implicit_install_base(Some("INSTALLDIRS=site"), Some("--installdirs site")), None);
        assert_eq!(split_like_shell(r#"a 'b c' "d\"e" f\ g"#), vec!["a", "b c", "d\"e", "f g"]);
    }
}
