//! The commands of a MakeMaker Makefile that make does in its own process, where their
//! behaviour is known exactly: `true`, `touch`, `chmod`, `rm -f`, `cp`, `mv`, `mkdir -p`,
//! `echo`, and perl's `ExtUtils::Command` (`mkpath`, `touch`, `rm_f`, `rm_rf`, `cp`, `mv`,
//! `chmod`), `ExtUtils::Install::pm_to_blib`, `MY->fixin`, `ExtUtils::Mkbootstrap` and
//! `ExtUtils::Command::MM::cp_nonempty`.
//!
//! Each returns None for anything outside the plain case it knows (an option, a directory
//! where a file was expected, an error of any kind), and the real command then runs, with
//! its own messages and exit status. So each does nothing the real command wouldn't redo
//! the same way.

use super::job::Ctx;
use std::path::{Path, PathBuf};

#[cfg(not(unix))]
pub fn run(_ctx: &Ctx, _argv: &[String]) -> Option<i32> {
    None
}

#[cfg(unix)]
pub fn run(ctx: &Ctx, argv: &[String]) -> Option<i32> {
    unix::run(ctx, argv)
}

/// Whether a module's text makes AutoSplit split it: the header scan of
/// `AutoSplit::autosplit_file` with `$CheckForAutoloader` on, as `pm_to_blib` calls it
pub fn uses_autoloader(text: &[u8]) -> bool {
    let mut in_pod = false;
    for line in text.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"=") && line.get(1).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
            in_pod = true;
        }
        let cut = line.starts_with(b"=cut");
        if cut {
            in_pod = false;
        }
        if in_pod || cut {
            continue;
        }
        let t = trim_start(line);
        if t.starts_with(b"#") {
            continue;
        }
        // ^\s*(use|require)\s+AutoLoader\b
        for kw in [&b"use"[..], b"require"] {
            if let Some(r) = t.strip_prefix(kw) {
                let r2 = trim_start(r);
                if r2.len() < r.len() && r2.strip_prefix(b"AutoLoader").is_some_and(|x| !x.first().is_some_and(is_word)) {
                    return true;
                }
            }
        }
        // \bISA\s*=.*\bAutoLoader\b
        if let Some(i) = find_word(line, b"ISA", 0)
            && trim_start(&line[i + 3..]).starts_with(b"=")
        {
            let eq = i + 3 + (line[i + 3..].len() - trim_start(&line[i + 3..]).len());
            let mut from = eq + 1;
            while let Some(j) = find(&line[from..], b"AutoLoader").map(|j| from + j) {
                let before = j == 0 || !is_word(&line[j - 1]);
                let after = !line.get(j + 10).is_some_and(is_word);
                if before && after {
                    return true;
                }
                from = j + 1;
            }
        }
        if line.starts_with(b"__END__") {
            break;
        }
    }
    false
}

fn is_word(c: &u8) -> bool {
    c.is_ascii_alphanumeric() || *c == b'_'
}

/// perl's `\s` on a line
fn trim_start(s: &[u8]) -> &[u8] {
    let n = s.iter().take_while(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c | 0x0b)).count();
    &s[n..]
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `\bWORD` from `from` on
fn find_word(hay: &[u8], word: &[u8], mut from: usize) -> Option<usize> {
    while let Some(i) = find(&hay[from..], word).map(|i| from + i) {
        if i == 0 || !is_word(&hay[i - 1]) {
            return Some(i);
        }
        from = i + 1;
    }
    None
}

/// The first line of a script as `MY->fixin` rewrites it (ExtUtils::MM_Unix 7.10 and
/// later), for an interpreter named perl. None: the file stays as it is, or this isn't a
/// case decided here
pub fn fixed_shebang(first_line: &[u8], startperl: &str, perlpath: &str, sharpbang: &str) -> Option<Option<Vec<u8>>> {
    // $line =~ s/^\s*\#!\s*// or it's not a script
    let t = trim_start(first_line);
    let Some(t) = t.strip_prefix(b"#!") else { return Some(None) };
    let t = trim_start(t);
    // split ' ', $line, 2
    let cmd_len = t.iter().take_while(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)).count();
    let (origcmd, rest) = t.split_at(cmd_len);
    let arg = trim_start_split(rest);
    let cmd = origcmd.rsplit(|c| *c == b'/').next().unwrap_or(origcmd);
    // $cmd =~ m{^perl(?:\z|[^a-z])}
    let is_perl = cmd.strip_prefix(b"perl").is_some_and(|r| r.first().is_none_or(|c| !c.is_ascii_lowercase()));
    if !is_perl {
        // another interpreter: looked up on PATH, by rules that changed between versions
        return None;
    }
    // $Config{startperl} =~ m,^\#!.*/perl,
    let interpreter = match startperl.strip_prefix("#!") {
        Some(s) if !startperl.contains('\n') && s.contains("/perl") => s,
        _ => perlpath,
    };
    if interpreter.is_empty() || !trim_start(sharpbang.as_bytes()).starts_with(b"#!") {
        return None;
    }
    let mut out = format!("{sharpbang}{interpreter}").into_bytes();
    if let Some(arg) = arg {
        out.push(b' ');
        out.extend_from_slice(arg);
    }
    out.push(b'\n');
    Some(Some(out))
}

