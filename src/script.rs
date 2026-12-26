//! `bead run` for scripts (PER-72), as `uv run` does with inline metadata: a script with a
//! `=begin cpanfile` block, or run with `--with`, gets its own cached environment, a hidden
//! project in `$BEAD_HOME/scripts/<hash>`, installed into the artifact repository and run with exec's
//! isolation. Inside a project without either, `bead run` stays the project's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
/// (`bead run -q -- -e ...` gives perl's -e, after bead's own options, as `--` ends them)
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

/// Whether `bead run` gives the target its own environment: an inline block, `--with` or
/// `--script`, or no project around it.
pub fn wanted(r: &RunArgs, block: Option<&str>, in_project: bool) -> bool {
    block.is_some() || !r.with.is_empty() || r.script || !in_project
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
fn caller_perl() -> Option<PathBuf> {
    if crate::perls::pinned().is_some_and(|(v, _)| v != "system") {
        return None;
    }
    // as `bead exec` picks it (carmel::other_perl)
    match crate::perls::pinned_bin() {
        Some(bin) => Some(bin.join("perl")),
        None => crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p)),
    }
}

/// The script environment's install, for `perl` (as $BEAD_PERL, restored after)
fn install_for(dir: &Path, perl: Option<PathBuf>) -> ExitCode {
    let Some(perl) = perl else { return install_quietly(dir, vec!["install".into()]) };
    let saved = std::env::var_os("BEAD_PERL");
    // SAFETY: bead runs no other thread between installs
    unsafe { std::env::set_var("BEAD_PERL", &perl) };
    let code = install_quietly(dir, vec!["install".into()]);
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
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let dir = env_dir(&cpanfile);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("! {}: {e}", dir.display());
        return ExitCode::from(1);
    }
    // one install at a time per environment: a second run waits, then finds it installed
    let _lock = match Lock::take(&dir.join(".lock")) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("! {}: {e}", dir.display());
            return ExitCode::from(1);
        }
    };
    let env = dir.join(".bead/env.json");
    if let Err(e) = write_cpanfile(&dir, &cpanfile) {
        eprintln!("! {e}");
        return ExitCode::from(1);
    }
    if r.refresh {
        let _ = std::fs::remove_file(dir.join("cpanfile.snapshot"));
        let _ = std::fs::remove_file(&env);
    }
    enter_env(&dir);
    // installed, and still as installed: the project check (inputs, the perl, every build
    // still in the artifact repository), else installed again
    let recorded = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(stale) = crate::project_state::check(recorded.as_ref(), true) {
        use crate::project_state::Stale;
        match &stale {
            Stale::NotInstalled => {}
            Stale::Perl(now, was) => eprintln!("bead run: the script's environment was built for perl {was}, and this is perl {now}; installing it again"),
            _ => eprintln!("bead run: the script's environment is out of date: {}; installing it again", stale.reason()),
        }
        let code = install_for(&dir, caller_perl());
        if code != ExitCode::SUCCESS {
            return code;
        }
        // built for the perl that runs the script, or it doesn't run
        let built = std::fs::read_to_string(&env).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
        if let Some((version, arch, p, now)) = built.as_ref().and_then(|b| crate::carmel::other_perl(&b["perl"])) {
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
    crate::carmel::main_native(args)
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

/// Make `dir` the project bead's native commands work on, its .perl-version the pin: one
/// environment per process (both are set once)
pub(crate) fn enter_env(dir: &Path) {
    crate::carmel::set_project_root(dir);
    crate::perls::set_pin_base(dir);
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
    crate::carmel::set_native_verbosity(&flags);
    let _ = RUN_VERBOSITY.set(flags);
}

/// An install in `dir` (`args`: bead install's), with what it prints on stderr: stdout is the
/// script's. For a script's environment, and `bead run` installing its project first; with
/// `bead run`'s -q or -v.
pub(crate) fn install_quietly(dir: &Path, mut args: Vec<String>) -> ExitCode {
    args.extend(RUN_VERBOSITY.get().into_iter().flatten().cloned());
    let cwd = std::env::current_dir().ok();
    if let Err(e) = std::env::set_current_dir(dir) {
        eprintln!("! {}: {e}", dir.display());
        return ExitCode::from(1);
    }
    use std::io::Write;
    let _ = std::io::stdout().flush();
    // SAFETY: plain fd calls; fd 1 is restored before anything else writes to it
    let saved = unsafe { libc::dup(1) };
    if saved >= 0 {
        unsafe { libc::dup2(2, 1) };
    }
    let code = crate::carmel::main_native(args);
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

/// An flock(2) on a file, released when dropped.
pub(crate) struct Lock(std::fs::File);

impl Lock {
    pub(crate) fn take(path: &Path) -> std::io::Result<Lock> {
        use std::os::fd::AsRawFd;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        // SAFETY: flock on an fd this File owns
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Lock(f))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: as above
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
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

    #[test]
    fn script_env_wanted() {
        let none = RunArgs::default();
        assert!(!wanted(&none, None, true), "in a project, a plain run is the project's");
        assert!(wanted(&none, None, false), "outside one, a script gets its own (core only)");
        assert!(wanted(&none, Some(""), true), "a block wins over the project, as in uv");
        assert!(wanted(&RunArgs { with: v(&["X"]), ..Default::default() }, None, true));
        assert!(wanted(&RunArgs { script: true, ..Default::default() }, None, true));
    }
}
