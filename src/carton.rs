//! `bead carton` (or a `carton` symlink): Carton's commands on Carmel's machinery.
//!
//! Resolution, the artifact repository and cpanfile.snapshot are Carmel's. What's Carton's:
//! `install` always materializes `local/` (next to the cpanfile, or `--path` /
//! PERL_CARTON_PATH), PERL_CARTON_CPANFILE / PERL_CARTON_MIRROR, `--without`,
//! `--deployment`, `--cached`, the snapshot-based `list` / `tree` / `show` / `check`, and
//! the plain `exec` (local/lib/perl5 on PERL5LIB, local/bin on PATH).
//!
//! Deliberately not carried over: `fatpack`, `exec -Ilib` (use `exec perl -Ilib`),
//! a `--without` install truncating the snapshot (it always pins the whole cpanfile;
//! `--without` only decides what goes into local/), and `.carmel/` in the project.

use super::*;

pub struct Settings {
    /// --cpanfile or PERL_CARTON_CPANFILE
    pub cpanfile: Option<PathBuf>,
    /// PERL_CARTON_MIRROR, or vendor/cache with --cached
    pub mirror: Option<String>,
    /// the mirror's 02packages, not cpanmetadb or MetaCPAN: PERL_CARTON_MIRROR, --cached
    pub mirror_only: bool,
    /// CPAN's 02packages and archives after the mirror: PERL_CARTON_MIRROR, as real Carton
    /// passes cpanm its mirror and cpan.metacpan.org with --mirror-only
    pub cpan_fallback: bool,
    /// --without: phases (develop, test) and feature names left out of local/
    pub without: Vec<String>,
    /// where `install` materializes: --path, PERL_CARTON_PATH, or <cpanfile dir>/local
    pub install_path: PathBuf,
}

/// Carton exits 255 on errors.
fn fail(e: impl std::fmt::Display) -> ExitCode {
    // messages shared with Carmel name its commands
    let msg = e.to_string().replace("`carmel ", "`carton ").replace("carmel install --frozen", "carton install --deployment");
    if msg.ends_with('\n') {
        eprint!("{msg}");
    } else {
        eprintln!("{msg}");
    }
    ExitCode::from(255)
}

/// Carton's global options: -h, -v (--version), --verbose. `None`: not one.
fn global_option(a: &str, verbose: &mut bool) -> Option<Option<&'static str>> {
    match a {
        "-h" | "--help" => Some(Some("help")),
        "-v" | "--version" => Some(Some("version")),
        "--verbose" => {
            *verbose = true;
            Some(None)
        }
        "--no-verbose" | "--noverbose" => {
            *verbose = false;
            Some(None)
        }
        _ => None,
    }
}

pub fn main(mut args: Vec<String>) -> ExitCode {
    let mut verbose = false;
    let mut front = vec![];
    // global options, before the command
    while let Some(a) = args.first() {
        let Some(cmd) = global_option(a, &mut verbose) else { break };
        front.extend(cmd.map(String::from));
        args.remove(0);
    }
    front.extend(args);
    let mut args = front;
    let cmd = if args.is_empty() { "install".to_string() } else { args.remove(0) };
    // and after it, as Carton's Getopt::Long reads them anywhere (Carton #105, #292): for
    // exec and run only up to the command to run, whose own options they are
    let mut topic = None;
    let mut rest = vec![];
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--" || ((cmd == "exec" || cmd == "run") && !a.starts_with('-')) {
            rest.push(a);
            rest.extend(it.by_ref());
            break;
        }
        match global_option(&a, &mut verbose) {
            Some(t) => topic = topic.or(t),
            None => rest.push(a),
        }
    }
    let args = rest;
    // `carton install -h` is `carton help install`, `carton install -v` the version
    match topic {
        Some("help") if cmd != "help" => return help(Some(&cmd)),
        Some("version") if cmd != "help" => return main(vec!["version".into()]),
        _ => {}
    }
    match cmd.as_str() {
        "help" => help(args.first().map(|s| s.as_str())),
        "version" => {
            println!("carton v{} ({})", env!("CARGO_PKG_VERSION"), crate::NAME);
            ExitCode::SUCCESS
        }
        "exec" | "run" => exec(args, verbose),
        "fatpack" => fail("carton fatpack is not supported: install bead (or carton) where you deploy.\n"),
        "install" | "update" | "check" | "list" | "tree" | "show" | "bundle" => match run(&cmd, args, verbose) {
            Ok(code) => code,
            Err(e) => fail(e),
        },
        other => {
            eprintln!("Could not find command '{other}'\n");
            print!("{USAGE}");
            ExitCode::from(255)
        }
    }
}

