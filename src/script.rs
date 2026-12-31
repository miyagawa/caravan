//! `caravan run` for scripts: a script with a `=begin cpanfile` block, or run with `--with`, gets its own
//! cached environment, a hidden project in `$CARAVAN_HOME/scripts/<hash>`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use crate::context::Ctx;
use crate::event::Verbosity;
use crate::project::ProjectCommand;

#[derive(Debug, Default, PartialEq)]
pub struct RunArgs {
    pub with: Vec<String>,
    pub refresh: bool,
    pub script: bool,
    pub auto: bool,
    pub write: bool,
    pub dry_run: bool,
    pub frozen: bool,
    pub quiet: bool,
    pub verbose: u8,
    pub rest: Vec<String>,
}

/// The target and everything after it are the command's; `--` also ends caravan run's own options
pub fn parse(args: Vec<String>) -> Result<RunArgs, String> {
    let mut r = RunArgs::default();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--" => break,
            "--with" => r.with.push(it.next().ok_or("--with needs a module, as in --with Plack or --with 'JSON::PP>=4'")?),
            "--refresh" => r.refresh = true,
            "--script" => r.script = true,
            "--auto" => r.auto = true,
            "--write" => r.write = true,
            "--dry-run" => r.dry_run = true,
            "--frozen" => r.frozen = true,
            "--test" | "--no-test" => return Err(crate::cli::no_install_tests("run")),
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

/// `=for cpanfile` ends at a blank line or the next POD command (`=cut`), as perl and perldoc end it
pub fn inline_block(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let first = lines.find(|l| l.trim_end() == "=begin cpanfile" || l == &"=for cpanfile" || l.starts_with("=for cpanfile "))?;
    let mut raw = vec![];
    if let Some(rest) = first.strip_prefix("=for cpanfile") {
        raw.push(rest.trim().to_string());
        raw.extend(lines.take_while(|l| !l.trim().is_empty() && !l.starts_with('=')).map(String::from));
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

/// Compact specs (`DBI==3`, `Plack>=1.005 JSON::PP`) become `requires` lines; anything else is
/// cpanfile already.
fn compact_line(line: &str) -> String {
    let t = line.trim();
    if t.is_empty() {
        return "\n".into();
    }
    if let Some(c) = compact(t) {
        return c;
    }
    // specs, then a comment after whitespace (`Try::Tiny >= 0.30 # for tests`)
    let comment = t.char_indices().find(|&(i, c)| c == '#' && t[..i].ends_with(char::is_whitespace)).map(|(i, _)| i);
    if let Some(c) = comment.and_then(|i| Some((compact(t[..i].trim_end())?, &t[i..]))).map(|(specs, rest)| format!("{} {rest}\n", specs.trim_end())) {
        return c;
    }
    format!("{line}\n")
}

fn compact(t: &str) -> Option<String> {
    let word = t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':')).next().unwrap_or("");
    if CPANFILE_WORDS.contains(&word) || t.contains(['\'', '"', ';', '(', '{', '#', '$']) {
        return None;
    }
    // several specs on a line (each without spaces), else the line is one spec
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let each: Option<Vec<String>> = if tokens.len() > 1 { tokens.iter().map(|s| spec_line(s).ok()).collect() } else { None };
    each.map(|v| v.concat()).or_else(|| spec_line(t).ok())
}

fn spec_line(spec: &str) -> Result<String, String> {
    let s = crate::cpanfile_edit::parse_spec(spec).map_err(|e| format!("{e:#}"))?;
    Ok(format!("{}\n", crate::cpanfile_edit::requires_stmt("requires", &s)))
}

/// Read as `caravan add` reads its argument. A local path is made absolute: the environment's
/// cpanfile is elsewhere.
pub fn with_spec(spec: &str) -> Result<crate::cpanfile_edit::Spec, String> {
    use crate::target::{Source, Target};
    let hint = |s: &Source| match s {
        Source::File(p) | Source::Dir(p) => crate::project::local_main_module(p),
        _ => None,
    };
    let (target, source) = crate::target::parse_add_as(spec.trim(), "caravan run --with", hint).map_err(|e| format!("--with {}: {e}", spec.trim()))?;
    let Target::Module { name, version } = target else { unreachable!("parse_add's target is a module") };
    let opts = match source {
        None => vec![],
        Some(Source::Url(u)) => vec![("url".into(), u)],
        Some(Source::Dist(d)) => vec![("dist".into(), d)],
        Some(Source::Git { url, git_ref }) => std::iter::once(("git".to_string(), url)).chain(git_ref.map(|r| ("ref".to_string(), r))).collect(),
        Some(Source::File(abs) | Source::Dir(abs)) => {
            // `../x` from a subdirectory names the environment as `/abs/x` does. Not on Windows: its
            // canonical paths are `\\?\` ones, which aren't a file URL's
            #[cfg(unix)]
            let abs = match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
                (Some(d), Some(f)) => d.join(f),
                _ => abs,
            };
            vec![("url".into(), crate::http::file_url(&abs))]
        }
    };
    Ok(crate::cpanfile_edit::Spec { module: name, version: version.filter(|v| !v.is_empty() && v != "0"), opts, keep_source: false })
}

pub fn with_line(spec: &str) -> Result<String, String> {
    let s = with_spec(spec)?;
    Ok(format!("{}\n", crate::cpanfile_edit::requires_stmt("requires", &s)))
}