/// The second field of perl's `split ' ', $s, 2`, given what follows the first: None when
/// there's none
fn trim_start_split(rest: &[u8]) -> Option<&[u8]> {
    let n = rest.iter().take_while(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)).count();
    (n > 0).then(|| &rest[n..])
}

/// `-e` scripts of the perl commands done here
#[derive(Debug, PartialEq)]
pub enum PerlCall<'a> {
    Command(&'a str),
    /// autodir; the arguments are the from/to pairs
    PmToBlib(&'a str),
    Fixin,
    /// BASEEXT
    Mkbootstrap(&'a str),
    CpNonempty,
}

const PM_FILTER_LINES: [&str; 4] =
    ["$i=0; $n=$#ARGV; $i++ until $i > $n or $ARGV[$i] eq q{--};", "die q{Failed to find -- in }.join(q{|},@ARGV) if $i > $n;", "@parts=splice @ARGV,0,$i+1;", "pop @parts; $filter=join q{ }, map qq{\"$_\"}, @parts;"];

/// A `perl [-I...] -MModule -e SCRIPT [--] ARGS` command line as one of the calls done
/// here, its `-I` directories and its arguments
pub fn perl_call(argv: &[String]) -> Option<(PerlCall<'_>, Vec<&str>, &[String])> {
    let name = Path::new(&argv[0]).file_name()?.to_str()?;
    if !argv[0].starts_with('/') || !name.starts_with("perl") || !Path::new(&argv[0]).is_file() {
        return None;
    }
    let mut i = 1;
    let mut inc = vec![];
    while let Some(d) = argv.get(i).and_then(|a| a.strip_prefix("-I")) {
        if d.is_empty() {
            return None;
        }
        inc.push(d);
        i += 1;
    }
    let module = argv.get(i)?.strip_prefix("-M")?;
    if argv.get(i + 1)? != "-e" {
        return None;
    }
    let mut script = argv.get(i + 2)?.as_str();
    let mut rest = &argv[i + 3..];
    // MakeMaker 7.x's pm_to_blib: four lines that take PM_FILTER's words off @ARGV, up to
    // a second `--`, then the call with `$filter`. Only without a filter: `-- --`
    let mut filter_in_argv = false;
    if module == "ExtUtils::Install" && script == PM_FILTER_LINES[0] {
        for (n, line) in PM_FILTER_LINES.iter().enumerate().skip(1) {
            if rest.get(2 * n - 2)? != "-e" || rest.get(2 * n - 1)? != line {
                return None;
            }
        }
        if rest.get(6)? != "-e" || rest.get(8)? != "--" || rest.get(9)? != "--" {
            return None;
        }
        script = rest[7].as_str();
        rest = &rest[9..];
        filter_in_argv = true;
    }
    let dashes = rest.first().is_some_and(|a| a == "--");
    if dashes {
        rest = &rest[1..];
    }
    // without `--`, perl would take an argument that starts with a dash as its own
    if !dashes && rest.iter().any(|a| a.starts_with('-')) {
        return None;
    }
    let call = match module {
        "ExtUtils::Command" if matches!(script, "mkpath" | "touch" | "rm_f" | "rm_rf" | "cp" | "mv" | "chmod") => PerlCall::Command(script),
        "ExtUtils::Install" => {
            // pm_to_blib({@ARGV}, 'blib/lib/auto', q[FILTER], '755'), the filter also as
            // '...' and the mode left out by older MakeMakers; only without a filter
            let s = script.strip_prefix("pm_to_blib({@ARGV}, '")?.strip_suffix(")")?;
            let (autodir, s) = s.split_once("', ")?;
            let s = if filter_in_argv { s.strip_prefix("$filter")? } else { s.strip_prefix("q[]").or_else(|| s.strip_prefix("''"))? };
            let mode_ok = s.is_empty() || s.strip_prefix(", '").and_then(|m| m.strip_suffix('\'')).is_some_and(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit()));
            if !mode_ok || autodir.contains(['\'', '\\']) {
                return None;
            }
            PerlCall::PmToBlib(autodir)
        }
        "ExtUtils::MY" if script == "MY->fixin(shift)" => PerlCall::Fixin,
        "ExtUtils::Mkbootstrap" => {
            let base = script.strip_prefix("Mkbootstrap('")?.strip_suffix("','');")?;
            if base.is_empty() || !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return None;
            }
            PerlCall::Mkbootstrap(base)
        }
        "ExtUtils::Command::MM" if script == "cp_nonempty" => PerlCall::CpNonempty,
        _ => return None,
    };
    Some((call, inc, rest))
}

