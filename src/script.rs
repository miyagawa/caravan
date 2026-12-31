//! `caravan run` for scripts, as `uv run` does with inline metadata: a script with a
//! `=begin cpanfile` block, or run with `--with`, gets its own cached environment, a hidden
//! project in `$CARAVAN_HOME/scripts/<hash>`, installed into the artifact repository and run
//! with exec's isolation. Inside a project without either, `caravan run` stays the project's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use crate::context::Ctx;

/// What `caravan run` takes before its target.
#[derive(Debug, Default, PartialEq)]
pub struct RunArgs {
    /// `--with SPEC`: modules on top of the script's block, as `caravan add` takes them: `Foo`,
    /// `Foo@1.0`, `Foo>=1.0,<2`
    pub with: Vec<String>,
    /// `--refresh`: resolve again instead of the cached environment's snapshot
    pub refresh: bool,
    /// `--script`: the target is a script file (the `#!/usr/bin/env -S caravan run --script` form)
    pub script: bool,
    /// `--auto`: the script's `use` and `require` lines name modules too, besides its block
    pub auto: bool,
    /// `--write` (with `--auto`): what the scan found goes into the script's `=for cpanfile` block
    pub write: bool,
    /// `--dry-run` (with `--auto`): print the guess, and don't install, run or write anything
    pub dry_run: bool,
    /// `--frozen`: a project's run installs only what cpanfile.snapshot pins, and fails
    /// rather than write it
    pub frozen: bool,
    /// caravan's `-q` and `-v`/`-vv`, for the install a run may make first
    pub quiet: bool,
    pub verbose: u8,
    /// the target and its arguments
    pub rest: Vec<String>,
}

/// caravan run's own options come first; the target and everything after it are the command's.
/// (`caravan run -q -- -e ...` gives perl's -e, after caravan run's options, as `--` ends them)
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

/// The script's POD block of modules, if it has one: `=for cpanfile` (a paragraph, up to a blank
/// line or the next POD command, such as `=cut`, as perl and perldoc end it) or `=begin cpanfile` ... `=end cpanfile`, with compact specs or cpanfile lines.
pub fn inline_block(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let first = lines.find(|l| l.trim_end() == "=begin cpanfile" || l == &"=for cpanfile" || l.starts_with("=for cpanfile "))?;
    let mut raw = vec![];
    if let Some(rest) = first.strip_prefix("=for cpanfile") {
        // a =for paragraph: the rest of its line, and the lines up to a blank one or a POD
        // command (`=cut` right after the block)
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

/// A block line as cpanfile: compact specs (`DBI==3`, `Plack>=1.005 JSON::PP`, `Foo >= 1, < 2`)
/// become `requires` lines, as --with's, a ` # comment` after them kept; anything else is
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

/// `t`'s compact specs as `requires` lines, if it is some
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

/// A block's compact spec as a cpanfile line: `requires 'Foo', '1.0';`. Read as `caravan add`
/// reads a module: `Foo`, `Foo@1.0` (exactly), `Foo>=1.0,<2` (a source goes on a cpanfile line
/// of the block's own, which is read next to the script).
fn spec_line(spec: &str) -> Result<String, String> {
    let s = crate::cpanfile_edit::parse_spec(spec).map_err(|e| format!("{e:#}"))?;
    Ok(format!("{}\n", crate::cpanfile_edit::requires_stmt("requires", &s)))
}

/// What `--with SPEC` asks for, read as `caravan add` reads its argument: a module (`Foo`,
/// `Foo@1.0` exactly, `Foo>=1.0,<2`, `Foo/Bar.pm`), or a module from a source (`Foo@./dir`,
/// `Foo@../Foo-1.0.tar.gz`, `Foo@dist:AUTHOR/Foo-1.0.tar.gz`, `Foo@git+URL#REF`,
/// `Foo@https://...`). A local path is the caller's, made absolute: the environment's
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
            // `../x` from a subdirectory names the environment as `/abs/x` does (a symlink
            // stays the link, as caravan add writes it). Windows' absolute paths have no `..`
            // already, and its canonical ones are `\\?\` paths, which aren't a file URL's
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

/// `--with SPEC` as a cpanfile line (`with_spec`): `requires 'Foo', '1.0';`,
/// `requires 'Foo', git => 'https://...', ref => 'v1';`
pub fn with_line(spec: &str) -> Result<String, String> {
    let s = with_spec(spec)?;
    Ok(format!("{}\n", crate::cpanfile_edit::requires_stmt("requires", &s)))
}

/// `--with SPEC` as a line of a `=for cpanfile` block: as `--with` gives it (`Foo>=1.0`), as
/// `--write` writes its lines, else a cpanfile line (a source, a local path made absolute)
pub fn block_line(spec: &str) -> Result<String, String> {
    let line = with_line(spec)?;
    let short: String = spec.split_whitespace().collect();
    Ok(if compact(&short).as_deref() == Some(line.as_str()) { short } else { line.trim_end().to_string() })
}

/// Whether `caravan run` gives the target its own environment, self-contained (the same in a
/// project or not): an inline block or `--script` (with `--with` adding to it), or no project
/// around it. In a project, `--with` alone adds to the project instead (`run_layered`).
pub fn wanted(r: &RunArgs, block: Option<&str>, in_project: bool) -> bool {
    block.is_some() || r.script || !in_project
}

/// The environment's directory: its cpanfile and the perl it's for name it: `$CARAVAN_PERL`
/// when it's set, else the PATH perl (through a plenv shim) by its path, version and
/// archname, so switching perls gets another environment. The up-to-date check in `run`
/// still compares the perl env.json records.
fn env_dir(cpanfile: &str) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(cpanfile.as_bytes());
    h.update(b"\0");
    match std::env::var("CARAVAN_PERL").ok().filter(|v| !v.is_empty()) {
        Some(v) => h.update(v.as_bytes()),
        None => h.update(path_perl().as_bytes()),
    }
    let hex: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    crate::dirs::caravan_home().join("scripts").join(hex)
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
/// when a pin that doesn't depend on the directory ($CARAVAN_PERL, a .perl-version) names it.
fn caller_perl(ctx: &Ctx) -> Option<PathBuf> {
    if crate::perls::pinned(Some(ctx)).is_some_and(|(v, _)| v != "system") {
        return None;
    }
    // as `caravan exec` picks it (project::other_perl)
    match crate::perls::pinned_bin(Some(ctx)) {
        Some(bin) => Some(bin.join("perl")),
        None => crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)),
    }
}