struct Opts {
    cpanfile: Option<String>,
    path: Option<String>,
    without: Vec<String>,
    deployment: bool,
    cached: bool,
    distfile: bool,
    rest: Vec<String>,
}

fn parse(cmd: &str, args: Vec<String>) -> Result<Opts> {
    let mut o = Opts { cpanfile: None, path: None, without: vec![], deployment: false, cached: false, distfile: false, rest: vec![] };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let mut value = |what: &str| inline.clone().or_else(|| it.next()).ok_or_else(|| anyhow!("Option {what} requires an argument\n"));
        match (cmd, name.as_str()) {
            // every command that reads the cpanfile or its snapshot (bundle too: Carton #286)
            ("install" | "check" | "update" | "list" | "tree" | "show" | "bundle", "--cpanfile") => o.cpanfile = Some(value("cpanfile")?),
            ("install", "-p" | "--path") => o.path = Some(value("path")?),
            ("install", "--without") => o.without.extend(value("without")?.split(',').map(String::from)),
            ("install", "--deployment") => o.deployment = true,
            ("install", "--no-deployment") => o.deployment = false,
            ("install", "--cached") => o.cached = true,
            ("install", "--no-cached") => o.cached = false,
            ("list", "--distfile") => o.distfile = true,
            (_, s) if s.starts_with('-') && s.len() > 1 => bail!("Unknown option: {}\n", s.trim_start_matches('-')),
            _ => o.rest.push(a),
        }
    }
    Ok(o)
}

/// A path Carton would use: it tests --path, --cpanfile, PERL_CARTON_PATH and
/// PERL_CARTON_CPANFILE for Perl truth, so "" and "0" mean the default.
fn carton_path(v: Option<String>) -> Option<String> {
    v.filter(|v| !v.is_empty() && v != "0")
}

/// The App, set up the way Carton finds things.
fn app(o: &Opts, verbose: bool) -> Result<App> {
    let mut app = App::new(verbose, crate::context::Ctx::default());
    let cpanfile = carton_path(o.cpanfile.clone()).or_else(|| carton_path(std::env::var("PERL_CARTON_CPANFILE").ok())).map(|p| std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p)));
    app.carton = Some(Settings { cpanfile, mirror: None, mirror_only: false, cpan_fallback: false, without: o.without.clone(), install_path: PathBuf::new() });
    let cpanfile = app.cpanfile_path();
    if cpanfile.exists() && !cpanfile.is_file() {
        bail!("Can't use cpanfile {}: {}\n", cpanfile.display(), crate::cpanfile::NOT_A_FILE);
    }
    if !cpanfile.is_file() {
        bail!("Can't locate cpanfile: {}\n", cpanfile.display());
    }
    let root = std::path::absolute(&cpanfile)?.parent().map(Path::to_path_buf).unwrap_or_else(cwd);
    let install_path = match carton_path(o.path.clone()).or_else(|| carton_path(std::env::var("PERL_CARTON_PATH").ok())) {
        Some(p) => std::path::absolute(p)?,
        None => root.join("local"),
    };
    let (mirror, cpan_fallback) = if o.cached {
        (Some(crate::http::file_url(&root.join("vendor/cache"))), false)
    } else {
        // a plain directory works too
        let m = std::env::var("PERL_CARTON_MIRROR").ok().filter(|m| !m.is_empty()).map(|m| {
            if m.contains("://") {
                m
            } else {
                std::path::absolute(&m).map(|p| crate::http::file_url(&p)).unwrap_or(m)
            }
        });
        let fallback = m.is_some();
        (m, fallback)
    };
    let s = app.carton.as_mut().unwrap();
    s.install_path = install_path;
    s.mirror_only = mirror.is_some();
    s.mirror = mirror;
    s.cpan_fallback = cpan_fallback;
    Ok(app)
}

