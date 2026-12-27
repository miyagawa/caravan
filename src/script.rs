//! `bead run` for scripts (PER-72), as `uv run` does with inline metadata: a script with a
//! `=begin cpanfile` block, or run with `--with`, gets its own cached environment, a hidden
//! project in `$BEAD_HOME/scripts/<hash>`, installed into the artifact repository and run with exec's
//! isolation. Inside a project without either, `bead run` stays the project's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use crate::context::Ctx;

/// What `bead run` takes before its target.
#[derive(Debug, Default, PartialEq)]
pub struct RunArgs {
    /// `--with SPEC`: modules on top of the script's block, as `bead add` takes them: `Foo`,
    /// `Foo@1.0`, `Foo>=1.0,<2`
    pub with: Vec<String>,
    /// `--refresh`: resolve again instead of the cached environment's snapshot
    pub refresh: bool,
    /// `--script`: the target is a script file (the `#!/usr/bin/env -S bead run --script` form)
    pub script: bool,
    /// `--frozen`: a project's run installs only what cpanfile.snapshot pins, and fails
    /// rather than write it (PER-136)
    pub frozen: bool,
    /// `--test` / `--no-test`: whether the install a run makes first runs tests (None:
    /// bead.toml's `test`, else off)
    pub test: Option<bool>,
    /// bead's `-q` and `-v`/`-vv`, for the install a run may make first
    pub quiet: bool,
    pub verbose: u8,
    /// the target and its arguments
    pub rest: Vec<String>,
}

/// bead run's own options come first; the target and everything after it are the command's.
/// (`bead run -q -- -e ...` gives perl's -e, after bead run's options, as `--` ends them)
pub fn parse(args: Vec<String>) -> Result<RunArgs, String> {
    let mut r = RunArgs::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => break,
            "--with" => r.with.push(it.next().ok_or("--with needs a module, as in --with Plack or --with 'JSON::PP>=4'")?),
            "--refresh" => r.refresh = true,
            "--script" => r.script = true,
            "--frozen" => r.frozen = true,
            "--test" => r.test = Some(true),
            "--no-test" => r.test = Some(false),
            "-q" | "--quiet" => r.quiet = true,
            "-v" | "--verbose" => r.verbose += 1,
            "-vv" => r.verbose += 2,
            _ if a.starts_with("--with=") => r.with.push(a["--with=".len()..].to_string()),
            _ => {
                r.rest.push(a);
                break;
            }
        }
    }
    r.rest.extend(it);
    Ok(r)
}

/// The script's POD block of modules, if it has one: `=for cpanfile` (a paragraph, up to a blank
/// line) or `=begin cpanfile` ... `=end cpanfile`, with compact specs or cpanfile lines.
pub fn inline_block(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let first = lines.find(|l| l.trim_end() == "=begin cpanfile" || l == &"=for cpanfile" || l.starts_with("=for cpanfile "))?;
    let mut raw = vec![];
    if let Some(rest) = first.strip_prefix("=for cpanfile") {
        // a =for paragraph: the rest of its line, and the lines up to a blank one
        raw.push(rest.trim().to_string());
        raw.extend(lines.take_while(|l| !l.trim().is_empty()).map(String::from));
    } else {
        let mut ended = false;
        for l in lines {
            if l.trim_end() == "=end cpanfile" {
                ended = true;
                break;
            }
            raw.push(l.to_string());
        }
        if !ended {
            return None;
        }
    }
    Some(raw.iter().map(|l| compact_line(l)).collect())
}

/// cpanfile's own words: a line starting with one is cpanfile, not a module spec
const CPANFILE_WORDS: &[&str] =
    &["requires", "recommends", "suggests", "conflicts", "on", "feature", "mirror", "test_requires", "build_requires", "configure_requires", "author_requires"];

/// A block line as cpanfile: compact specs (`DBI==3`, `Plack>=1.005 JSON::PP`, `Foo >= 1, < 2`)
/// become `requires` lines, as --with's; anything else is cpanfile already.
fn compact_line(line: &str) -> String {
    let t = line.trim();
    if t.is_empty() {
        return "\n".into();
    }
    let word = t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).next().unwrap_or("");
    if CPANFILE_WORDS.contains(&word) || t.contains(['\'', '"', ';', '(', '{', '#', '$']) {
        return format!("{line}\n");
    }
    // several specs on a line (each without spaces), else the line is one spec
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let each: Option<Vec<String>> = if tokens.len() > 1 { tokens.iter().map(|s| with_line(s).ok()).collect() } else { None };
    each.map(|v| v.concat()).or_else(|| with_line(t).ok()).unwrap_or_else(|| format!("{line}\n"))
}

