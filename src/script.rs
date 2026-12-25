//! `bead run` for scripts (PER-72), as `uv run` does with inline metadata: a script with a
//! `=begin cpanfile` block, or run with `--with`, gets its own cached environment, a hidden
//! project in `$BEAD_HOME/scripts/<hash>`, installed into the artifact repository and run with exec's
//! isolation. Inside a project without either, `bead run` stays the project's.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// What `bead run` takes before its target.
#[derive(Debug, Default, PartialEq)]
pub struct RunArgs {
    /// `--with SPEC`: modules on top of the script's block, `Foo` or `Foo>=1.0`
    pub with: Vec<String>,
    /// `--refresh`: resolve again instead of the cached environment's snapshot
    pub refresh: bool,
    /// `--script`: the target is a script file (the `#!/usr/bin/env -S bead run --script` form)
    pub script: bool,
    /// `--frozen`: a project's run installs only what cpanfile.snapshot pins, and fails
    /// rather than write it (PER-136)
    pub frozen: bool,
    /// the target and its arguments
    pub rest: Vec<String>,
}

/// bead run's own options come first; the target and everything after it are the command's.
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

/// `--with Foo>=1.0` as a cpanfile line: `requires 'Foo', '>=1.0';`
pub fn with_line(spec: &str) -> Result<String, String> {
    let spec = spec.trim();
    let cut = spec.find(['<', '>', '=', '!', '~', ' ', ',']).unwrap_or(spec.len());
    let (name, range) = (&spec[..cut], spec[cut..].trim_start_matches([' ', ',']).trim());
    let valid = !name.is_empty() && name.split("::").all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    if !valid {
        return Err(format!("--with {spec}: not a module name (Foo::Bar, or Foo::Bar>=1.0)"));
    }
    let q = |s: &str| s.replace('\\', "\\\\").replace('\'', "\\'");
    Ok(if range.is_empty() { format!("requires '{name}';\n") } else { format!("requires '{name}', '{}';\n", q(range)) })
}

/// Whether `bead run` gives the target its own environment: an inline block, `--with` or
/// `--script`, or no project around it.
pub fn wanted(r: &RunArgs, block: Option<&str>, in_project: bool) -> bool {
    block.is_some() || !r.with.is_empty() || r.script || !in_project
}

/// The environment's directory: its cpanfile and the perl it's for name it.
fn env_dir(cpanfile: &str) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(cpanfile.as_bytes());
    h.update(b"\0");
    h.update(std::env::var("BEAD_PERL").unwrap_or_default().as_bytes());
    let hex: String = h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    crate::bead_home().join("scripts").join(hex)
}

/// Run `r` in a script environment: the target's block and `--with` modules, installed
/// when the environment is new (or `--refresh`), then run as `bead exec` does.
pub fn run(r: RunArgs, block: Option<String>) -> ExitCode {
    let mut cpanfile = String::from("# bead run's environment for a script (PER-72)\n");
    if let Some(b) = &block {
        cpanfile.push_str(b);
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
    if !env.exists() {
        let code = install_quietly(&dir, vec!["install".into()]);
        if code != ExitCode::SUCCESS {
            return code;
        }
    }
    drop(_lock);
    let mut args = vec!["exec".to_string()];
    match r.rest.first() {
        None => {
            eprintln!("error: bead run needs a script or a command to run.");
            return ExitCode::from(2);
        }
        // a script whose #! isn't perl's (bead's own shebang): perl would hand it back to that
        // interpreter, so `do` loads it instead, with $0 and @ARGV as perl sets them
        Some(t) if Path::new(t).is_file() && !perl_shebang(Path::new(t)) && (r.script || crate::runs_with_perl(t)) => {
            args.extend(["perl".into(), "-e".into(), DO_SCRIPT.into()]);
        }
        Some(t) if r.script || crate::runs_with_perl(t) => args.push("perl".into()),
        Some(_) => {}
    }
    args.extend(r.rest);
    crate::carmel::main_native(args)
}

/// `perl -e DO_SCRIPT FILE ARGS`: run FILE as the program, without perl's #! hand-off.
/// (`do` searches @INC for a bare relative path, so it gets a ./)
const DO_SCRIPT: &str = r#"$0 = shift; my $f = $0 =~ m{^\.{0,2}/} ? $0 : "./$0"; unless (defined(do $f)) { die $@ if $@; die "$0: $!\n" if $! }"#;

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

/// An install in `dir` (`args`: bead install's), with what it prints on stderr: stdout is the
/// script's. For a script's environment, and `bead run` installing its project first.
pub(crate) fn install_quietly(dir: &Path, args: Vec<String>) -> ExitCode {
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
            Some("requires 'DBI', '==3';\nrequires 'Plack', '>= 1.005, < 2';\nrequires 'perl', '>=5.036';\nrequires 'JSON::PP', url => 'file:x.tar.gz';\n")
        );
        let one = "use strict;\n\n=for cpanfile DBI==3 Plack>=1.005\n\n=cut\n\nprint 1;\n";
        assert_eq!(inline_block(one).as_deref(), Some("requires 'DBI', '==3';\nrequires 'Plack', '>=1.005';\n"));
        let para = "=for cpanfile\nDBI==3\nTry::Tiny\n\nnot this\n=cut\n";
        assert_eq!(inline_block(para).as_deref(), Some("\nrequires 'DBI', '==3';\nrequires 'Try::Tiny';\n"));
        assert_eq!(inline_block("=for cpanfiles X\n"), None, "another format");
    }

    #[test]
    fn with_lines() {
        assert_eq!(with_line("Plack").unwrap(), "requires 'Plack';\n");
        assert_eq!(with_line("JSON::PP>=4").unwrap(), "requires 'JSON::PP', '>=4';\n");
        assert_eq!(with_line("Foo == 1.0").unwrap(), "requires 'Foo', '== 1.0';\n");
        assert_eq!(with_line("Foo, >= 1, < 2").unwrap(), "requires 'Foo', '>= 1, < 2';\n");
        assert!(with_line("Foo'; system('x'); '").is_err());
        assert!(with_line(">=1").is_err());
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