fn snapshot_required(app: &App) -> Result<Snapshot> {
    app.snapshot()?.ok_or_else(|| anyhow!("Can't find cpanfile.snapshot: Run `carton install` to build the snapshot file.\n"))
}

fn run(cmd: &str, args: Vec<String>, verbose: bool) -> Result<ExitCode> {
    let o = parse(cmd, args)?;
    let app = app(&o, verbose)?;
    let cpanfile = app.cpanfile_path();
    match cmd {
        "install" => {
            let before = app.snapshot()?;
            if o.deployment {
                if before.is_none() {
                    bail!("--deployment requires cpanfile.snapshot: Run `carton install` and make sure cpanfile.snapshot is checked into your version control.\n");
                }
                println!("Installing modules using {} (deployment mode)", cpanfile.display());
                app.frozen.set(true);
            } else {
                println!("Installing modules using {}", cpanfile.display());
            }
            app.prefer_latest.set(true);
            match &before {
                Some(s) => app.update_dependencies(app.requirements()?, Some(s))?,
                None => app.update_or_install(None, &[])?,
            }
            // --deployment leaves the snapshot as it was: no changes to report
            if let Some(b) = before.as_ref().filter(|_| !app.frozen.get()) {
                report_changes(b, &app.snapshot()?.unwrap_or_default());
            }
            println!("Complete! Modules were installed into {}", app.carton.as_ref().unwrap().install_path.display());
        }
        "update" => {
            let snapshot = snapshot_required(&app)?;
            // module names only, as Carton has them (Foo@1.0 is no module)
            for m in &o.rest {
                if snapshot.find_module(m).is_none() && !app.core().contains_key(m.as_str()) {
                    bail!("Could not find module {m}.\n");
                }
            }
            // core modules stay with perl
            let modules: Vec<String> = o.rest.iter().filter(|m| snapshot.find_module(m).is_some()).cloned().collect();
            if !o.rest.is_empty() && modules.is_empty() {
                return Ok(ExitCode::SUCCESS);
            }
            app.update_or_install(Some(&snapshot), &modules)?;
            report_changes(&snapshot, &app.snapshot()?.unwrap_or_default());
            println!("Complete! Modules were installed into {}", app.carton.as_ref().unwrap().install_path.display());
        }
        "list" => {
            let snapshot = snapshot_required(&app)?;
            let mut dists: Vec<&SnapshotDist> = snapshot.dists.iter().collect();
            dists.sort_by(|a, b| a.name.cmp(&b.name));
            for d in dists {
                println!("{}", if o.distfile { &d.pathname } else { &d.name });
            }
        }
        "show" => {
            let snapshot = snapshot_required(&app)?;
            for m in &o.rest {
                let d = snapshot.find_module(m).ok_or_else(|| anyhow!("Couldn't locate {m} in cpanfile.snapshot\n"))?;
                println!("{}", d.name);
            }
        }
        "tree" => {
            let snapshot = snapshot_required(&app)?;
            let mut seen = HashSet::new();
            for m in app.requirements()?.map.keys() {
                tree(&snapshot, m, 0, &mut seen);
            }
        }
        "check" => return check(&app),
        "bundle" => {
            snapshot_required(&app)?;
            println!("Bundling modules using {}", cpanfile.display());
            app.cmd_package()?;
        }
        _ => unreachable!(),
    }
    Ok(ExitCode::SUCCESS)
}