/// `--with Foo>=1.0` as a cpanfile line: `requires 'Foo', '1.0';`. The spec is read as
/// `bead add` reads one: `Foo`, `Foo@1.0` (exactly), `Foo>=1.0,<2`.
pub fn with_line(spec: &str) -> Result<String, String> {
    let s = crate::cpanfile_edit::parse_spec(spec).map_err(|e| format!("--with {}: {e:#}", spec.trim()))?;
    Ok(format!("{}\n", crate::cpanfile_edit::requires_stmt("requires", &s)))
}

/// Whether `bead run` gives the target its own environment, self-contained (the same in a
/// project or not): an inline block or `--script` (with `--with` adding to it), or no project
/// around it. In a project, `--with` alone adds to the project instead (`run_layered`).
pub fn wanted(r: &RunArgs, block: Option<&str>, in_project: bool) -> bool {
    block.is_some() || r.script || !in_project
}

/// The environment's directory: its cpanfile and the perl it's for name it: `$BEAD_PERL`
/// when it's set, else the PATH perl (through a plenv shim) by its path, version and
/// archname, so switching perls gets another environment. The up-to-date check in `run`
/// still compares the perl env.json records.
fn env_dir(cpanfile: &str) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(cpanfile.as_bytes());
    h.update(b"\0");
    match std::env::var("BEAD_PERL").ok().filter(|v| !v.is_empty()) {
        Some(v) => h.update(v.as_bytes()),
        None => h.update(path_perl().as_bytes()),
    }
    let hex: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    crate::bead_home().join("scripts").join(hex)
}

/// The PATH perl, as a script environment's name: its path, version and archname ("" when
/// there's none; the install says so)
fn path_perl() -> String {
    let Some(path) = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)) else { return String::new() };
    match crate::perl::Perl::detect_cached(&path) {
        Ok(p) => format!("perl\0{}\0{}\0{}", path.display(), p.version, p.archname),
        Err(_) => path.display().to_string(),
    }
}

/// The perl a script environment is for: the one that runs the script from the caller's
/// directory, where a plenv shim reads the caller's .plenv-version. The install runs in the
/// environment's directory, where the shim would pick plenv's global perl instead. None
/// when a pin that doesn't depend on the directory ($BEAD_PERL, a .perl-version) names it.
fn caller_perl(ctx: &Ctx) -> Option<PathBuf> {
    if crate::perls::pinned(Some(ctx)).is_some_and(|(v, _)| v != "system") {
        return None;
    }
    // as `bead exec` picks it (carmel::other_perl)
    match crate::perls::pinned_bin(Some(ctx)) {
        Some(bin) => Some(bin.join("perl")),
        None => crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)),
    }
}

/// The script environment's install, for `perl` (as $BEAD_PERL, restored after)
fn install_for(ctx: &Ctx, perl: Option<PathBuf>, empty: bool) -> ExitCode {
    // an environment with no modules (`bead run -e ...` outside a project) has no summary
    // worth a line: "Installed 0 dists"
    let args = || if empty && RUN_VERBOSITY.get().is_none_or(|v| v.is_empty()) { vec!["install".into(), "-q".into()] } else { vec!["install".into()] };
    let Some(perl) = perl else { return install_quietly(ctx.clone(), args()) };
    let saved = std::env::var_os("BEAD_PERL");
    // SAFETY: bead runs no other thread between installs
    unsafe { std::env::set_var("BEAD_PERL", &perl) };
    let code = install_quietly(ctx.clone(), args());
    match saved {
        Some(v) => unsafe { std::env::set_var("BEAD_PERL", v) },
        None => unsafe { std::env::remove_var("BEAD_PERL") },
    }
    code
}