/// The script environment's install, for `perl` (as $CARAVAN_PERL, restored after)
fn install_for(ctx: &Ctx, perl: Option<PathBuf>, empty: bool) -> ExitCode {
    // an environment with no modules (`caravan run -e ...` outside a project) has no summary
    // worth a line: "Installed 0 dists"
    let args = || if empty && RUN_VERBOSITY.get().is_none_or(|v| v.is_empty()) { vec!["install".into(), "-q".into()] } else { vec!["install".into()] };
    let Some(perl) = perl else { return install_quietly(ctx.clone(), args()) };
    let saved = std::env::var_os("CARAVAN_PERL");
    // SAFETY: caravan runs no other thread between installs
    unsafe { std::env::set_var("CARAVAN_PERL", &perl) };
    let code = install_quietly(ctx.clone(), args());
    match saved {
        Some(v) => unsafe { std::env::set_var("CARAVAN_PERL", v) },
        None => unsafe { std::env::remove_var("CARAVAN_PERL") },
    }
    code
}

/// Run `r` in a script environment: the target's block and `--with` modules, installed
/// when the environment is new (or `--refresh`), then run as `caravan exec` does.
pub fn run(r: RunArgs, block: Option<String>, auto: Option<AutoFound>) -> ExitCode {
    let mut cpanfile = String::from("# caravan run's environment for a script\n");
    if let Some(b) = &block {
        // its relative urls and mirrors are next to the script, not in the environment's
        // directory; made absolute, they name the environment too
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
                crate::errors::print_error(&e);
                return ExitCode::from(2);
            }
        }
    }
    if let Some(a) = &auto
        && !a.added.is_empty()
    {
        match crate::scan::cpanfile_lines(&a.added) {
            Ok(l) => cpanfile.push_str(&l),
            Err(e) => {
                crate::errors::print_error(&e);
                return ExitCode::from(2);
            }
        }
    }
    let dir = env_dir(&cpanfile);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        crate::errors::print_error(format!("{}: {e}", dir.display()));
        return ExitCode::from(1);
    }
    // one install at a time per environment: a second run waits, then finds it installed
    let _lock = match crate::atomic::FileLock::take(&dir.join(".lock")) {
        Ok(l) => l,
        Err(e) => {
            crate::errors::print_error(format!("{}: {e}", dir.display()));
            return ExitCode::from(1);
        }
    };
    let env = dir.join(".caravan/env.json");
    if let Err(e) = write_cpanfile(&dir, &cpanfile) {
        crate::errors::print_error(&e);
        return ExitCode::from(1);
    }
    if r.refresh {
        let _ = std::fs::remove_file(dir.join("cpanfile.snapshot"));
        let _ = std::fs::remove_file(&env);
    }
    let ctx = Ctx::env_at(&dir);
    // installed, and still as installed: the project check (inputs, the perl, every build
    // still in the artifact repository), else installed again
    let recorded = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        use crate::project_state::Stale;
        // a new environment says what --auto guessed, before installing it: a misspelled
        // module that exists on CPAN would be installed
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
            crate::errors::print_error(e);
            return ExitCode::from(1);
        }
        let code = install_for(&ctx, perl, block.is_none() && r.with.is_empty() && auto.as_ref().is_none_or(|a| a.added.is_empty()));
        if code != ExitCode::SUCCESS {
            return code;
        }
        // built for the perl that runs the script, or it doesn't run
        let built = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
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
    // a file with a block is a perl script, whatever its name and #! line; with --auto, the
    // script can come after perl's switches, and its #! line still counts
    let script = auto.as_ref().and_then(|_| crate::scan::command_line(&r.rest).script);
    let mut args = vec!["exec".to_string()];
    args.extend(perl_for(script.as_deref().unwrap_or(target), r.script || block.is_some() || auto.is_some()));
    args.extend(r.rest);
    crate::project::run_from_main_cli(ctx, args)
}