/// What an install or update changed in the snapshot, one line per distribution.
fn report_changes(old: &Snapshot, new: &Snapshot) {
    let info = SnapshotDist::info;
    let olds: BTreeMap<String, crate::dist::DistnameInfo> = old.dists.iter().map(|d| (info(d).dist.clone(), info(d))).collect();
    let news: BTreeMap<String, crate::dist::DistnameInfo> = new.dists.iter().map(|d| (info(d).dist.clone(), info(d))).collect();
    for (dist, n) in &news {
        match olds.get(dist) {
            None => println!("Added {}", n.distvname),
            Some(o) if o.distvname != n.distvname => {
                let up = Version::parse(&n.version).zip(Version::parse(&o.version)).is_none_or(|(a, b)| a > b);
                println!("{} {} -> {}", if up { "Upgraded" } else { "Downgraded" }, o.distvname, n.distvname);
            }
            _ => {}
        }
    }
    for (dist, o) in &olds {
        if !news.contains_key(dist) {
            println!("Removed {}", o.distvname);
        }
    }
}

/// Carton's tree: modules as the cpanfile and the dists' requirements name them, each
/// distribution once; core modules (not in the snapshot) end a branch.
fn tree(snapshot: &Snapshot, module: &str, depth: usize, seen: &mut HashSet<String>) {
    let Some(d) = snapshot.find_module(module) else { return };
    if !seen.insert(d.name.clone()) {
        return;
    }
    println!("{}{} ({})", " ".repeat(depth), module, d.name);
    for m in d.requirements.keys() {
        tree(snapshot, m, depth + 1, seen);
    }
}

/// Does the snapshot (or core) satisfy the cpanfile?
fn check(app: &App) -> Result<ExitCode> {
    let snapshot = snapshot_required(app)?;
    let reqs = app.requirements()?;
    let mut missing = vec![];
    for (module, want) in &reqs.map {
        if module == "perl" {
            continue;
        }
        let have = match snapshot.find_module(module) {
            Some(d) => Some(d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into())),
            None => app.core().get(module).map(|v| if v.is_empty() { "0".to_string() } else { v.clone() }),
        };
        match have {
            Some(v) if reqs.accepts_module(module, &v) => {}
            Some(v) => missing.push(format!("  {module} has version {v}. Needs {want}")),
            None => missing.push(format!("  {module} is not installed. Needs {want}")),
        }
    }
    if missing.is_empty() {
        println!("cpanfile's dependencies are satisfied.");
        return Ok(ExitCode::SUCCESS);
    }
    println!("Following dependencies are not satisfied.");
    for m in missing {
        println!("{m}");
    }
    println!("Run `carton install` to install them.");
    // Carton::Error::CommandExit: 255, as for every other failure
    Ok(ExitCode::from(255))
}

fn exec(mut args: Vec<String>, verbose: bool) -> ExitCode {
    if args.first().is_some_and(|a| a.starts_with("-I")) {
        return fail("carton exec -Ilib is not supported. Run: carton exec perl -Ilib ...\n");
    }
    if args.first().is_some_and(|a| a == "--") {
        args.remove(0);
    }
    let o = Opts { cpanfile: None, path: None, without: vec![], deployment: false, cached: false, distfile: false, rest: vec![] };
    let app = match app(&o, verbose) {
        Ok(a) => a,
        Err(e) => return fail(e),
    };
    if let Err(e) = snapshot_required(&app) {
        return fail(e);
    }
    if let Err(e) = crate::perls::check_pin(None) {
        return fail(format!("{e:#}\n"));
    }
    if args.is_empty() {
        return fail("carton exec needs a command to run.\n");
    }
    let base = &app.carton.as_ref().unwrap().install_path;
    let mut dirs = vec![format!("{}/bin", base.display())];
    if let Some(bin) = crate::perls::pinned_bin(None) {
        dirs.push(bin.display().to_string());
    }
    let path = match std::env::var("PATH") {
        Ok(p) if !p.is_empty() => format!("{}:{}", dirs.join(":"), p),
        _ => dirs.join(":"),
    };
    let mut cmd = std::process::Command::new(&args[0]);
    cmd.args(&args[1..]).env("PERL5LIB", format!("{}/lib/perl5", base.display())).env("PATH", &path);
    use std::os::unix::process::CommandExt;
    let err = cmd.exec();
    eprintln!("carton exec: {}: {}", args[0], err);
    ExitCode::from(127)
}