/// Run `r` in a script environment: the target's block and `--with` modules, installed
/// when the environment is new (or `--refresh`), then run as `bead exec` does.
pub fn run(r: RunArgs, block: Option<String>) -> ExitCode {
    let mut cpanfile = String::from("# bead run's environment for a script (PER-72)\n");
    if let Some(b) = &block {
        // its relative urls and mirrors are next to the script, not in the environment's
        // directory; made absolute, they name the environment too
        let dir = r.rest.first().and_then(|t| std::fs::canonicalize(t).ok()).and_then(|p| p.parent().map(Path::to_path_buf));
        match dir {
            Some(d) => cpanfile.push_str(&crate::cpanfile_edit::absolute_paths(b, &d)),
            None => cpanfile.push_str(b),
        }
    }
    for spec in &r.with {
        match with_line(spec) {
            Ok(l) => cpanfile.push_str(&l),
            Err(e) => {
                crate::print_error(&e);
                return ExitCode::from(2);
            }
        }
    }
    let dir = env_dir(&cpanfile);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        crate::print_error(format!("{}: {e}", dir.display()));
        return ExitCode::from(1);
    }
    // one install at a time per environment: a second run waits, then finds it installed
    let _lock = match crate::atomic::FileLock::take(&dir.join(".lock")) {
        Ok(l) => l,
        Err(e) => {
            crate::print_error(format!("{}: {e}", dir.display()));
            return ExitCode::from(1);
        }
    };
    let env = dir.join(".bead/env.json");
    if let Err(e) = write_cpanfile(&dir, &cpanfile) {
        crate::print_error(&e);
        return ExitCode::from(1);
    }
    if r.refresh {
        let _ = std::fs::remove_file(dir.join("cpanfile.snapshot"));
        let _ = std::fs::remove_file(&env);
    }
    let mut ctx = Ctx::env_at(&dir);
    ctx.opts.test = r.test;
    // installed, and still as installed: the project check (inputs, the perl, every build
    // still in the artifact repository), else installed again
    let recorded = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        use crate::project_state::Stale;
        match &stale {
            Stale::NotInstalled => {}
            Stale::Perl(now, was) => eprintln!("bead run: the script's environment was built for perl {was}, and this is perl {now}; installing it again"),
            _ => eprintln!("bead run: the script's environment is out of date: {}; installing it again", stale.reason(&ctx)),
        }
        let code = install_for(&ctx, caller_perl(&ctx), block.is_none() && r.with.is_empty());
        if code != ExitCode::SUCCESS {
            return code;
        }
        // built for the perl that runs the script, or it doesn't run
        let built = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        if let Some((version, arch, p, now)) = built.as_ref().and_then(|b| crate::carmel::other_perl(&ctx, &b["perl"])) {
            eprintln!(
                "error: bead run: the script's environment was built for perl {version} ({arch}), but the script would run with perl {} ({}) at {}.",
                p.cfg("version"),
                p.archname,
                now.display()
            );
            return ExitCode::from(1);
        }
    }
    drop(_lock);
    let Some(target) = r.rest.first() else {
        eprintln!("error: bead run needs a script or a command to run.");
        return ExitCode::from(2);
    };
    // a file with a block is a perl script, whatever its name and #! line
    let mut args = vec!["exec".to_string()];
    args.extend(perl_for(target, r.script || block.is_some()));
    args.extend(r.rest);
    crate::carmel::run_from_main_cli(ctx, args)
}