/// What `--auto` found in a script: the modules it adds to the block
#[derive(Debug, Default)]
pub struct AutoFound {
    pub script: String,
    pub added: Vec<String>,
    /// the script has a `=for cpanfile` block, the block names modules, and `--with` does:
    /// the notice says what the scan found beyond them
    pub block: bool,
    pub names: bool,
    pub with: bool,
}

impl AutoFound {
    fn print(&self) {
        eprintln!("{}", self.message(false));
    }

    /// " beyond its =for cpanfile block": what `added` leaves out, when it leaves out anything
    fn beyond(&self) -> &'static str {
        match (self.names, self.with) {
            (true, true) => ", beyond its =for cpanfile block and --with",
            (true, false) => ", beyond its =for cpanfile block",
            (false, true) => ", beyond --with",
            (false, false) => "",
        }
    }

    /// What the scan found; `write`: for `--write`, what it would add to the block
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

/// `--write`'s line: "added Foo to x.pl's =for cpanfile block", or with `dry_run` "would add
/// ..."; a script without a block gets a new one
fn write_summary(target: &str, added: &[String], block: bool, done: bool) -> String {
    let (verb, list) = (if done { "added" } else { "would add" }, added.join(", "));
    if block {
        format!("{verb} {list} to {target}'s =for cpanfile block")
    } else {
        format!("{verb} a =for cpanfile block to {target}, with {list}")
    }
}

/// `--write --dry-run`: the script's block as `--write` would leave it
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
        // the paragraph, then the =cut that ends it, if one does
        let j = lines[i + 1..].iter().position(|l| l.trim().is_empty() || l.starts_with('=')).map_or(lines.len(), |j| i + 1 + j);
        Some(if lines.get(j).is_some_and(|l| l.trim_end() == "=cut") { j } else { j - 1 })
    };
    let end = end.unwrap_or(lines.len() - 1);
    Ok(lines[i..=end].iter().map(|l| format!("{l}\n")).collect())
}

/// `--auto`: scan the script's `use` lines and the `-M` modules on the command line, then add
/// what the block and `--with` don't name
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

/// The modules `--with` names: the scan leaves them to `--with`'s version or source
fn with_names(r: &RunArgs) -> Vec<String> {
    r.with.iter().filter_map(|w| with_spec(w).ok()).map(|s| s.module).collect()
}

/// `--write`'s script: just the script, without `--with`, `--refresh` or arguments (also checked
/// for `--write --dry-run`)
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

/// `--auto --write`: the guess goes into the script's `=for cpanfile` block, and the script
/// doesn't run, so the block can be checked first
pub fn write(r: &RunArgs, block: Option<&str>) -> ExitCode {
    let target = match write_target(r) {
        Ok(t) => t,
        Err(e) => {
            crate::errors::print_error(&e);
            return ExitCode::from(2);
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
            crate::errors::print_error(&e);
            ExitCode::from(1)
        }
    }
}