fn help(topic: Option<&str>) -> ExitCode {
    let text = match topic {
        None => USAGE,
        Some("install") => HELP_INSTALL,
        Some("update") => "carton update [module...]\n\nUpdate the dependencies to the latest versions the cpanfile allows (all of them,\nor the modules given), rewrite cpanfile.snapshot and local/.\n\n  --cpanfile F                use F and F.snapshot (bead's own)\n  --cooldown TIME             skip releases younger than TIME, up to 7d (bead's own)\n  --cooldown-exempt Foo,Bar   allow newer releases of these modules or dists\n",
        Some("check") => "carton check [--cpanfile FILE]\n\nCheck that cpanfile.snapshot satisfies the cpanfile.\n",
        Some("list") => "carton list [--distfile]\n\nList the distributions in cpanfile.snapshot.\n",
        Some("tree") => "carton tree\n\nShow the dependency tree from cpanfile.snapshot.\n",
        Some("show") => "carton show Module...\n\nShow the distribution in cpanfile.snapshot that provides each module.\n",
        Some("exec") | Some("run") => "carton exec command [args...]\ncarton run command [args...]\n\nRun a command with local/lib/perl5 in PERL5LIB and local/bin in PATH.\n",
        Some("bundle") => "carton bundle\n\nCopy the tarballs of the snapshot's distributions into vendor/cache, with an index,\nfor `carton install --cached`.\n",
        Some("version") => "carton version\n\nPrint the version.\n",
        Some(other) => {
            eprintln!("No documentation found for {other}");
            return ExitCode::from(1);
        }
    };
    print!("{text}");
    ExitCode::SUCCESS
}

const USAGE: &str = "Carton - Perl module dependency manager (bead)

Usage: carton <command>

Commands:
  install    Install the dependencies in cpanfile into local/
  update     Update the dependencies
  check      Check that the snapshot satisfies cpanfile
  list       List the dependencies
  tree       Show the dependency tree
  show       Show the distribution of a module
  exec       Run a command with local/ on PERL5LIB and PATH
  run        The same as exec
  bundle     Bundle the distributions into vendor/cache
  version    Print the version
  help       Show help for a command

Run `carton help <command>` for details.
";

const HELP_INSTALL: &str = "carton install [--deployment] [--cached] [--without phase,feature] [--cpanfile FILE] [--path DIR]

Install the dependencies in cpanfile into local/ (next to the cpanfile), building them
into the artifact repository, and write cpanfile.snapshot.

  --deployment   install exactly what cpanfile.snapshot says; fail if it's missing,
                 never write it
  --cached       install from vendor/cache only (see `carton bundle`)
  --without X    leave the phases (develop, test) or features X out of local/
                 (cpanfile.snapshot still pins everything)
  --cpanfile F   use F and F.snapshot (also PERL_CARTON_CPANFILE)
  --path DIR     install into DIR instead of local/ (also PERL_CARTON_PATH)
  --cooldown TIME             skip releases younger than TIME, up to 7d (bead's own)
  --cooldown-exempt Foo,Bar   allow newer releases of these modules or dists

PERL_CARTON_MIRROR sets the mirror (a URL or a directory); CPAN's index and archives are
the fallback. Modules are looked up in their 02packages only, not on cpanmetadb or MetaCPAN.

As in Carton, the dependencies' tests aren't run. To run them, use `bead test-deps`
in the project, or install with `bead install --test`.
";