/// As `--with` gives it (`Foo>=1.0`), else a cpanfile line (a source, a local path made absolute)
pub fn block_line(spec: &str) -> Result<String, String> {
    let line = with_line(spec)?;
    let short: String = spec.split_whitespace().collect();
    Ok(if compact(&short).as_deref() == Some(line.as_str()) { short } else { line.trim_end().to_string() })
}

/// In a project, `--with` alone adds to the project instead (`run_layered`)
pub fn wanted(r: &RunArgs, block: Option<&str>, in_project: bool) -> bool {
    block.is_some() || r.script || !in_project
}

/// Named by its cpanfile and perl, so switching perls gets another environment
fn env_dir(cpanfile: &str) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(cpanfile.as_bytes());
    h.update(b"\0");
    match std::env::var("CARAVAN_PERL").ok().filter(|v| !v.is_empty()) {
        Some(v) => h.update(v.as_bytes()),
        None => h.update(path_perl().as_bytes()),
    }
    let hex: String = crate::hash::hex(&h.finalize()[..8]);
    crate::dirs::caravan_home().join("scripts").join(hex)
}

/// "" when there's none; the install says so
fn path_perl() -> String {
    let Some(path) = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)) else { return String::new() };
    match crate::perl::Perl::detect_cached(&path) {
        Ok(p) => format!("perl\0{}\0{}\0{}", path.display(), p.version, p.archname),
        Err(_) => path.display().to_string(),
    }
}

/// The install runs in the environment's directory, where a plenv shim would pick plenv's global
/// perl, not the caller's .plenv-version. None when a pin that doesn't depend on the directory names it.
fn caller_perl(ctx: &Ctx) -> Option<PathBuf> {
    if crate::perls::pinned(Some(ctx)).is_some_and(|(v, _)| v != "system") {
        return None;
    }
    match crate::perls::pinned_bin(Some(ctx)) {
        Some(bin) => Some(bin.join("perl")),
        None => crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)),
    }
}

fn install_for(ctx: &Ctx, perl: Option<PathBuf>, empty: bool) -> ExitCode {
    // an environment with no modules has no summary worth a line: "Installed 0 dists"
    let level = if empty && run_level() == Verbosity::Normal { Verbosity::Quiet } else { run_level() };
    let Some(perl) = perl else { return install_quietly(ctx.clone(), level, false) };
    let saved = std::env::var_os("CARAVAN_PERL");
    // SAFETY: caravan runs no other thread between installs
    unsafe { std::env::set_var("CARAVAN_PERL", &perl) };
    let code = install_quietly(ctx.clone(), level, false);
    match saved {
        Some(v) => unsafe { std::env::set_var("CARAVAN_PERL", v) },
        None => unsafe { std::env::remove_var("CARAVAN_PERL") },
    }
    code
}

pub fn run(r: RunArgs, block: Option<String>, auto: Option<AutoFound>) -> ExitCode {
    let mut cpanfile = String::from("# caravan run's environment for a script\n");
    if let Some(b) = &block {
        // its relative urls and mirrors are next to the script, not in the environment's directory
        let target = if r.auto { crate::scan::command_line(&r.rest).script } else { r.rest.first().cloned() };
        let dir = target.and_then(|t| std::fs::canonicalize(t).ok()).and_then(|p| p.parent().map(Path::to_path_buf));
        match dir {
            Some(d) => cpanfile.push_str(&crate::cpanfile_edit::absolute_paths(b, &d)),
            None => cpanfile.push_str(b),
        }
    }
    for spec in &r.with {
        match with_line(spec) {
            Ok(l) => cpanfile.push_str(&l),
            Err(e) => {
                return crate::errors::exit_with(2, &e);
            }
        }
    }
    if let Some(a) = &auto
        && !a.added.is_empty()
    {
        match crate::scan::cpanfile_lines(&a.added) {
            Ok(l) => cpanfile.push_str(&l),
            Err(e) => {
                return crate::errors::exit_with(2, &e);
            }
        }
    }
    let dir = env_dir(&cpanfile);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return crate::errors::exit_with(1, format!("{}: {e}", dir.display()));
    }
    // one install at a time per environment: a second run waits, then finds it installed
    let _lock = match crate::atomic::FileLock::take(&dir.join(".lock")) {
        Ok(l) => l,
        Err(e) => {
            return crate::errors::exit_with(1, format!("{}: {e}", dir.display()));
        }
    };
    let env = dir.join(".caravan/env.json");
    if let Err(e) = write_cpanfile(&dir, &cpanfile) {
        return crate::errors::exit_with(1, &e);
    }
    if r.refresh {
        let _ = std::fs::remove_file(dir.join("cpanfile.snapshot"));
        let _ = std::fs::remove_file(&env);
    }
    let ctx = Ctx::env_at(&dir);
    let recorded = crate::paths::read_json(&env);
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        use crate::project_state::Stale;
        // before installing it: a misspelled module that exists on CPAN would be installed
        if let Some(a) = &auto {
            a.print();
        }
        match &stale {
            Stale::NotInstalled => {}
            Stale::Perl(now, was) => eprintln!("caravan run: the script's environment was built for perl {was}, and this is perl {now}; installing it again"),
            _ => eprintln!("caravan run: the script's environment is out of date: {}; installing it again", stale.reason(&ctx)),
        }
        let perl = caller_perl(&ctx);
        if let Some(p) = &perl
            && let Err(e) = check_with_perl(&r.with, p, "the script runs with perl")
        {
            return crate::errors::exit_with(1, e);
        }
        let code = install_for(&ctx, perl, block.is_none() && r.with.is_empty() && auto.as_ref().is_none_or(|a| a.added.is_empty()));
        if code != ExitCode::SUCCESS {
            return code;
        }
        // built for the perl that runs the script, or it doesn't run
        let built = crate::paths::read_json(&env);
        if let Some((version, arch, p, now)) = built.as_ref().and_then(|b| crate::project::other_perl(&ctx, &b["perl"])) {
            eprintln!(
                "error: caravan run: the script's environment was built for perl {version} ({arch}), but the script would run with perl {} ({}) at {}.",
                p.cfg("version"),
                p.archname,
                now.display()
            );
            return ExitCode::from(1);
        }
    }
    drop(_lock);
    let Some(target) = r.rest.first() else {
        eprintln!("error: caravan run needs a script or a command to run");
        return ExitCode::from(2);
    };
    // a file with a block is a perl script, whatever its name and #! line
    let script = auto.as_ref().and_then(|_| crate::scan::command_line(&r.rest).script);
    let mut argv: Vec<String> = vec![];
    argv.extend(perl_for(script.as_deref().unwrap_or(target), r.script || block.is_some() || auto.is_some()));
    argv.extend(r.rest);
    crate::project::run(ctx, ProjectCommand::Exec { argv })
}