/// Whether one of the directories has its own copy of a module, which the command would
/// load in place of perl's
fn shadowed(cwd: &Path, inc: &[&str], module_path: &str) -> bool {
    inc.iter().any(|d| cwd.join(d).join(module_path).exists())
}

/// The mode ExtUtils::Install's pm_to_blib makes directories with, read from the copy of
/// the module that the perl would load (`-I`, PERL5LIB, then its own libraries): 0755,
/// or 0777 where a distribution's perl leaves the mode out (Debian's does). None when the
/// module isn't found, makes them some other way, or is a version caravan make isn't checked
/// with (`INSTALL_CHECKED`): perl then runs the command.
fn pm_to_blib_dir_mode(ctx: &Ctx, perl: &str, inc: &[&str]) -> Option<u32> {
    let cfg = ctx.host.perl_config(Path::new(perl))?;
    let (version, archname) = (cfg.get("version").filter(|v| !v.is_empty())?, cfg.get("archname").filter(|a| !a.is_empty())?);
    // a directory of -I or PERL5LIB comes after its own version and architecture
    // subdirectories, as perl puts them in @INC
    let with_subdirs = |d: &str, dirs: &mut Vec<PathBuf>| {
        let d = ctx.cwd.join(d);
        dirs.extend([d.join(version).join(archname), d.join(version), d.join(archname)]);
        dirs.push(d);
    };
    let mut dirs: Vec<PathBuf> = vec![];
    inc.iter().for_each(|d| with_subdirs(d, &mut dirs));
    // PERL5OPT's -I come next (Caravan's own are there); with any other switch but
    // Caravan's own -M, or with PERLLIB in use, what perl loads is perl's to say
    for word in ctx.env_get("PERL5OPT").unwrap_or_default().split_whitespace() {
        match word.strip_prefix("-I") {
            Some(d) if !d.is_empty() => with_subdirs(d, &mut dirs),
            _ if word.starts_with("-MCaravan::") => {}
            _ => return None,
        }
    }
    match ctx.env_get("PERL5LIB") {
        Some(lib) => lib.split(':').filter(|d| !d.is_empty()).for_each(|d| with_subdirs(d, &mut dirs)),
        None if ctx.env_get("PERLLIB").is_some_and(|l| !l.is_empty()) => return None,
        None => {}
    }
    // then the perl's own @INC as it was read, else its library directories
    match cfg.get("inc").filter(|i| !i.is_empty()) {
        Some(inc) => dirs.extend(inc.lines().filter(|d| !d.is_empty() && *d != ".").map(|d| ctx.cwd.join(d))),
        None => dirs.extend(["sitearchexp", "sitelibexp", "vendorarchexp", "vendorlibexp", "archlibexp", "privlibexp"].iter().filter_map(|k| cfg.get(*k)).filter(|d| !d.is_empty()).map(PathBuf::from)),
    }
    let file = dirs.iter().map(|d| d.join("ExtUtils/Install.pm")).find(|f| f.is_file())?;
    let meta = file.metadata().ok()?;
    let key = (file.clone(), meta.len(), meta.modified().ok());
    // what the file says: the mode, and whether its version is a checked one
    type Seen = std::sync::Mutex<Vec<((PathBuf, u64, Option<std::time::SystemTime>), (Option<u32>, bool))>>;
    static SEEN: Seen = std::sync::Mutex::new(vec![]);
    let seen = SEEN.lock().unwrap().iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let read = || -> Option<(Option<u32>, bool)> {
        // not cached when it can't be read; its POD may not be UTF-8
        let bytes = std::fs::read(&file).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let has = |s: &str| text.contains(s);
        let mode = if has("_mkpath($autodir,0,0755)") && has("_mkpath($dirname,0,0755)") {
            Some(0o755)
        } else if has("_mkpath($autodir,0)") && has("_mkpath($dirname,0)") {
            Some(0o777)
        } else {
            None
        };
        let value = (mode, install_version(&text).is_some_and(|v| super::checked_version(v, super::INSTALL_CHECKED)));
        SEEN.lock().unwrap().push((key, value));
        Some(value)
    };
    let (mode, checked) = match seen {
        Some(v) => v,
        None => read()?,
    };
    mode.filter(|_| checked || ctx.env_get("CARAVAN_MAKE_NO_FALLBACK").is_some())
}