/// `bead run --with` in a project (PER-139): one environment of the project's modules and the
/// extras. Its cpanfile is the project's with the `--with` lines added, its snapshot starts as
/// the project's, and every version the project's snapshot pins is a hard pin, so the extras
/// and what they need are added and nothing of the project's changes; a requirement the
/// snapshot rules out stops the run, naming both versions. It's built with the project's perl
/// and distroprefs and its feature selection. Nothing goes into the project's files: the
/// environment is a hidden one in `$BEAD_HOME/scripts/<hash>`, named by the project's
/// cpanfile and snapshot, the extras, the features, the perl and pure-Perl builds or not, so changing any of them
/// gets another one. `project` is entered and installed (`prepare_run`).
pub fn run_layered(project: &Ctx, r: RunArgs) -> ExitCode {
    let p = project.project();
    let fail = |msg: String, code: u8| {
        crate::print_error(msg);
        ExitCode::from(code)
    };
    let (Ok(cpanfile_text), Ok(snapshot_bytes)) = (std::fs::read_to_string(&p.cpanfile), std::fs::read(&p.snapshot)) else {
        return fail(format!("error: bead run --with adds to the project's {}, and there's none: run `bead install{}` first.", p.snapshot_name(), p.flag()), 1);
    };
    let snapshot = match crate::snapshot::parse(&String::from_utf8_lossy(&snapshot_bytes)) {
        Ok(s) => s,
        Err(e) => return fail(format!("! {}: {e:#}", p.snapshot.display()), 1),
    };
    let Some(env) = crate::project_state::read_env(project) else {
        return fail(format!("error: the project isn't installed: run `bead install{}` first.", p.flag()), 1);
    };
    let (features, _) = crate::carmel::recorded_features(&env);
    // pure-Perl builds, as the project's install has them: its extras too
    let pure_perl = crate::context::recorded_pure_perl(&env);
    // the perl the project was installed for builds the extras too: their XS against its builds
    let Some(perl) = env["perl"]["path"].as_str().map(PathBuf::from) else {
        return fail(format!("error: {} doesn't record the project's perl: run `bead install{}` again.", p.env_json().display(), p.flag()), 1);
    };
    let root = project.root();
    let mut cpanfile = format!("# bead run --with on {} (PER-139): the project's cpanfile, then the extras\n", p.cpanfile.display());
    cpanfile.push_str(&crate::cpanfile_edit::absolute_paths(&cpanfile_text, &root));
    if !cpanfile.ends_with('\n') {
        cpanfile.push('\n');
    }
    cpanfile.push_str("\n# --with\n");
    for spec in &r.with {
        match with_line(spec) {
            Ok(l) => cpanfile.push_str(&l),
            Err(e) => return fail(format!("error: {e}"), 2),
        }
    }
    let dir = layer_dir(&cpanfile, &snapshot_bytes, &features, &env["perl"], &pure_perl);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(format!("! {}: {e}", dir.display()), 1);
    }
    let _lock = match crate::atomic::FileLock::take(&dir.join(".lock")) {
        Ok(l) => l,
        Err(e) => return fail(format!("! {}: {e}", dir.display()), 1),
    };
    if let Err(e) = write_cpanfile(&dir, &cpanfile) {
        return fail(format!("! {e}"), 1);
    }
    let env_json = dir.join(".bead/env.json");
    let snap = dir.join("cpanfile.snapshot");
    if r.refresh {
        let _ = std::fs::remove_file(&snap);
        let _ = std::fs::remove_file(&env_json);
    }
    // a new environment starts from the project's versions
    if !snap.exists()
        && let Err(e) = crate::atomic::write_atomic(&snap, &snapshot_bytes, false)
    {
        return fail(format!("! {}: {e}", snap.display()), 1);
    }
    let mut ctx = Ctx::env_at(&dir);
    ctx.toml = project.toml.clone();
    ctx.settings = project.settings.clone();
    ctx.opts.test = r.test;
    ctx.opts.features = crate::carmel::FeatureChoice::Explicit(features);
    ctx.opts.pure_perl = Some(pure_perl.on);
    ctx.prefs_root = Some(root.clone());
    ctx.pin_root = Some(root.clone());
    let extras = r.with.iter().filter_map(|s| crate::cpanfile_edit::parse_spec(s).ok().map(|s| s.module)).collect();
    ctx.locked = Some(std::sync::Arc::new(crate::context::Locked { snapshot: snapshot.clone(), name: format!("the project's {}", p.snapshot_name()), extras }));
    let recorded = std::fs::read_to_string(&env_json).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        if !matches!(stale, crate::project_state::Stale::NotInstalled) {
            eprintln!("bead run: the environment --with adds to the project is out of date: {}; installing it again", stale.reason(&ctx));
        }
        let code = install_for(&ctx, Some(perl), false);
        if code != ExitCode::SUCCESS {
            eprintln!("bead run --with adds to the project without changing its versions ({}); to let them change, add the module to the project with `bead add`.", p.snapshot_name());
            return code;
        }
    }
    if let Err(e) = check_layer(&snapshot, &dir, &env, &p.snapshot_name()) {
        return fail(format!("error: {e}"), 1);
    }
    drop(_lock);
    let Some(target) = r.rest.first() else {
        return fail("error: bead run needs a script or a command to run.".into(), 2);
    };
    let mut args = vec!["exec".to_string()];
    args.extend(perl_for(target, false));
    args.extend(r.rest);
    ctx.prepared = true;
    crate::carmel::run_from_main_cli(ctx, args)
}