#[derive(Debug, Default)]
pub struct AutoFound {
    pub script: String,
    pub added: Vec<String>,
    pub block: bool,
    pub names: bool,
    pub with: bool,
}

impl AutoFound {
    fn print(&self) {
        eprintln!("{}", self.message(false));
    }

    fn beyond(&self) -> &'static str {
        match (self.names, self.with) {
            (true, true) => ", beyond its =for cpanfile block and --with",
            (true, false) => ", beyond its =for cpanfile block",
            (false, true) => ", beyond --with",
            (false, false) => "",
        }
    }

    pub fn message(&self, write: bool) -> String {
        let (s, list, beyond) = (&self.script, self.added.join(", "), self.beyond());
        match (self.added.is_empty(), write) {
            (true, false) => format!("caravan run --auto: found no modules to install for {s}{beyond}"),
            (true, true) => format!("caravan run --auto --write: found no modules to add to {s}"),
            (false, false) if beyond.is_empty() => format!("caravan run --auto: {s} uses {list}"),
            (false, false) => format!("caravan run --auto: {s} also uses {list}{beyond}"),
            (false, true) => format!("caravan run --auto --write: {}", write_summary(s, &self.added, self.block, false)),
        }
    }
}

fn write_summary(target: &str, added: &[String], block: bool, done: bool) -> String {
    let (verb, list) = (if done { "added" } else { "would add" }, added.join(", "));
    if block {
        format!("{verb} {list} to {target}'s =for cpanfile block")
    } else {
        format!("{verb} a =for cpanfile block to {target}, with {list}")
    }
}

pub fn write_preview(target: &str, added: &[String]) -> Result<String, String> {
    let text = std::fs::read_to_string(target).map_err(|e| format!("{target}: {e}"))?;
    let new = crate::scan::write_block(&text, added);
    let lines: Vec<&str> = new.strip_prefix('\u{feff}').unwrap_or(&new).lines().collect();
    let Some(i) = lines.iter().position(|l| l.trim_end() == "=begin cpanfile" || *l == "=for cpanfile" || l.starts_with("=for cpanfile ")) else {
        return Ok(String::new());
    };
    let end = if lines[i].starts_with("=begin") {
        lines[i..].iter().position(|l| l.trim_end() == "=end cpanfile").map(|j| i + j)
    } else {
        let j = lines[i + 1..].iter().position(|l| l.trim().is_empty() || l.starts_with('=')).map_or(lines.len(), |j| i + 1 + j);
        Some(if lines.get(j).is_some_and(|l| l.trim_end() == "=cut") { j } else { j - 1 })
    };
    let end = end.unwrap_or(lines.len() - 1);
    Ok(lines[i..=end].iter().map(|l| format!("{l}\n")).collect())
}

pub fn auto(r: &RunArgs, block: Option<String>) -> Result<(Option<String>, AutoFound), String> {
    let c = crate::scan::command_line(&r.rest);
    // perl would stop on a missing script, but only after the install
    if let Some(t) = c.script.as_ref().filter(|t| !Path::new(t).is_file()) {
        return Err(format!("caravan run --auto: {t} isn't a file"));
    }
    for w in &r.with {
        with_spec(w)?;
    }
    let script = c.script.clone();
    if script.is_none() && c.modules.is_empty() && c.code.is_empty() {
        return Err("caravan run --auto needs a script file, -e code, or modules on the command line (-MFoo)".into());
    }
    let perl = crate::scan::perl().ok_or("caravan run --auto: no perl on PATH to check core modules with")?;
    let (mut extra, mut inc) = (c.modules, c.inc);
    for code in &c.code {
        let (used, libs) = crate::scan::code_modules(code);
        extra.extend(used);
        inc.extend(libs);
    }
    let found = crate::scan::scan(script.as_deref().map(Path::new), extra, &inc, &perl)?;
    let added = crate::scan::added(found, block.as_deref(), &with_names(r));
    let label = script.unwrap_or_else(|| "the command line".into());
    // a block that names no modules (comments only) leaves nothing out
    let names = block.as_deref().is_some_and(|b| !crate::scan::block_modules(b).is_empty());
    let found = AutoFound { script: label, added, block: block.is_some(), names, with: !r.with.is_empty() };
    Ok((block, found))
}