/// `caravan run --with` in a project: one environment of the project's modules and the
/// extras. Its cpanfile is the project's with the `--with` lines added, its snapshot starts as
/// the project's, and every version the project's snapshot pins is a hard pin, so the extras
/// and what they need are added and nothing of the project's changes; a requirement the
/// snapshot rules out stops the run, naming both versions. It's built with the project's perl
/// and distroprefs and its feature selection. Nothing goes into the project's files: the
/// environment is a hidden one in `$CARAVAN_HOME/scripts/<hash>`, named by the project's
/// cpanfile and snapshot, the extras, the features, the perl and pure-Perl builds or not, so
/// changing any of them gets another one. `project` is entered and installed (`prepare_run`).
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
    // pure-Perl builds, as the project's install has them: its extras too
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
    // a new environment starts from the project's versions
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
    let recorded = std::fs::read_to_string(&env_json).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(stale) = crate::project_state::check(&ctx, recorded.as_ref(), true) {
        if !matches!(stale, crate::project_state::Stale::NotInstalled) {
            eprintln!("caravan run: the environment --with adds to the project is out of date: {}; installing it again", stale.reason(&ctx));
        }
        if let Err(e) = check_with_perl(&r.with, &perl, "the project's perl is") {
            return fail(e, 1);
        }
        // a conflict with the project's versions says what to do itself (`Held::hint`)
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
    let mut args = vec!["exec".to_string()];
    args.extend(perl_for(target, false));
    args.extend(r.rest);
    ctx.prepared = true;
    crate::project::run_from_main_cli(ctx, args)
}

/// `--with 'perl>=5.36'` against the perl the environment is built for, which caravan names to
/// the install itself: the install's error would blame CARAVAN_PERL and the cpanfile. `whose`
/// is how the error names that perl ("the project's perl is").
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

/// The environment `--with` adds to a project: named by its cpanfile (the project's and the
/// extras), the project's snapshot, the features, the perl (`env.json`'s record of it) and
/// pure-Perl builds or not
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
    crate::dirs::caravan_home().join("scripts").join(hex)
}