/// The environment `--with` adds to a project: named by its cpanfile (the project's and the
/// extras), the project's snapshot, the features and the perl (`env.json`'s record of it)
fn layer_dir(cpanfile: &str, snapshot: &[u8], features: &[String], perl: &serde_json::Value, pure_perl: &crate::context::PurePerl) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    for part in [b"layer".as_slice(), cpanfile.as_bytes(), snapshot, features.join(",").as_bytes()] {
        h.update(part);
        h.update(b"\0");
    }
    // a pure-Perl project's extras are another environment (a compiled one keeps its name)
    if pure_perl.on {
        h.update(b"pure-perl");
        h.update(b"\0");
    }
    for k in ["path", "version", "archname"] {
        h.update(perl[k].as_str().unwrap_or("").as_bytes());
        h.update(b"\0");
    }
    let hex: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    crate::bead_home().join("scripts").join(hex)
}

/// What the environment `--with` adds to a project must keep: every dist the project's
/// snapshot pins at its version, the project's builds of them on @INC (another build of an
/// XS dist would load another .so), the project's perl, and no package of the project's in
/// a dist of the extras' too (one would hide the other on @INC).
fn check_layer(project: &crate::snapshot::Snapshot, dir: &Path, project_env: &serde_json::Value, snap_name: &str) -> Result<(), String> {
    let layered = crate::snapshot::Snapshot::load(&dir.join("cpanfile.snapshot")).map_err(|e| format!("{}: {e:#}", dir.join("cpanfile.snapshot").display()))?;
    let env: serde_json::Value = std::fs::read_to_string(dir.join(".bead/env.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let ours: std::collections::HashMap<String, &crate::snapshot::SnapshotDist> = project.dists.iter().map(|d| (d.info().dist, d)).collect();
    let mut extras = vec![];
    for d in &layered.dists {
        match ours.get(&d.info().dist) {
            Some(o) if o.name != d.name => return Err(format!("the project's {snap_name} pins {}, and the environment --with adds has {}: bead run --with doesn't change the project's versions.", o.name, d.name)),
            Some(_) => {}
            None => extras.push(d),
        }
    }
    for d in &extras {
        for pkg in d.provides.keys() {
            if let Some(o) = project.dists.iter().find(|o| o.provides.contains_key(pkg)) {
                return Err(format!("{pkg} is in both {} (the project's) and {} (what --with adds): one would hide the other on @INC.", o.name, d.name));
            }
        }
    }
    let (perl, ours_perl) = (&env["perl"], &project_env["perl"]);
    if perl["version"] != ours_perl["version"] || perl["archname"] != ours_perl["archname"] {
        return Err(format!(
            "the environment --with adds was built for perl {} ({}), and the project for perl {} ({}).",
            perl["version"].as_str().unwrap_or("?"),
            perl["archname"].as_str().unwrap_or("?"),
            ours_perl["version"].as_str().unwrap_or("?"),
            ours_perl["archname"].as_str().unwrap_or("?")
        ));
    }
    let inc: std::collections::HashSet<&str> = env["inc"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    if let Some(missing) = project_env["inc"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).find(|l| !inc.contains(l)) {
        return Err(format!("the environment --with adds doesn't load the project's build {missing}: it would run other builds than the project's."));
    }
    Ok(())
}

/// What runs `target` under exec: perl for a perl script (`script`: it is one), and for a
/// file whose #! isn't perl's (bead's own shebang) `perl -e RUN_SCRIPT`: perl would hand it
/// back to that interpreter, and the kernel would run bead again, so RUN_SCRIPT runs perl on
/// it with an argv[0] perl doesn't hand off from. Nothing for a command.
pub(crate) fn perl_for(target: &str, script: bool) -> Vec<String> {
    let path = Path::new(target);
    let file = path.is_file();
    let perl = script || (file && bead_shebang(path).is_some()) || crate::runs_with_perl(target);
    if !perl {
        vec![]
    } else if file && !perl_shebang(path) {
        vec!["perl".into(), "-e".into(), RUN_SCRIPT.into()]
    } else {
        vec!["perl".into()]
    }
}

/// A `#!/usr/bin/env -S bead run [--script]` line: Some(whether it has --script)
pub(crate) fn bead_shebang(path: &Path) -> Option<bool> {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let line = text.strip_prefix("#!")?.lines().next()?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let i = words.windows(2).position(|w| Path::new(w[0]).file_name().is_some_and(|f| f == "bead") && w[1] == "run")?;
    Some(words[i + 2..].contains(&"--script"))
}

/// `perl -e RUN_SCRIPT FILE ARGS`: run FILE as perl's main program, without perl's #! hand-off.
/// perl hands a script whose #! line doesn't name perl to the interpreter that line names only
/// when its own argv[0] has "perl" in it (toke.c), so this perl runs itself again as
/// `bead-run`. The script is the program, as `perl FILE` makes it: $0, `caller`, `__END__`'s
/// DATA and the exit status are what they'd be.
const RUN_SCRIPT: &str = r#"exec { $^X } "bead-run", @ARGV; die "$^X: $!\n""#;

/// Whether the file's #! line names perl (or it has none), so perl runs it itself.
fn perl_shebang(path: &Path) -> bool {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    let first = String::from_utf8_lossy(&head[..n]);
    !first.starts_with("#!") || first.lines().next().is_some_and(|l| l.contains("perl"))
}

/// A hidden environment's cpanfile (a script's, a tool's), written when it changed
pub(crate) fn write_cpanfile(dir: &Path, text: &str) -> Result<(), String> {
    let cf = dir.join("cpanfile");
    if std::fs::read_to_string(&cf).ok().as_deref() == Some(text) {
        return Ok(());
    }
    std::fs::write(&cf, text).map_err(|e| format!("{}: {e}", cf.display()))
}

/// `bead run`'s -q / -v, as the install it makes first takes them
static RUN_VERBOSITY: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Set once, from `bead run`'s options: the installs it makes say as much as they say
pub fn set_run_verbosity(r: &RunArgs) {
    let mut flags = vec![];
    if r.quiet {
        flags.push("-q".to_string());
    }
    flags.extend(std::iter::repeat_n("-v".to_string(), r.verbose as usize));
    crate::carmel::set_main_cli_verbosity(&flags);
    let _ = RUN_VERBOSITY.set(flags);
}

/// An install of `ctx`'s project, from its root (`args`: bead install's), with what it prints
/// on stderr: stdout is the script's. For a script's environment, and `bead run` installing
/// its project first; with `bead run`'s -q or -v.
pub(crate) fn install_quietly(ctx: Ctx, mut args: Vec<String>) -> ExitCode {
    let dir = ctx.root();
    args.extend(RUN_VERBOSITY.get().into_iter().flatten().cloned());
    let cwd = std::env::current_dir().ok();
    if let Err(e) = std::env::set_current_dir(&dir) {
        crate::print_error(format!("{}: {e}", dir.display()));
        return ExitCode::from(1);
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // SAFETY: plain fd calls; fd 1 is restored before anything else writes to it
    let saved = unsafe { libc::dup(1) };
    if saved >= 0 {
        unsafe { libc::dup2(2, 1) };
    }
    let code = crate::carmel::run_from_main_cli(ctx, args);
    let _ = std::io::stdout().flush();
    if saved >= 0 {
        unsafe {
            libc::dup2(saved, 1);
            libc::close(saved);
        }
    }
    if let Some(c) = cwd {
        let _ = std::env::set_current_dir(c);
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn run_args() {
        let r = parse(v(&["--with", "Plack", "--with=JSON::PP>=4", "--refresh", "app.pl", "--with", "x"])).unwrap();
        assert_eq!(r.with, v(&["Plack", "JSON::PP>=4"]));
        assert!(r.refresh && !r.script);
        assert_eq!(r.rest, v(&["app.pl", "--with", "x"]), "after the target, the arguments are the script's");
        assert_eq!(parse(v(&["--script", "--", "--x"])).unwrap().rest, v(&["--x"]));
        assert!(parse(v(&["--with"])).is_err());
        assert!(parse(v(&["--frozen", "app.pl", "--frozen"])).unwrap().frozen, "--frozen before the target is bead's");
        assert_eq!(parse(v(&["app.pl", "--frozen"])).unwrap().rest, v(&["app.pl", "--frozen"]));
        // bead's -q and -v before the target; after it they're the script's
        let r = parse(v(&["-q", "-vv", "--verbose", "s.pl", "-q", "-v"])).unwrap();
        assert!(r.quiet && r.verbose == 3);
        assert_eq!(r.rest, v(&["s.pl", "-q", "-v"]));
        assert_eq!(parse(v(&["-q", "--", "-e", "1"])).unwrap().rest, v(&["-e", "1"]));
        // --test / --no-test before the target are bead's, for the install a run makes first
        let r = parse(v(&["--test", "--no-test", "app.pl", "--test"])).unwrap();
        assert_eq!((r.test, r.rest), (Some(false), v(&["app.pl", "--test"])));
        assert_eq!(parse(v(&["app.pl"])).unwrap().test, None);
    }

    #[test]
    fn block() {
        let s = "#!/usr/bin/env -S bead run --script\nuse strict;\n\n=begin cpanfile\n\nrequires 'Plack', '1.0';\n\n=end cpanfile\n\n=cut\n\nprint 1;\n";
        assert_eq!(inline_block(s).as_deref(), Some("\nrequires 'Plack', '1.0';\n\n"));
        assert_eq!(inline_block("=begin cpanfile\nrequires 'X';\n"), None, "an unterminated block isn't one");
        assert_eq!(inline_block("print 1;\n"), None);
    }

    #[test]
    fn compact_block() {
        let begin = "=begin cpanfile\nDBI==3\nPlack >= 1.005, < 2\nperl>=5.036\nrequires 'JSON::PP', url => 'file:x.tar.gz';\n=end cpanfile\n=cut\n";
        assert_eq!(
            inline_block(begin).as_deref(),
            Some("requires 'DBI', '== 3';\nrequires 'Plack', '>= 1.005, < 2';\nrequires 'perl', '5.036';\nrequires 'JSON::PP', url => 'file:x.tar.gz';\n")
        );
        let one = "use strict;\n\n=for cpanfile DBI==3 Plack>=1.005\n\n=cut\n\nprint 1;\n";
        assert_eq!(inline_block(one).as_deref(), Some("requires 'DBI', '== 3';\nrequires 'Plack', '1.005';\n"));
        let para = "=for cpanfile\nDBI==3\nTry::Tiny\n\nnot this\n=cut\n";
        assert_eq!(inline_block(para).as_deref(), Some("\nrequires 'DBI', '== 3';\nrequires 'Try::Tiny';\n"));
        assert_eq!(inline_block("=for cpanfiles X\n"), None, "another format");
    }

    #[test]
    fn with_lines() {
        assert_eq!(with_line("Plack").unwrap(), "requires 'Plack';\n");
        assert_eq!(with_line("JSON::PP>=4").unwrap(), "requires 'JSON::PP', '4';\n");
        assert_eq!(with_line("Foo == 1.0").unwrap(), "requires 'Foo', '== 1.0';\n");
        assert_eq!(with_line("Foo>=1,<2").unwrap(), "requires 'Foo', '>= 1, < 2';\n");
        assert_eq!(with_line("Foo@1.0").unwrap(), "requires 'Foo', '== 1.0';\n", "as bead add reads it");
        let tilde = with_line("Foo~1.0").unwrap_err();
        assert!(tilde.contains("'Foo>=1.0'"), "{tilde}");
        assert!(with_line("1Foo").is_err(), "not a module name");
        assert!(with_line("Foo'; system('x'); '").is_err());
        assert!(with_line(">=1").is_err());
    }

    #[test]
    fn perl_for_targets() {
        let dir = std::env::temp_dir().join(format!("bead-perl-for-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = |name: &str, text: &str| {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            p.to_string_lossy().into_owned()
        };
        let bead = f("tool", "#!/usr/bin/env -S bead run --script\nprint 1;\n");
        let plain = f("tool2", "print 1;\n");
        let sh = f("tool3", "#!/bin/sh\necho\n");
        let perl = f("tool4", "#!/usr/bin/perl\nprint 1;\n");
        assert_eq!(bead_shebang(Path::new(&bead)), Some(true));
        assert_eq!(bead_shebang(Path::new(&f("tool5", "#!/usr/bin/env -S /opt/bin/bead run\n"))), Some(false));
        assert_eq!(bead_shebang(Path::new(&sh)), None);
        assert_eq!(perl_for(&bead, false)[..2], v(&["perl", "-e"]), "bead's own #! is run by a perl that won't hand it back");
        assert_eq!(perl_for(&plain, true), v(&["perl"]), "a script (a block) without a #!");
        assert!(perl_for(&plain, false).is_empty() && perl_for(&sh, false).is_empty(), "a command");
        assert_eq!(perl_for(&perl, false), v(&["perl"]));
        assert_eq!(perl_for("-e", false), v(&["perl"]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// B13: a `#!/usr/bin/env -S bead run --script` file runs as perl's main program
    #[test]
    fn run_script_as_main() {
        let dir = std::env::temp_dir().join(format!("bead-run-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("t1.pl");
        let text = "#!/usr/bin/env -S bead run --script\nprint \"$0 @ARGV\\n\";\nprint caller() ? \"caller\\n\" : \"main\\n\";\nprint scalar <DATA>;\n$! = 2;\nundef\n__END__\ndata\n";
        std::fs::write(&f, text).unwrap();
        let perl = crate::perl::which("perl").unwrap();
        let out = std::process::Command::new(perl).arg("-e").arg(RUN_SCRIPT).arg(&f).arg("a").output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{} a\nmain\ndata\n", f.display()));
        assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// PER-139: what the environment --with adds to a project must keep
    #[test]
    fn layer_checks() {
        use crate::snapshot::{Snapshot, SnapshotDist};
        let dist = |name: &str, path: &str, pkgs: &[(&str, &str)]| SnapshotDist {
            name: name.into(),
            pathname: path.into(),
            provides: pkgs.iter().map(|(p, v)| (p.to_string(), Some(v.to_string()))).collect(),
            requirements: Default::default(),
            git: None,
        };
        let mut project = Snapshot::new();
        project.add(dist("Foo-1.0", "A/AU/AUTHOR/Foo-1.0.tar.gz", &[("Foo", "1.0"), ("Foo::Util", "1.0")]));
        let dir = std::env::temp_dir().join(format!("bead-layer-checks-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".bead")).unwrap();
        let perl = serde_json::json!({"version": "5.40.0", "archname": "darwin-2level"});
        let project_env = serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0/blib/lib"]});
        let check = |layered: &Snapshot, env: serde_json::Value| {
            std::fs::write(dir.join("cpanfile.snapshot"), layered.emit()).unwrap();
            std::fs::write(dir.join(".bead/env.json"), env.to_string()).unwrap();
            check_layer(&project, &dir, &project_env, "cpanfile.snapshot")
        };
        let ok_env = serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0/blib/lib", "/b/Bar-2.0/blib/lib"]});
        let mut layered = project.clone();
        layered.add(dist("Bar-2.0", "A/AU/AUTHOR/Bar-2.0.tar.gz", &[("Bar", "2.0")]));
        assert_eq!(check(&layered, ok_env.clone()), Ok(()));

        let mut other = Snapshot::new();
        other.add(dist("Foo-1.1", "A/AU/AUTHOR/Foo-1.1.tar.gz", &[("Foo", "1.1")]));
        let e = check(&other, ok_env.clone()).unwrap_err();
        assert!(e.contains("pins Foo-1.0") && e.contains("has Foo-1.1"), "{e}");

        let mut dup = layered.clone();
        dup.add(dist("Baz-3.0", "A/AU/AUTHOR/Baz-3.0.tar.gz", &[("Foo::Util", "3.0")]));
        let e = check(&dup, ok_env.clone()).unwrap_err();
        assert!(e.contains("Foo::Util is in both Foo-1.0") && e.contains("Baz-3.0"), "{e}");

        let e = check(&layered, serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0-rebuilt/blib/lib"]})).unwrap_err();
        assert!(e.contains("/b/Foo-1.0/blib/lib"), "{e}");

        let e = check(&layered, serde_json::json!({"perl": {"version": "5.38.0", "archname": "darwin-2level"}, "inc": ["/b/Foo-1.0/blib/lib"]})).unwrap_err();
        assert!(e.contains("perl 5.38.0") && e.contains("perl 5.40.0"), "{e}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn script_env_wanted() {
        let none = RunArgs::default();
        assert!(!wanted(&none, None, true), "in a project, a plain run is the project's");
        assert!(wanted(&none, None, false), "outside one, a script gets its own (core only)");
        assert!(wanted(&none, Some(""), true), "a block wins over the project, as in uv");
        assert!(!wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, None, true), "in a project, --with adds to the project (PER-139)");
        assert!(wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, Some(""), true), "--with adds to a block, which stays self-contained");
        assert!(wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, None, false));
        assert!(wanted(&RunArgs { script: true, ..Default::default() }, None, true));
    }
}