fn with_names(r: &RunArgs) -> Vec<String> {
    r.with.iter().filter_map(|w| with_spec(w).ok()).map(|s| s.module).collect()
}

pub fn write_target(r: &RunArgs) -> Result<&String, String> {
    let target = r.rest.first().filter(|t| Path::new(t).is_file()).ok_or("caravan run --auto --write needs a script file")?;
    if !r.with.is_empty() {
        return Err(format!(
            "caravan run --auto --write writes only what the scan finds, and doesn't take --with: add this to {target}'s =for cpanfile block by hand:\n{}",
            r.with.iter().map(|w| block_line(w).unwrap_or_else(|_| w.clone())).collect::<Vec<_>>().join("\n")
        ));
    }
    if r.rest.len() > 1 || r.refresh {
        return Err("caravan run --auto --write only writes the script's =for cpanfile block, and doesn't run it: give it just the script".into());
    }
    Ok(target)
}

/// The script doesn't run, so the block can be checked first
pub fn write(r: &RunArgs, block: Option<&str>) -> ExitCode {
    let target = match write_target(r) {
        Ok(t) => t,
        Err(e) => {
            return crate::errors::exit_with(2, &e);
        }
    };
    let result = (|| -> Result<Vec<String>, String> {
        let perl = crate::scan::perl().ok_or("caravan run --auto: no perl on PATH to check core modules with")?;
        let added = crate::scan::added(crate::scan::scan(Some(Path::new(target)), vec![], &[], &perl)?, block, &[]);
        if added.is_empty() {
            return Ok(added);
        }
        // a symlink's target is the script; a read-only script stays as it is
        let path = std::fs::canonicalize(target).map_err(|e| format!("{target}: {e}"))?;
        if std::fs::metadata(&path).map_err(|e| format!("{target}: {e}"))?.permissions().readonly() {
            return Err(format!("{target} is read-only"));
        }
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{target}: {e}"))?;
        let new = crate::scan::write_block(&text, &added);
        crate::atomic::rewrite(&path, new.as_bytes()).map_err(|e| format!("{target}: {e}"))?;
        Ok(added)
    })();
    match result {
        Ok(added) if added.is_empty() => {
            eprintln!("caravan run --auto --write: found no modules to add to {target}; nothing to write");
            ExitCode::SUCCESS
        }
        Ok(added) => {
            eprintln!("caravan run --auto --write: {}", write_summary(target, &added, block.is_some(), true));
            eprintln!("Check the list (it's a best guess from the use lines), then run it: caravan run {target}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            crate::errors::exit_with(1, &e)
        }
    }
}

/// `caravan run --with` in a project: a hidden environment of the project's modules and the extras.
/// Every version the project's snapshot pins is a hard pin, so the extras are added and nothing of
/// the project's changes. Nothing goes into the project's files.
pub fn run_layered(project: &Ctx, r: RunArgs) -> ExitCode {
    let p = project.project();
    let fail = |msg: String, code: u8| {
        crate::errors::print_error(msg);
        ExitCode::from(code)
    };
    let (Ok(cpanfile_text), Ok(snapshot_bytes)) = (std::fs::read_to_string(&p.cpanfile), std::fs::read(&p.snapshot)) else {
        return fail(format!("error: caravan run --with adds to the project's {}, and there's none: run `caravan install{}` first", p.snapshot_name(), p.flag()), 1);
    };
    let snapshot = match crate::snapshot::parse(&String::from_utf8_lossy(&snapshot_bytes)) {
        Ok(s) => s,
        Err(e) => return fail(format!("! {}: {e:#}", p.snapshot.display()), 1),
    };
    let Some(env) = crate::project_state::read_env(project) else {
        return fail(format!("error: the project isn't installed: run `caravan install{}` first", p.flag()), 1);
    };
    let (features, _) = crate::project::recorded_features(&env);
    let pure_perl = crate::context::recorded_pure_perl(&env);
    // the perl the project was installed for builds the extras too: their XS against its builds
    let Some(perl) = env["perl"]["path"].as_str().map(PathBuf::from) else {
        return fail(format!("error: {} doesn't record the project's perl: run `caravan install{}` again", p.env_json().display(), p.flag()), 1);
    };
    let root = project.root();
    let mut cpanfile = format!("# caravan run --with on {}: the project's cpanfile, then the extras\n", p.cpanfile.display());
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
    let env_json = dir.join(".caravan/env.json");
    let snap = dir.join("cpanfile.snapshot");
    if r.refresh {
        let _ = std::fs::remove_file(&snap);
        let _ = std::fs::remove_file(&env_json);
    }
    if !snap.exists()
        && let Err(e) = crate::atomic::write_atomic(&snap, &snapshot_bytes, false)
    {
        return fail(format!("! {}: {e}", snap.display()), 1);
    }
    let mut ctx = Ctx::env_at(&dir);
    ctx.toml = project.toml.clone();
    ctx.settings = project.settings.clone();
    ctx.opts.features = crate::project::FeatureChoice::Explicit(features);
    ctx.opts.pure_perl = Some(pure_perl.on);
    ctx.prefs_root = Some(root.clone());
    ctx.pin_root = Some(root.clone());
    let extras = r.with.iter().filter_map(|s| with_spec(s).ok().map(|s| s.module)).collect();
    ctx.locked = Some(std::sync::Arc::new(crate::context::Locked::new(snapshot.clone(), format!("the project's {}", p.snapshot_name()), &p.snapshot_name(), extras)));
    let recorded = crate::paths::read_json(&env_json);
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        if !matches!(stale, crate::project_state::Stale::NotInstalled) {
            eprintln!("caravan run: the environment --with adds to the project is out of date: {}; installing it again", stale.reason(&ctx));
        }
        if let Err(e) = check_with_perl(&r.with, &perl, "the project's perl is") {
            return fail(e, 1);
        }
        let code = install_for(&ctx, Some(perl), false);
        if code != ExitCode::SUCCESS {
            return code;
        }
    }
    if let Err(e) = check_layer(&snapshot, &dir, &env, &p.snapshot_name()) {
        return fail(format!("error: {e}"), 1);
    }
    drop(_lock);
    let Some(target) = r.rest.first() else {
        return fail("error: caravan run needs a script or a command to run".into(), 2);
    };
    let mut argv = perl_for(target, false);
    argv.extend(r.rest);
    ctx.prepared = true;
    crate::project::run(ctx, ProjectCommand::Exec { argv })
}