/// What the environment `--with` adds to a project must keep: every dist the project's
/// snapshot pins at its version, the project's builds of them on @INC (another build of an
/// XS dist would load another .so), the project's perl, and no .pm file of the project's in a
/// dist of the extras' too (one would hide the other on @INC). A package both declare in
/// files of their own is fine.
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
    // a package in both is fine in two files (Types-Serialiser declares JSON::PP::Boolean in
    // Types/Serialiser.pm, JSON-PP in JSON/PP/Boolean.pm); the same file in both hides one
    let builds = Builds::new(project_env, &env);
    for d in &extras {
        for pkg in d.provides.keys() {
            let Some(o) = project.dists.iter().find(|o| o.provides.contains_key(pkg)) else { continue };
            let hidden = match (builds.module_files(&o.name), builds.module_files(&d.name)) {
                // a dist that's not on @INC (only built with, or of a feature left out)
                // hides nothing, and nothing hides it
                (None, _) | (_, None) => None,
                (Some(Some(ours)), Some(Some(theirs))) => ours.keys().find(|f| theirs.contains_key(*f)).cloned(),
                // a build on @INC that can't be read: the package name is all there is to go by
                _ => Some(format!("{}.pm", pkg.replace("::", "/"))),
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

/// The builds the project's and the layered environment's env.json put on @INC, by their
/// release's name ("JSON-PP-4.19"), loaded when they're asked for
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

    /// The .pm files a release's build puts on @INC ("JSON/PP/Boolean.pm"): None when the
    /// release isn't on either @INC, Some(None) when its build can't be read
    fn module_files(&self, name: &str) -> Option<Option<std::collections::BTreeMap<String, PathBuf>>> {
        let dir = self.dirs.get(name)?;
        Some(self.loaded.borrow_mut().entry(name.to_string()).or_insert_with(|| crate::store::Artifact::load(dir).ok().map(|a| a.module_files())).clone())
    }
}

/// What runs `target` under exec: perl for a perl script (`script`: it is one), and for a
/// file whose #! isn't perl's (caravan's own shebang) `perl -e RUN_SCRIPT`: perl would hand it
/// back to that interpreter, and the kernel would run caravan again, so RUN_SCRIPT runs perl on
/// it with an argv[0] perl doesn't hand off from. Nothing for a command.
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

/// `perl -e RUN_SCRIPT FILE ARGS`: run FILE as perl's main program, without perl's #! hand-off.
/// perl hands a script whose #! line doesn't name perl to the interpreter that line names only
/// when its own argv[0] has "perl" in it (toke.c), so this perl runs itself again as
/// `caravan-run`. The script is the program, as `perl FILE` makes it: $0, `caller`, `__END__`'s
/// DATA and the exit status are what they'd be.
const RUN_SCRIPT: &str = r#"exec { $^X } "caravan-run", @ARGV; die "$^X: $!\n""#;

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

/// `caravan run`'s -q / -v, as the install it makes first takes them
static RUN_VERBOSITY: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Set once, from `caravan run`'s options: the installs it makes say as much as they say
pub fn set_run_verbosity(r: &RunArgs) {
    let mut flags = vec![];
    if r.quiet {
        flags.push("-q".to_string());
    }
    flags.extend(std::iter::repeat_n("-v".to_string(), r.verbose as usize));
    crate::project::set_main_cli_verbosity(&flags);
    let _ = RUN_VERBOSITY.set(flags);
}

/// An install of `ctx`'s project, from its root (`args`: caravan install's), with what it prints
/// on stderr: stdout is the script's. For a script's environment, and `caravan run` installing
/// its project first; with `caravan run`'s -q or -v.
pub(crate) fn install_quietly(ctx: Ctx, mut args: Vec<String>) -> ExitCode {
    let dir = ctx.root();
    args.extend(RUN_VERBOSITY.get().into_iter().flatten().cloned());
    let cwd = std::env::current_dir().ok();
    if let Err(e) = std::env::set_current_dir(&dir) {
        crate::errors::print_error(format!("{}: {e}", dir.display()));
        return ExitCode::from(1);
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // stdout is restored before anything else writes to it
    let to_stderr = crate::platform::StdoutToStderr::start();
    let code = crate::project::run_from_main_cli(ctx, args);
    let _ = std::io::stdout().flush();
    drop(to_stderr);
    if let Some(c) = cwd {
        let _ = std::env::set_current_dir(c);
    }
    code
}

/// `caravan run X`: X goes to the project's perl when it's a perl switch (-e, -MFoo), a .pl or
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
        // caravan's -q and -v before the target; after it they're the script's
        let r = parse(v(&["-q", "-vv", "--verbose", "s.pl", "-q", "-v"])).unwrap();
        assert!(r.quiet && r.verbose == 3);
        assert_eq!(r.rest, v(&["s.pl", "-q", "-v"]));
        assert_eq!(parse(v(&["-q", "--", "-e", "1"])).unwrap().rest, v(&["-e", "1"]));
        // --test / --no-test before the target are refused: a run's install runs no tests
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
        // the targets caravan add takes
        assert_eq!(with_line("Foo/Bar.pm").unwrap(), "requires 'Foo::Bar';\n", "a module as perl names its file");
        assert_eq!(with_line("Foo@dist:AUTHOR/Foo-1.0.tar.gz").unwrap(), "requires 'Foo', dist => 'AUTHOR/Foo-1.0.tar.gz';\n");
        assert_eq!(with_line("Foo@git+https://example.com/Foo.git#v1").unwrap(), "requires 'Foo', git => 'https://example.com/Foo.git', ref => 'v1';\n");
        assert_eq!(with_line("Foo@https://example.com/Foo-1.0.tar.gz").unwrap(), "requires 'Foo', url => 'https://example.com/Foo-1.0.tar.gz';\n");
        let dir = std::env::temp_dir().join(format!("caravan-with-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let l = with_line(&format!("Foo@{}", dir.display())).unwrap();
        let real = if cfg!(unix) { std::fs::canonicalize(&dir).unwrap() } else { dir.clone() };
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(l, format!("requires 'Foo', url => '{}';\n", crate::http::file_url(&real)));
        let e = with_line("dist:AUTHOR/Foo-1.0.tar.gz").unwrap_err();
        assert!(e.contains("caravan run --with needs the module name") && e.contains("caravan run --with Its::Module@dist:AUTHOR/Foo-1.0.tar.gz"), "{e}");
        assert!(with_line("Foo@./no-such-dir-here").unwrap_err().contains("no such file or directory"));
    }

    #[test]
    fn perl_for_targets() {
        let dir = std::env::temp_dir().join(format!("caravan-perl-for-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// a `#!/usr/bin/env -S caravan run --script` file runs as perl's main program
    #[test]
    fn run_script_as_main() {
        let dir = std::env::temp_dir().join(format!("caravan-run-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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

    /// what the environment --with adds to a project must keep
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
        let dir = std::env::temp_dir().join(format!("caravan-layer-checks-{}", std::process::id()));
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

        // a package of the project's in an extra's dist: refused when the two builds have
        // the same file, as they're on @INC; fine in a file of the extra's own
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
            std::fs::write(b.join("blib/meta/install.json"), serde_json::json!({"name": name.rsplit_once('-').unwrap().0, "provides": {}}).to_string()).unwrap();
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
        std::fs::remove_dir_all(&dir).unwrap();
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