/// `$VERSION` as ExtUtils/Install.pm sets it (`our $VERSION = '2.22';`)
fn install_version(text: &str) -> Option<&str> {
    let line = text.lines().find(|l| l.trim_start().trim_start_matches("our ").starts_with("$VERSION"))?;
    let value = line.split_once('=')?.1.trim_start();
    let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    value[1..].split_once(quote).map(|v| v.0)
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::ffi::CString;
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

    pub fn run(ctx: &Ctx, argv: &[String]) -> Option<i32> {
        let args = &argv[1..];
        let no_options = || args.iter().all(|a| !a.starts_with('-'));
        match argv[0].as_str() {
            "true" if args.is_empty() => Some(0),
            "false" if args.is_empty() => Some(1),
            "touch" if !args.is_empty() && no_options() => all(args, |a| touch(&ctx.cwd.join(a), None)),
            "chmod" if args.len() >= 2 && no_options() => {
                let mode = octal(&args[0])?;
                all(&args[1..], |a| std::fs::set_permissions(ctx.cwd.join(a), std::fs::Permissions::from_mode(mode)).ok())
            }
            "rm" if args.len() >= 2 && matches!(args[0].as_str(), "-f" | "-rf" | "-fr") && args[1..].iter().all(|a| !a.starts_with('-')) => all(&args[1..], |a| remove_file(&ctx.cwd.join(a))),
            "cp" if args.len() == 2 && no_options() => cp(&ctx.cwd.join(&args[0]), &ctx.cwd.join(&args[1]), true).map(|_| 0),
            "mv" if args.len() == 2 && no_options() => mv(&ctx.cwd.join(&args[0]), &ctx.cwd.join(&args[1])).map(|_| 0),
            "mkdir" if args.len() >= 2 && args[0] == "-p" && args[1..].iter().all(|a| !a.starts_with('-')) => all(&args[1..], |a| mkpath(&ctx.cwd.join(a), 0o777).map(|_| ())),
            "echo" if args.first().is_none_or(|a| !a.starts_with('-')) && args.iter().all(|a| !a.contains('\\')) => {
                ctx.say(&format!("{}\n", args.join(" ")));
                Some(0)
            }
            _ => perl(ctx, argv),
        }
    }

    fn all(args: &[String], f: impl Fn(&String) -> Option<()>) -> Option<i32> {
        for a in args {
            f(a)?;
        }
        Some(0)
    }

    fn octal(s: &str) -> Option<u32> {
        (matches!(s.len(), 3 | 4) && s.bytes().all(|b| (b'0'..=b'7').contains(&b))).then(|| u32::from_str_radix(s, 8).ok()).flatten()
    }

    fn cpath(p: &Path) -> Option<CString> {
        CString::new(p.as_os_str().as_bytes()).ok()
    }

    /// Set a file's times: None for now
    fn utimes(p: &Path, times: Option<(i64, i64)>) -> Option<()> {
        let c = cpath(p)?;
        let ts = times.map(|(a, m)| [libc::timespec { tv_sec: a as libc::time_t, tv_nsec: 0 }, libc::timespec { tv_sec: m as libc::time_t, tv_nsec: 0 }]);
        // SAFETY: a NUL-terminated path, and two timespecs or NULL
        let r = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ref().map_or(std::ptr::null(), |t| t.as_ptr()), 0) };
        (r == 0).then_some(())
    }

    /// touch(1) without options, or ExtUtils::Command::touch with `secs` (it sets whole
    /// seconds): make the file if it isn't there, else set its times
    fn touch(p: &Path, secs: Option<i64>) -> Option<()> {
        match p.metadata() {
            Ok(m) if secs.is_none() && m.is_dir() => return utimes(p, None),
            Ok(_) if secs.is_none() => return utimes(p, None),
            _ => {}
        }
        std::fs::OpenOptions::new().append(true).create(true).mode(0o666).open(p).ok()?;
        match secs {
            Some(t) => utimes(p, Some((t, t))),
            // a new file has the time it was made
            None => Some(()),
        }
    }

    /// rm -f / rm -rf of something that isn't a directory
    fn remove_file(p: &Path) -> Option<()> {
        match p.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(()),
            Ok(m) if !m.is_dir() => std::fs::remove_file(p).ok(),
            _ => None,
        }
    }

    /// cp(1) of one regular file (`keep_mode`: a new file gets the source's mode, under
    /// the umask), or File::Copy::copy (a new file is 0666 under the umask)
    fn cp(from: &Path, to: &Path, keep_mode: bool) -> Option<()> {
        let fm = from.metadata().ok().filter(|m| m.is_file())?;
        let to = match to.metadata() {
            Ok(m) if m.is_dir() => to.join(from.file_name()?),
            _ => to.to_path_buf(),
        };
        match to.symlink_metadata() {
            Ok(m) if !m.is_file() => return None,
            Ok(m) if m.dev() == fm.dev() && m.ino() == fm.ino() => return None,
            _ => {}
        }
        let mut src = std::fs::File::open(from).ok()?;
        let mode = if keep_mode { fm.mode() & 0o777 } else { 0o666 };
        let mut dst = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&to).ok()?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match src.read(&mut buf).ok()? {
                0 => break,
                n => dst.write_all(&buf[..n]).ok()?,
            }
        }
        Some(())
    }

    fn mv(from: &Path, to: &Path) -> Option<()> {
        let fm = from.symlink_metadata().ok()?;
        let to = match to.metadata() {
            Ok(m) if m.is_dir() => to.join(from.file_name()?),
            _ => to.to_path_buf(),
        };
        // a directory over a file, or a file over itself, is mv's to refuse or to do
        if fm.is_dir() || to.symlink_metadata().is_ok_and(|m| m.is_dir() || (m.dev() == fm.dev() && m.ino() == fm.ino())) {
            return None;
        }
        std::fs::rename(from, &to).ok()
    }

    /// `mkdir -p` and File::Path::mkpath: whether it made anything
    fn mkpath(p: &Path, mode: u32) -> Option<bool> {
        if p.is_dir() {
            return Some(false);
        }
        std::fs::DirBuilder::new().recursive(true).mode(mode).create(p).ok()?;
        Some(true)
    }

    fn perl(ctx: &Ctx, argv: &[String]) -> Option<i32> {
        let (call, inc, args) = perl_call(argv)?;
        let at = |a: &str| ctx.cwd.join(a);
        // perl's own wildcard expansion (ExtUtils::Command::expand_wildcards)
        if !matches!(call, PerlCall::PmToBlib(_)) && args.iter().any(|a| a.contains(['*', '?'])) {
            return None;
        }
        match call {
            PerlCall::Command(name) => {
                if shadowed(&ctx.cwd, &inc, "ExtUtils/Command.pm") {
                    return None;
                }
                match name {
                    "mkpath" => all(args, |a| mkpath(&at(a), 0o777).map(|_| ())),
                    "touch" => {
                        let t = now_secs();
                        all(args, |a| touch(&at(a), Some(t)))
                    }
                    // `next unless -f $file`
                    "rm_f" => all(args, |a| if at(a).is_file() { std::fs::remove_file(at(a)).ok() } else { Some(()) }),
                    // rmtree of what exists (`-e`), here only of a file
                    "rm_rf" => all(args, |a| if at(a).exists() { remove_file(&at(a)) } else { Some(()) }),
                    "cp" if args.len() == 2 => cp(&at(&args[0]), &at(&args[1]), false).map(|_| 0),
                    "mv" if args.len() == 2 => mv(&at(&args[0]), &at(&args[1])).map(|_| 0),
                    "chmod" if args.len() >= 2 => {
                        let mode = octal(&args[0])?;
                        all(&args[1..], |a| std::fs::set_permissions(at(a), std::fs::Permissions::from_mode(mode)).ok())
                    }
                    _ => None,
                }
            }
            PerlCall::PmToBlib(autodir) => {
                if shadowed(&ctx.cwd, &inc, "AutoSplit.pm") {
                    return None;
                }
                let dir_mode = pm_to_blib_dir_mode(ctx, &argv[0], &inc)?;
                pm_to_blib(ctx, autodir, args, dir_mode)
            }
            PerlCall::Fixin => {
                if !inc.is_empty() || args.len() != 1 || ctx.eumm.is_none_or(|v| v < (7, 10)) || ctx.env_get("PERL_MM_SHEBANG").is_some() {
                    return None;
                }
                fixin(ctx, &argv[0], &at(&args[0]))
            }
            PerlCall::Mkbootstrap(base) => {
                // nothing to do without a BASEEXT_BS file, libraries to load, or an old
                // .bs file to move away; a perl on the dl_dld loader adds -lc
                let cfg = ctx.host.perl_config(Path::new(&argv[0]))?;
                let quiet = !args.is_empty() || !inc.iter().all(|d| !shadowed(&ctx.cwd, &[d], "ExtUtils/Mkbootstrap.pm"));
                if quiet || cfg.get("dlsrc").is_none_or(|d| d.is_empty() || d.starts_with("dl_dld")) {
                    return None;
                }
                if at(&format!("{base}_BS")).exists() || at(&format!("{base}.bs")).metadata().is_ok_and(|m| m.len() > 0) {
                    return None;
                }
                Some(0)
            }
            PerlCall::CpNonempty => {
                if shadowed(&ctx.cwd, &inc, "ExtUtils/Command/MM.pm") || args.len() != 3 {
                    return None;
                }
                // `return 0 unless -s $args[0]`
                if !at(&args[0]).metadata().is_ok_and(|m| m.len() > 0) {
                    return Some(0);
                }
                let mode = octal(&args[2])?;
                cp(&at(&args[0]), &at(&args[1]), false)?;
                let dst = if at(&args[1]).is_dir() { return None } else { at(&args[1]) };
                std::fs::set_permissions(dst, std::fs::Permissions::from_mode(mode)).ok()?;
                Some(0)
            }
        }
    }

    fn now_secs() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
    }

    /// ExtUtils::Install::_mkpath($dir, 0, $mode): make it, or check it can be written to
    fn install_mkpath(p: &Path, mode: u32) -> Option<()> {
        if mkpath(p, mode)? {
            return Some(());
        }
        let c = cpath(p)?;
        // SAFETY: a NUL-terminated path
        (unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0).then_some(())
    }

    /// ExtUtils::Install::pm_to_blib without a filter: copy each `from` to its `to` unless
    /// it's there unchanged, with the source's times (whole seconds) and mode 0444, plus
    /// the execute bits if the source has any. A module that AutoSplit would split leaves
    /// the whole command to perl.
    fn pm_to_blib(ctx: &Ctx, autodir: &str, args: &[String], dir_mode: u32) -> Option<i32> {
        if args.len() % 2 != 0 {
            return None;
        }
        // {@ARGV}: a later pair for the same source replaces the earlier
        let mut pairs: Vec<(&str, &str)> = vec![];
        for p in args.chunks(2) {
            match pairs.iter_mut().find(|(f, _)| *f == p[0]) {
                Some(old) => old.1 = &p[1],
                None => pairs.push((&p[0], &p[1])),
            }
        }
        // `make -s` and PERL_INSTALL_QUIET turn the messages off, by rules that changed
        // between versions
        if ctx.env_get("PERL_INSTALL_QUIET").is_some() || ctx.silent {
            return None;
        }
        let mut sources = vec![];
        for (from, _) in &pairs {
            let p = ctx.cwd.join(from);
            let m = p.metadata().ok().filter(|m| m.is_file())?;
            let text = std::fs::read(&p).ok()?;
            if from.ends_with(".pm") && uses_autoloader(&text) {
                return None;
            }
            sources.push((m, text));
        }
        let mut out = String::new();
        let auto = ctx.cwd.join(autodir);
        install_mkpath(&auto, dir_mode)?;
        let mut made: Vec<PathBuf> = vec![];
        for ((from, to), (fm, text)) in pairs.iter().zip(&sources) {
            let dst = ctx.cwd.join(to);
            let tm = dst.metadata().ok();
            let is_file = tm.as_ref().is_some_and(|m| m.is_file());
            if let Some(tm) = tm.as_ref().filter(|_| is_file)
                && tm.len() == fm.len()
                && (tm.mtime() > fm.mtime() || std::fs::read(&dst).is_ok_and(|t| t == *text))
            {
                out.push_str(&format!("Skip {to} (unchanged)\n"));
                continue;
            }
            if is_file {
                std::fs::remove_file(&dst).ok()?;
            } else {
                if dst.symlink_metadata().is_ok() {
                    return None;
                }
                let dir = match Path::new(to).parent() {
                    Some(d) if !d.as_os_str().is_empty() => ctx.cwd.join(d),
                    _ => ctx.cwd.clone(),
                };
                if !made.contains(&dir) {
                    install_mkpath(&dir, dir_mode)?;
                    made.push(dir);
                }
            }
            let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o666).open(&dst).ok()?;
            f.write_all(text).ok()?;
            drop(f);
            out.push_str(&format!("cp {from} {to}\n"));
            utimes(&dst, Some((fm.atime(), fm.mtime())))?;
            let mode = 0o444 | if fm.mode() & 0o111 != 0 { 0o111 } else { 0 };
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(mode)).ok()?;
        }
        ctx.say(&out);
        Some(0)
    }

    /// `MY->fixin(FILE)`: rewrite a script's `#!` line to this perl
    fn fixin(ctx: &Ctx, perl: &str, file: &Path) -> Option<i32> {
        let cfg = ctx.host.perl_config(Path::new(perl))?;
        if cfg.get("eunicefix").map(String::as_str) != Some(":") {
            return None;
        }
        let text = std::fs::read(file).ok()?;
        let nl = text.iter().position(|b| *b == b'\n');
        let (first, rest) = match nl {
            Some(i) => (&text[..i], &text[i + 1..]),
            None => (&text[..], &[][..]),
        };
        let Some(line) = fixed_shebang(first, cfg.get("startperl")?, cfg.get("perlpath")?, cfg.get("sharpbang")?)? else { return Some(0) };
        let name = file.file_name()?.to_str()?;
        let (new, bak) = (file.with_file_name(format!("{name}.new")), file.with_file_name(format!("{name}.bak")));
        if bak.symlink_metadata().is_ok() || new.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return None;
        }
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o666).open(&new).ok()?;
        f.write_all(&line).ok()?;
        f.write_all(rest).ok()?;
        drop(f);
        // rename FILE to FILE.bak, FILE.new to FILE, then unlink FILE.bak: the same end
        if std::fs::rename(&new, file).is_err() {
            let _ = std::fs::remove_file(&new);
            return None;
        }
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoloader_scan() {
        assert!(uses_autoloader(b"package Foo;\nuse AutoLoader;\n1;\n__END__\nsub x {}\n"));
        assert!(uses_autoloader(b"package Foo;\n  require   AutoLoader ;\n"));
        assert!(uses_autoloader(b"our @ISA = qw(Exporter AutoLoader);\n"));
        assert!(!uses_autoloader(b"package Foo;\n# use AutoLoader;\n=head1 X\n\nuse AutoLoader;\n\n=cut\n\n1;\n"));
        assert!(!uses_autoloader(b"use AutoLoaderX;\nuse Foo::AutoLoader;\n"));
        assert!(!uses_autoloader(b"1;\n__END__\nuse AutoLoader;\n"));
        // as AutoSplit's pattern has it: anywhere after `ISA =` on the line, a comment too
        assert!(uses_autoloader(b"my $ISA = 1; # AutoLoader\n"));
        assert!(!uses_autoloader(b"@VISA = ('AutoLoader');\n# @ISA = ('AutoLoader');\n"));
    }

    #[test]
    fn install_versions() {
        assert_eq!(install_version("package ExtUtils::Install;\nuse vars qw(@ISA $VERSION);\n\n=head1 VERSION\n\n2.06\n\n=cut\n\n$VERSION = '2.06';  # <---- dont forget\n"), Some("2.06"));
        assert_eq!(install_version("=head1 VERSION\n\nour $VERSION = '2.22';  # <-- do not forget\n"), Some("2.22"));
        assert_eq!(install_version("our $VERSION = \"2.23_01\";\n$VERSION = eval $VERSION;\n"), Some("2.23_01"));
        assert_eq!(install_version("our $VERSION = 2.22;\n"), None);
        assert_eq!(install_version("1;\n"), None);
    }

    #[test]
    fn shebangs() {
        let fix = |line: &str| fixed_shebang(line.as_bytes(), "#!/opt/perl/bin/perl", "/opt/perl/bin/perl", "#!");
        assert_eq!(fix("#!/usr/bin/perl"), Some(Some(b"#!/opt/perl/bin/perl\n".to_vec())));
        assert_eq!(fix("#! /usr/bin/perl -w"), Some(Some(b"#!/opt/perl/bin/perl -w\n".to_vec())));
        assert_eq!(fix("#!perl -T  -w "), Some(Some(b"#!/opt/perl/bin/perl -T  -w \n".to_vec())));
        assert_eq!(fix("#!/usr/bin/perl5.36"), Some(Some(b"#!/opt/perl/bin/perl\n".to_vec())));
        assert_eq!(fix("use strict;"), Some(None));
        assert_eq!(fix(""), Some(None));
        // another interpreter is looked up on PATH: perl's to do
        assert_eq!(fix("#!/bin/sh"), None);
        assert_eq!(fix("#!/usr/bin/env perl"), None);
        assert_eq!(fix("#!/usr/bin/perlbrew"), None);
        // a startperl that isn't a plain #! line (`eval 'exec ...'`) gives perlpath
        assert_eq!(fixed_shebang(b"#!perl", "eval 'exec perl -S $0'", "/p/perl", "#!"), Some(Some(b"#!/p/perl\n".to_vec())));
    }

    // a perl is named by an absolute path with `/`
    #[cfg(unix)]
    #[test]
    fn perl_calls() {
        // a file named perl that's there stands in for one
        let dir = std::env::temp_dir().join(format!("caravan-make-perl-call-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("perl"), "").unwrap();
        let perl = dir.join("perl").to_string_lossy().into_owned();
        let perl = perl.as_str();
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let a = v(&[perl, "-MExtUtils::Command", "-e", "mkpath", "--", "blib/lib"]);
        let (call, inc, rest) = perl_call(&a).unwrap();
        assert_eq!((call, inc.len(), rest.len()), (PerlCall::Command("mkpath"), 0, 1));
        let a = v(&[perl, "-Iinc", "-MExtUtils::Install", "-e", "pm_to_blib({@ARGV}, 'blib/lib/auto', q[], '755')", "--", "a", "b"]);
        let (call, inc, rest) = perl_call(&a).unwrap();
        assert_eq!((call, inc, rest.len()), (PerlCall::PmToBlib("blib/lib/auto"), vec!["inc"], 2));
        // MakeMaker 7.76's, without and with a PM_FILTER
        let mut a = v(&[perl, "-MExtUtils::Install"]);
        for line in PM_FILTER_LINES {
            a.extend(v(&["-e", line]));
        }
        a.extend(v(&["-e", "pm_to_blib({@ARGV}, 'blib/lib/auto', $filter, '755')", "--", "--", "lib/A.pm", "blib/lib/A.pm"]));
        let (call, _, rest) = perl_call(&a).unwrap();
        assert_eq!((call, rest), (PerlCall::PmToBlib("blib/lib/auto"), &a[a.len() - 2..]));
        let n = a.len() - 3;
        a.insert(n, "sed".into());
        assert!(perl_call(&a).is_none());
        let old = v(&[perl, "-MExtUtils::Install", "-e", "pm_to_blib({@ARGV}, 'blib/lib/auto', '')", "--", "a", "b"]);
        assert!(perl_call(&old).is_some());
        for no in [
            v(&["perl", "-MExtUtils::Command", "-e", "mkpath", "--", "x"]),
            v(&[perl, "-MExtUtils::Command", "-e", "eqtime", "--", "x", "y"]),
            v(&[perl, "-MExtUtils::Install", "-e", "pm_to_blib({@ARGV}, 'blib/lib/auto', q[$(PERL) filter], '755')", "--", "a", "b"]),
            v(&[perl, "-MExtUtils::Command", "-e", "touch", "-x"]),
            v(&[perl, "-w", "-MExtUtils::Command", "-e", "touch", "--", "x"]),
            v(&[perl, "-MExtUtils::Mkbootstrap", "-e", "Mkbootstrap('Foo','-lz');"]),
        ] {
            assert!(perl_call(&no).is_none(), "{no:?}");
        }
        let b = v(&[perl, "-MExtUtils::Mkbootstrap", "-e", "Mkbootstrap('Foo','');"]);
        assert_eq!(perl_call(&b).unwrap().0, PerlCall::Mkbootstrap("Foo"));
    }
}