/// Checked before the install, whose error would blame CARAVAN_PERL and the cpanfile
fn check_with_perl(with: &[String], perl: &Path, whose: &str) -> Result<(), String> {
    for spec in with {
        let Ok(s) = with_spec(spec) else { continue };
        let Some(want) = s.version.filter(|_| s.module == "perl") else { continue };
        let Ok(found) = crate::perl::Perl::detect_cached(perl) else { continue };
        if !crate::engine::satisfy_version(&found.version, &want) {
            let hint = crate::perls::decimal_hint(&want).unwrap_or_default();
            return Err(format!("error: --with {} needs perl {}{hint}, and {whose} {} ({})", spec.trim(), crate::resolve::show_req(&want), crate::perl::dotted(&found.version), perl.display()));
        }
    }
    Ok(())
}

fn layer_dir(cpanfile: &str, snapshot: &[u8], features: &[String], perl: &serde_json::Value, pure_perl: &crate::context::PurePerl) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    for part in [b"layer".as_slice(), cpanfile.as_bytes(), snapshot, features.join(",").as_bytes()] {
        h.update(part);
        h.update(b"\0");
    }
    // only when it's on: a compiled environment keeps its name
    if pure_perl.on {
        h.update(b"pure-perl");
        h.update(b"\0");
    }
    for k in ["path", "version", "archname"] {
        h.update(perl[k].as_str().unwrap_or("").as_bytes());
        h.update(b"\0");
    }
    let hex: String = crate::hash::hex(&h.finalize()[..8]);
    crate::dirs::caravan_home().join("scripts").join(hex)
}

/// The project's builds must stay on @INC: another build of an XS dist would load another .so.
/// No .pm file of the project's may be in an extra's dist too: one would hide the other.
fn check_layer(project: &crate::snapshot::Snapshot, dir: &Path, project_env: &serde_json::Value, snap_name: &str) -> Result<(), String> {
    let layered = crate::snapshot::Snapshot::load(&dir.join("cpanfile.snapshot")).map_err(|e| format!("{}: {e:#}", dir.join("cpanfile.snapshot").display()))?;
    let env: serde_json::Value = std::fs::read_to_string(dir.join(".caravan/env.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let ours: std::collections::HashMap<String, &crate::snapshot::SnapshotDist> = project.dists.iter().map(|d| (d.info().dist, d)).collect();
    let mut extras = vec![];
    for d in &layered.dists {
        match ours.get(&d.info().dist) {
            Some(o) if o.name != d.name => return Err(format!("the project's {snap_name} pins {}, and the environment --with adds has {}\n{}", o.name, d.name, crate::context::held_hint(snap_name))),
            Some(_) => {}
            None => extras.push(d),
        }
    }
    // a package in both is fine in two files (Types-Serialiser and JSON-PP both declare
    // JSON::PP::Boolean); the same file in both hides one
    let builds = Builds::new(project_env, &env);
    for d in &extras {
        for pkg in d.provides.keys() {
            let Some(o) = project.dists.iter().find(|o| o.provides.contains_key(pkg)) else { continue };
            let hidden = match (builds.module_files(&o.name), builds.module_files(&d.name)) {
                // a dist that's not on @INC hides nothing, and nothing hides it
                (None, _) | (_, None) => None,
                (Some(Some(ours)), Some(Some(theirs))) => ours.keys().find(|f| theirs.contains_key(*f)).cloned(),
                // a build on @INC that can't be read: the package name is all there is to go by
                _ => Some(crate::module_name::to_file(pkg)),
            };
            if let Some(file) = hidden {
                return Err(format!("{file} is in both {} (the project's) and {} (what --with adds): the one first on @INC would hide the other", o.name, d.name));
            }
        }
    }
    let (perl, ours_perl) = (&env["perl"], &project_env["perl"]);
    if perl["version"] != ours_perl["version"] || perl["archname"] != ours_perl["archname"] {
        return Err(format!(
            "the environment --with adds was built for perl {} ({}), and the project for perl {} ({})",
            perl["version"].as_str().unwrap_or("?"),
            perl["archname"].as_str().unwrap_or("?"),
            ours_perl["version"].as_str().unwrap_or("?"),
            ours_perl["archname"].as_str().unwrap_or("?")
        ));
    }
    let inc: std::collections::HashSet<&str> = env["inc"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).collect();
    if let Some(missing) = project_env["inc"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).find(|l| !inc.contains(l)) {
        return Err(format!("the environment --with adds doesn't load the project's build {missing}: it would run other builds than the project's"));
    }
    Ok(())
}

/// By their release's name ("JSON-PP-4.19")
struct Builds {
    dirs: std::collections::HashMap<String, PathBuf>,
    loaded: std::cell::RefCell<std::collections::HashMap<String, Option<std::collections::BTreeMap<String, PathBuf>>>>,
}

impl Builds {
    fn new(project_env: &serde_json::Value, env: &serde_json::Value) -> Builds {
        let mut dirs = std::collections::HashMap::new();
        for e in [project_env, env] {
            for lib in e["inc"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(Path::new) {
                // .../AUTHOR/Foo-1.0/blib/lib (or blib/arch)
                if let Some(dir) = lib.parent().filter(|b| b.ends_with("blib")).and_then(Path::parent)
                    && let Some(name) = dir.file_name()
                {
                    dirs.entry(name.to_string_lossy().into_owned()).or_insert_with(|| dir.to_path_buf());
                }
            }
        }
        Builds { dirs, loaded: Default::default() }
    }

    /// None when the release isn't on either @INC, Some(None) when its build can't be read
    fn module_files(&self, name: &str) -> Option<Option<std::collections::BTreeMap<String, PathBuf>>> {
        let dir = self.dirs.get(name)?;
        Some(self.loaded.borrow_mut().entry(name.to_string()).or_insert_with(|| crate::store::Artifact::load(dir).ok().map(|a| a.module_files())).clone())
    }
}

/// For a file whose #! isn't perl's, `perl -e RUN_SCRIPT`: perl would hand it back to that
/// interpreter, and the kernel would run caravan again. Nothing for a command.
pub(crate) fn perl_for(target: &str, script: bool) -> Vec<String> {
    let path = Path::new(target);
    let file = path.is_file();
    let perl = script || (file && caravan_shebang(path).is_some()) || crate::script::runs_with_perl(target);
    if !perl {
        vec![]
    } else if file && !perl_shebang(path) {
        // `--`: perl's switches before the file (`--auto -MFoo tool`) go to the perl it runs again
        vec!["perl".into(), "-e".into(), RUN_SCRIPT.into(), "--".into()]
    } else {
        vec!["perl".into()]
    }
}

/// A `#!/usr/bin/env -S caravan run [--script]` line: Some(whether it has --script)
pub(crate) fn caravan_shebang(path: &Path) -> Option<bool> {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let line = text.strip_prefix("#!")?.lines().next()?;
    let words: Vec<&str> = line.split_whitespace().collect();
    let i = words.windows(2).position(|w| Path::new(w[0]).file_name().is_some_and(|f| f == "caravan") && w[1] == "run")?;
    Some(words[i + 2..].contains(&"--script"))
}

/// perl hands a script whose #! line doesn't name perl to the interpreter that line names only when
/// its own argv[0] has "perl" in it (toke.c), so this perl runs itself again as `caravan-run`.
const RUN_SCRIPT: &str = r#"exec { $^X } "caravan-run", @ARGV; die "$^X: $!\n""#;

/// True for a file without a #! line too
fn perl_shebang(path: &Path) -> bool {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    let first = String::from_utf8_lossy(&head[..n]);
    !first.starts_with("#!") || first.lines().next().is_some_and(|l| l.contains("perl"))
}

pub(crate) fn write_cpanfile(dir: &Path, text: &str) -> Result<(), String> {
    let cf = dir.join("cpanfile");
    if std::fs::read_to_string(&cf).ok().as_deref() == Some(text) {
        return Ok(());
    }
    std::fs::write(&cf, text).map_err(|e| format!("{}: {e}", cf.display()))
}

static RUN_LEVEL: std::sync::OnceLock<Verbosity> = std::sync::OnceLock::new();

pub fn set_run_verbosity(r: &RunArgs) {
    let level = Verbosity::from_flags(r.quiet, r.verbose);
    crate::event::set_verbosity(level);
    let _ = RUN_LEVEL.set(level);
}

pub(crate) fn run_level() -> Verbosity {
    RUN_LEVEL.get().copied().unwrap_or(Verbosity::Normal)
}

/// What it prints goes to stderr: stdout is the script's
pub(crate) fn install_quietly(ctx: Ctx, level: Verbosity, frozen: bool) -> ExitCode {
    let dir = ctx.root();
    let cwd = std::env::current_dir().ok();
    if let Err(e) = std::env::set_current_dir(&dir) {
        return crate::errors::exit_with(1, format!("{}: {e}", dir.display()));
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let to_stderr = crate::platform::StdoutToStderr::start();
    let code = crate::project::run_at(ctx, level, Ok(ProjectCommand::Install { frozen }));
    let _ = std::io::stdout().flush();
    drop(to_stderr);
    if let Some(c) = cwd {
        let _ = std::env::set_current_dir(c);
    }
    code
}

/// A perl switch (-e, -MFoo), a .pl or .t file, or a file with a perl #!; anything else is a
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
        assert!(parse(v(&["--frozen", "app.pl", "--frozen"])).unwrap().frozen, "--frozen before the target is caravan's");
        assert_eq!(parse(v(&["app.pl", "--frozen"])).unwrap().rest, v(&["app.pl", "--frozen"]));
        let r = parse(v(&["-q", "-vv", "--verbose", "s.pl", "-q", "-v"])).unwrap();
        assert!(r.quiet && r.verbose == 3);
        assert_eq!(r.rest, v(&["s.pl", "-q", "-v"]));
        assert_eq!(parse(v(&["-q", "--", "-e", "1"])).unwrap().rest, v(&["-e", "1"]));
        assert!(parse(v(&["--test", "app.pl"])).unwrap_err().contains("caravan test-deps"));
        assert!(parse(v(&["--no-test", "app.pl"])).is_err());
        assert_eq!(parse(v(&["app.pl", "--test"])).unwrap().rest, v(&["app.pl", "--test"]));
    }

    #[test]
    fn block() {
        let s = "#!/usr/bin/env -S caravan run --script\nuse strict;\n\n=begin cpanfile\n\nrequires 'Plack', '1.0';\n\n=end cpanfile\n\n=cut\n\nprint 1;\n";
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
        let commented = "=for cpanfile\nTry::Tiny >= 0.30 # required\nDBI Plack # two\nrequires 'X'; # cpanfile\nFoo#bar\n\n";
        assert_eq!(
            inline_block(commented).as_deref(),
            Some("\nrequires 'Try::Tiny', '0.30'; # required\nrequires 'DBI';\nrequires 'Plack'; # two\nrequires 'X'; # cpanfile\nFoo#bar\n"),
            "a comment after compact specs is kept; one with no space before # isn't a comment"
        );
        let cut = "#!/usr/bin/env perl\n=for cpanfile\nDBI==3\n=cut\nprint 1;\n";
        assert_eq!(inline_block(cut).as_deref(), Some("\nrequires 'DBI', '== 3';\n"), "=cut with no blank line before it ends the paragraph");
    }

    #[test]
    fn block_lines() {
        assert_eq!(block_line("Plack").unwrap(), "Plack");
        assert_eq!(block_line("JSON::PP >= 4").unwrap(), "JSON::PP>=4");
        assert_eq!(block_line("Foo@1.0").unwrap(), "Foo@1.0");
        assert_eq!(block_line("Foo>=1,<2").unwrap(), "Foo>=1,<2");
        assert_eq!(block_line("Foo@git+https://example.com/Foo.git#v1").unwrap(), "requires 'Foo', git => 'https://example.com/Foo.git', ref => 'v1';", "a source: a cpanfile line");
    }

    #[test]
    fn with_lines() {
        assert_eq!(with_line("Plack").unwrap(), "requires 'Plack';\n");
        assert_eq!(with_line("JSON::PP>=4").unwrap(), "requires 'JSON::PP', '4';\n");
        assert_eq!(with_line("Foo == 1.0").unwrap(), "requires 'Foo', '== 1.0';\n");
        assert_eq!(with_line("Foo>=1,<2").unwrap(), "requires 'Foo', '>= 1, < 2';\n");
        assert_eq!(with_line("Foo@1.0").unwrap(), "requires 'Foo', '== 1.0';\n", "as caravan add reads it");
        let tilde = with_line("Foo~1.0").unwrap_err();
        assert!(tilde.contains("'Foo>=1.0'"), "{tilde}");
        assert!(with_line("1Foo").is_err(), "not a module name");
        assert!(with_line("Foo'; system('x'); '").is_err());
        assert!(with_line(">=1").is_err());
        assert_eq!(with_line("Foo/Bar.pm").unwrap(), "requires 'Foo::Bar';\n", "a module as perl names its file");
        assert_eq!(with_line("Foo@dist:AUTHOR/Foo-1.0.tar.gz").unwrap(), "requires 'Foo', dist => 'AUTHOR/Foo-1.0.tar.gz';\n");
        assert_eq!(with_line("Foo@git+https://example.com/Foo.git#v1").unwrap(), "requires 'Foo', git => 'https://example.com/Foo.git', ref => 'v1';\n");
        assert_eq!(with_line("Foo@https://example.com/Foo-1.0.tar.gz").unwrap(), "requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz';\n");
        let dir = crate::testutil::TempDir::new("with-lines");
        let l = with_line(&format!("Foo@{}", dir.display())).unwrap();
        let real = if cfg!(unix) { std::fs::canonicalize(&dir).unwrap() } else { dir.to_path_buf() };
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(l, format!("requires 'Foo', url => '{}';\n", crate::http::file_url(&real)));
        let e = with_line("dist:AUTHOR/Foo-1.0.tar.gz").unwrap_err();
        assert!(e.contains("caravan run --with needs the module name") && e.contains("caravan run --with Its::Module@dist:AUTHOR/Foo-1.0.tar.gz"), "{e}");
        assert!(with_line("Foo@./no-such-dir-here").unwrap_err().contains("no such file or directory"));
    }

    #[test]
    fn perl_for_targets() {
        let dir = crate::testutil::TempDir::new("perl-for");
        let f = |name: &str, text: &str| {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            p.to_string_lossy().into_owned()
        };
        let caravan = f("tool", "#!/usr/bin/env -S caravan run --script\nprint 1;\n");
        let plain = f("tool2", "print 1;\n");
        let sh = f("tool3", "#!/bin/sh\necho\n");
        let perl = f("tool4", "#!/usr/bin/perl\nprint 1;\n");
        assert_eq!(caravan_shebang(Path::new(&caravan)), Some(true));
        assert_eq!(caravan_shebang(Path::new(&f("tool5", "#!/usr/bin/env -S /opt/bin/caravan run\n"))), Some(false));
        assert_eq!(caravan_shebang(Path::new(&sh)), None);
        assert_eq!(perl_for(&caravan, false)[..2], v(&["perl", "-e"]), "caravan's own #! is run by a perl that won't hand it back");
        assert_eq!(perl_for(&plain, true), v(&["perl"]), "a script (a block) without a #!");
        assert!(perl_for(&plain, false).is_empty() && perl_for(&sh, false).is_empty(), "a command");
        assert_eq!(perl_for(&perl, false), v(&["perl"]));
        assert_eq!(perl_for("-e", false), v(&["perl"]));
    }

    #[test]
    fn run_script_as_main() {
        let dir = crate::testutil::TempDir::new("run-script");
        let f = dir.join("t1.pl");
        let text = "#!/usr/bin/env -S caravan run --script\nprint \"$0 @ARGV\\n\";\nprint caller() ? \"caller\\n\" : \"main\\n\";\nprint scalar <DATA>;\n$! = 2;\nundef\n__END__\ndata\n";
        std::fs::write(&f, text).unwrap();
        let perl = crate::perl::which("perl").unwrap();
        let out = std::process::Command::new(perl).arg("-e").arg(RUN_SCRIPT).arg(&f).arg("a").output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        // (a perl on Windows ends its lines with \r\n)
        assert_eq!(String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"), format!("{} a\nmain\ndata\n", f.display()));
        assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    }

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
        let dir = crate::testutil::TempDir::new("layer-checks");
        std::fs::create_dir_all(dir.join(".caravan")).unwrap();
        let perl = serde_json::json!({"version": "5.40.0", "archname": "darwin-2level"});
        let project_env = serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0/blib/lib"]});
        let check = |layered: &Snapshot, env: serde_json::Value| {
            std::fs::write(dir.join("cpanfile.snapshot"), layered.emit()).unwrap();
            std::fs::write(dir.join(".caravan/env.json"), env.to_string()).unwrap();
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
        dup.add(dist("Baz-3.0", "A/AU/AUTHOR/Baz-3.0.tar.gz", &[("Baz", "3.0"), ("Foo::Util", "3.0")]));
        assert_eq!(check(&dup, ok_env.clone()), Ok(()), "Baz-3.0 isn't on @INC: it hides nothing");
        let unread_env = serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0/blib/lib", "/b/Bar-2.0/blib/lib", "/b/Baz-3.0/blib/lib"]});
        let e = check(&dup, unread_env).unwrap_err();
        assert!(e.contains("Foo/Util.pm is in both Foo-1.0") && e.contains("Baz-3.0"), "builds on @INC that can't be read: the package's file {e}");
        let build = |name: &str, files: &[&str]| {
            let b = dir.join("b").join(name);
            for f in files {
                let p = b.join("blib/lib").join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, "1;\n").unwrap();
            }
            std::fs::create_dir_all(b.join("blib/meta")).unwrap();
            // (the file list is read again)
            let _ = std::fs::remove_file(b.join("blib/meta/caravan-files.json"));
            std::fs::write(b.join(crate::store::INSTALL_JSON), serde_json::json!({"name": name.rsplit_once('-').unwrap().0, "provides": {}}).to_string()).unwrap();
            b.join("blib/lib").display().to_string()
        };
        let foo = build("Foo-1.0", &["Foo.pm", "Foo/Util.pm"]);
        let baz = build("Baz-3.0", &["Baz.pm"]);
        let built_env = serde_json::json!({"perl": perl, "inc": [foo, baz]});
        let built_project_env = serde_json::json!({"perl": perl, "inc": [foo]});
        let check_built = |layered: &Snapshot| {
            std::fs::write(dir.join("cpanfile.snapshot"), layered.emit()).unwrap();
            std::fs::write(dir.join(".caravan/env.json"), built_env.to_string()).unwrap();
            check_layer(&project, &dir, &built_project_env, "cpanfile.snapshot")
        };
        assert_eq!(check_built(&dup), Ok(()), "Foo::Util in Baz.pm hides nothing");
        build("Baz-3.0", &["Foo/Util.pm"]);
        let e = check_built(&dup).unwrap_err();
        assert!(e.contains("Foo/Util.pm is in both Foo-1.0 (the project's) and Baz-3.0"), "{e}");

        let e = check(&layered, serde_json::json!({"perl": perl, "inc": ["/b/Foo-1.0-rebuilt/blib/lib"]})).unwrap_err();
        assert!(e.contains("/b/Foo-1.0/blib/lib"), "{e}");

        let e = check(&layered, serde_json::json!({"perl": {"version": "5.38.0", "archname": "darwin-2level"}, "inc": ["/b/Foo-1.0/blib/lib"]})).unwrap_err();
        assert!(e.contains("perl 5.38.0") && e.contains("perl 5.40.0"), "{e}");
    }

    #[test]
    fn script_env_wanted() {
        let none = RunArgs::default();
        assert!(!wanted(&none, None, true), "in a project, a plain run is the project's");
        assert!(wanted(&none, None, false), "outside one, a script gets its own (core only)");
        assert!(wanted(&none, Some(""), true), "a block wins over the project, as in uv");
        assert!(!wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, None, true), "in a project, --with adds to the project");
        assert!(wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, Some(""), true), "--with adds to a block, which stays self-contained");
        assert!(wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, None, false));
        assert!(wanted(&RunArgs { script: true, ..Default::default() }, None, true));
    }
}
