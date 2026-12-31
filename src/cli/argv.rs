//! The command line before clap sees it: arguments that aren't UTF-8, and the options taken
//! out for the commands that parse their own.

use super::no_install_tests;
use crate::errors::exit_with;
use crate::{cooldown, indexes, log, module_name, platform, target};
use std::process::ExitCode;

/// `Foo@./x` and the like are given from the working directory, but the add runs from the
/// project's root.
pub(super) fn absolute_sources(args: Vec<String>) -> Vec<String> {
    let Ok(cwd) = std::env::current_dir() else { return args };
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--phase" {
            out.push(a);
            out.extend(it.next());
            continue;
        }
        if a == "--" {
            out.push(a);
            out.extend(it);
            break;
        }
        let a = target::module_file(&a).into_owned();
        let (named, src) = match a.split_once('@') {
            Some((m, s)) if module_name::is_package(m) => (format!("{m}@"), s),
            _ => (String::new(), a.as_str()),
        };
        let relative = matches!(src, "." | "..") || src.starts_with("./") || src.starts_with("../") || (cfg!(windows) && (src.starts_with(".\\") || src.starts_with("..\\")));
        if relative && !a.starts_with('-') {
            let abs = match src {
                "." => cwd.display().to_string(),
                ".." => cwd.parent().unwrap_or(&cwd).display().to_string(),
                _ => cwd.join(src.strip_prefix("./").unwrap_or(src)).display().to_string(),
            };
            out.push(format!("{named}{abs}"));
        } else {
            out.push(a);
        }
    }
    out
}

/// The diff runs from the project's root. One argument is a git ref, and stays.
pub(super) fn absolute_diff_files(args: Vec<String>) -> Vec<String> {
    let files = args.iter().filter(|a| !a.starts_with('-')).count() == 2;
    let Ok(cwd) = std::env::current_dir() else { return args };
    args.into_iter().map(|a| if files && !a.starts_with('-') && std::path::Path::new(&a).is_relative() { cwd.join(&a).display().to_string() } else { a }).collect()
}

/// `caravan exec -- prog --help` runs prog
pub(super) fn is_help(args: &[String]) -> bool {
    matches!(args.first().map(String::as_str), Some("-h" | "--help"))
}

const RUN_FLAGS: &[&str] = &["-q", "--quiet", "-v", "--verbose", "-vv", "--refresh", "--script", "--auto", "--write", "--dry-run", "--frozen", "--test", "--no-test"];

/// Up to what it runs: `caravan run prog --help` runs prog
pub(super) fn run_is_help(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return true,
            "--with" => {
                it.next();
            }
            s if RUN_FLAGS.contains(&s) => {}
            s if s.starts_with("--with=") => {}
            _ => return false,
        }
    }
    false
}

/// For the commands that take their arguments as they are. Nothing after `--` is looked at.
pub(super) fn take_cpanfile(argv: Vec<String>) -> Result<(Vec<String>, Option<String>), String> {
    let Some(cmd) = argv.get(1).cloned() else { return Ok((argv, None)) };
    let leading = matches!(cmd.as_str(), "exec" | "run");
    if !leading && !matches!(cmd.as_str(), "add" | "remove" | "rm" | "update" | "prune" | "diff" | "test-deps") {
        return Ok((argv, None));
    }
    let mut out: Vec<String> = argv[..2].to_vec();
    let mut named = None;
    let mut it = argv.into_iter().skip(2);
    while let Some(a) = it.next() {
        if a == "--cpanfile" {
            named = Some(it.next().ok_or("--cpanfile needs a file")?);
            continue;
        }
        if let Some(v) = a.strip_prefix("--cpanfile=") {
            named = Some(v.to_string());
            continue;
        }
        // exec: --cpanfile comes first; run: among its own options, before what it runs
        let run_opt = cmd == "run" && (RUN_FLAGS.contains(&a.as_str()) || a == "--with" || a.starts_with("--with="));
        let done = a == "--" || (leading && !run_opt);
        let with = a == "--with" && run_opt;
        out.push(a);
        if with && let Some(v) = it.next() {
            out.push(v);
        }
        if done {
            break;
        }
    }
    out.extend(it);
    Ok((out, named))
}

/// `caravan -q install` as `caravan install -q`. Before a command that takes none they stay,
/// and clap refuses them.
pub(super) fn hoist_verbosity(argv: Vec<String>) -> Vec<String> {
    let is_level = |a: &str| matches!(a, "-q" | "--quiet" | "-v" | "--verbose" | "-vv");
    let n = argv.iter().skip(1).take_while(|a| is_level(a)).count();
    if n == 0 {
        return argv;
    }
    let cmd = &argv[1 + n..];
    let words = match cmd.first().map(String::as_str) {
        Some("install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "test-deps" | "run") => 1,
        Some("lib") if cmd.get(1).is_some_and(|c| c == "install" || c == "look") => 2,
        _ => return argv,
    };
    let mut out = vec![argv[0].clone()];
    out.extend(cmd[..words].iter().cloned());
    out.extend(argv[1..1 + n].iter().cloned());
    out.extend(cmd[words..].iter().cloned());
    out
}

fn takes_cooldown(argv: &[String]) -> bool {
    argv.get(1).is_some_and(|c| matches!(c.as_str(), "install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "list" | "info" | "lib" | "test-deps" | "audit")) && !audit_ack(argv)
}

/// It picks no versions, so clap gets an index or cooldown option and refuses it.
fn audit_ack(argv: &[String]) -> bool {
    argv.get(1).is_some_and(|c| c == "audit") && argv[2..].iter().take_while(|a| *a != "--").any(|a| a == "ack")
}

/// `caravan run` and `caravan tool` install with CARAVAN_COOLDOWN or caravan.toml's, though
/// they don't take `--cooldown`.
pub(super) fn checks_cooldown(argv: &[String]) -> bool {
    let help = argv.iter().skip(1).take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help");
    !help && (takes_cooldown(argv) || argv.get(1).is_some_and(|c| matches!(c.as_str(), "run" | "tool")))
}

pub(super) fn take_cooldown(argv: Vec<String>) -> Result<Vec<String>, String> {
    if !takes_cooldown(&argv) {
        return Ok(argv);
    }
    take_options(argv, |a, next| {
        if a == "--cooldown-exempt" {
            cooldown::add_exempt(&next().ok_or("--cooldown-exempt needs module names (Foo,Bar)")?)?;
        } else if let Some(list) = a.strip_prefix("--cooldown-exempt=") {
            cooldown::add_exempt(list)?;
        } else if a == "--cooldown" {
            cooldown::set(cooldown::parse(&next().ok_or("--cooldown needs a duration (7d, 12h)")?)?);
        } else if let Some(v) = a.strip_prefix("--cooldown=") {
            cooldown::set(cooldown::parse(v)?);
        } else {
            return Ok(false);
        }
        Ok(true)
    })
}

/// `take` gets each argument before `--`, and a function that takes the one after it (its
/// value)
fn take_options(args: Vec<String>, mut take: impl FnMut(&str, &mut dyn FnMut() -> Option<String>) -> Result<bool, String>) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.push(a);
            break;
        }
        if !take(&a, &mut || it.next())? {
            out.push(a);
        }
    }
    out.extend(it);
    Ok(out)
}

/// Not `exec` and `run`, whose arguments are the command's
fn takes_indexes(argv: &[String]) -> bool {
    match argv.get(1).map(String::as_str) {
        Some("audit") => !audit_ack(argv),
        Some("install" | "i" | "add" | "remove" | "rm" | "update" | "prune" | "list" | "info" | "test-deps" | "package" | "diff") => true,
        Some("lib" | "tool") => argv.get(2).is_some_and(|c| matches!(c.as_str(), "install" | "upgrade" | "look" | "info")),
        _ => false,
    }
}

pub(super) fn take_indexes(argv: Vec<String>) -> Result<Vec<String>, String> {
    if !takes_indexes(&argv) {
        return Ok(argv);
    }
    let (mut list, mut default) = (vec![], None);
    let words = if argv.get(1).is_some_and(|c| c == "lib" || c == "tool") || argv.get(1).is_some_and(|c| c == "audit") && argv.get(2).is_some_and(|c| c == "fix") { 2 } else { 1 };
    let argv_cmd = std::iter::once("caravan").chain(argv.iter().skip(1).take(words).map(String::as_str)).collect::<Vec<_>>().join(" ");
    let out = take_options(argv, |a, next| {
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") || n == "-i" => (n.to_string(), Some(v.to_string())),
            // `-iURL`, as clap takes a short option's value
            _ if a.len() > 2 && a.starts_with("-i") => ("-i".to_string(), Some(a[2..].to_string())),
            _ => (a.to_string(), None),
        };
        let mut value = |what: &str| -> Result<String, String> {
            let v = match &inline {
                Some(v) => Some(v.clone()),
                // `-i --frozen`: the next option isn't taken for the index
                None => match next() {
                    // the option's name only: an inline value may hold a login
                    Some(v) if v.starts_with('-') => {
                        let opt = v.split('=').next().unwrap_or(&v);
                        return Err(format!("{what} needs an index URL (or a directory), not the option {opt}; a directory whose name starts with - goes as {what}=DIR"));
                    }
                    v => v,
                },
            };
            v.filter(|v| !v.is_empty()).ok_or(format!("{what} needs an index URL (or a directory)"))
        };
        match name.as_str() {
            "--mirror" | "--mirror-only" => {
                let cmd = argv_cmd.clone();
                return Err(format!("{cmd} {name} is gone: -i URL (--index) asks an index before public CPAN, and --default-index URL replaces public CPAN with it"));
            }
            "-i" | "--index" => list.push(value(&name)?),
            "--default-index" => {
                let v = value("--default-index")?;
                if let Some(first) = default.replace(v.clone()) {
                    return Err(log::redact_uri(&format!("--default-index is given twice ({first}, {v}): one index replaces public CPAN; add the others with --index")));
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    indexes::set_cli(list, default);
    Ok(out)
}

/// `test_too`: refuse `--test` as well (`caravan add --test` names the cpanfile's test section)
pub(super) fn refuse_test(cmd: &str, args: &[String], test_too: bool) -> Result<(), ExitCode> {
    if args.iter().take_while(|a| *a != "--").any(|a| a == "--no-test" || (test_too && a == "--test")) {
        return Err(exit_with(2, no_install_tests(cmd)));
    }
    Ok(())
}

pub(super) fn take_pure_perl(args: Vec<String>) -> (Vec<String>, Option<bool>) {
    let mut on = None;
    let out = take_options(args, |a, _| {
        match a {
            "--pure-perl" => on = Some(true),
            "--no-pure-perl" => on = Some(false),
            _ => return Ok(false),
        }
        Ok(true)
    });
    (out.unwrap_or_default(), on)
}

pub(super) fn wants_help(args: &[String]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help")
}

static ARGS_ESCAPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A byte that isn't part of a UTF-8 sequence is this private-use character plus the byte
const RAW_BYTE_BASE: u32 = 0xF700;

/// Each byte that isn't UTF-8 becomes a private-use character, which `arg_to_os` turns back, so
/// a command caravan starts gets the bytes it was given.
/// A character of that range that's really in an argument goes after `RAW_BYTE_BASE` itself, so
/// it comes back as it was.
pub(super) fn args_from_os(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<String> {
    let args: Vec<std::ffi::OsString> = args.collect();
    if args.iter().all(|a| a.to_str().is_some()) {
        return args.into_iter().filter_map(|a| a.into_string().ok()).collect();
    }
    ARGS_ESCAPED.store(true, std::sync::atomic::Ordering::Relaxed);
    args.iter().map(|a| escape_arg(platform::os_bytes(a))).collect()
}

fn escape_arg(bytes: &[u8]) -> String {
    let mut s = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if (RAW_BYTE_BASE..=RAW_BYTE_BASE + 0xFF).contains(&(c as u32)) {
                s.extend(char::from_u32(RAW_BYTE_BASE));
            }
            s.push(c);
        }
        s.extend(chunk.invalid().iter().filter_map(|&b| char::from_u32(RAW_BYTE_BASE + u32::from(b))));
    }
    s
}

pub(crate) fn arg_to_os(arg: &str) -> std::ffi::OsString {
    if !ARGS_ESCAPED.load(std::sync::atomic::Ordering::Relaxed) {
        return arg.into();
    }
    unescape_arg(arg)
}

fn unescape_arg(arg: &str) -> std::ffi::OsString {
    let mut bytes = Vec::with_capacity(arg.len());
    let mut chars = arg.chars();
    while let Some(c) = chars.next() {
        let (c, literal) = if c as u32 == RAW_BYTE_BASE { (chars.next().unwrap_or(c), true) } else { (c, false) };
        match u8::try_from((c as u32).wrapping_sub(RAW_BYTE_BASE)) {
            Ok(b) if b >= 0x80 && !literal => bytes.push(b),
            _ => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    platform::os_from_bytes(bytes)
}

// Unix only: on Windows an argument that isn't Unicode comes back as U+FFFD
#[cfg(all(test, unix))]
mod arg_bytes_tests {
    #[test]
    fn arguments_round_trip() {
        for bytes in [&b"caf\xe9"[..], "\u{f7e9}".as_bytes(), b"\xe9\xef\x9f\xa9\xff", "\u{f700}\u{f780}x\u{f7ff}".as_bytes(), b"\xef\x9c\x80\x80", b"plain", b""] {
            let escaped = super::escape_arg(bytes);
            assert_eq!(crate::platform::os_bytes(&super::unescape_arg(&escaped)), bytes, "{bytes:?} as {escaped:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::take_cpanfile;

    fn take(args: &[&str]) -> (Vec<String>, Option<String>) {
        take_cpanfile(std::iter::once("caravan").chain(args.iter().copied()).map(String::from).collect()).unwrap()
    }

    #[test]
    fn verbosity_before_the_command() {
        let h = |args: &[&str]| super::hoist_verbosity(std::iter::once("caravan").chain(args.iter().copied()).map(String::from).collect())[1..].join(" ");
        assert_eq!(h(&["-q", "install"]), "install -q");
        assert_eq!(h(&["-v", "-v", "add", "Plack"]), "add -v -v Plack");
        assert_eq!(h(&["-vv", "lib", "install", "-l", "x", "Foo"]), "lib install -vv -l x Foo");
        assert_eq!(h(&["--quiet", "run", "app.pl", "-q"]), "run --quiet app.pl -q");
        assert_eq!(h(&["-q", "exec", "perl"]), "-q exec perl");
        assert_eq!(h(&["-q", "lib", "list"]), "-q lib list");
        assert_eq!(h(&["install", "-q"]), "install -q");
    }

    #[test]
    fn run_help_after_its_options() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(super::run_is_help(&v(&["--help"])));
        assert!(super::run_is_help(&v(&["-q", "--help"])));
        assert!(super::run_is_help(&v(&["--with", "Foo", "-h"])));
        assert!(!super::run_is_help(&v(&["prog", "--help"])));
        assert!(!super::run_is_help(&v(&["--", "--help"])));
    }

    #[test]
    fn test_options_refused() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(super::refuse_test("update", &v(&["--no-test", "Plack"]), true).is_err());
        assert!(super::refuse_test("update", &v(&["Plack", "--test"]), true).is_err());
        assert!(super::refuse_test("update", &v(&["Plack"]), true).is_ok());
        assert!(super::refuse_test("add", &v(&["--test", "Test::Fatal"]), false).is_ok());
        assert!(super::refuse_test("add", &v(&["--test", "--no-test", "Test::Fatal"]), false).is_err());
        assert!(super::refuse_test("remove", &v(&["--", "--no-test"]), true).is_ok());
        assert_eq!(take(&["run", "--no-test", "--cpanfile", "c.dev", "x.pl"]).1, Some("c.dev".into()));
    }

    #[test]
    fn pure_perl_options_taken_out() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::take_pure_perl(v(&["--pure-perl", "Plack"])), (v(&["Plack"]), Some(true)));
        assert_eq!(super::take_pure_perl(v(&["--pure-perl", "--no-pure-perl"])), (v(&[]), Some(false)));
        assert_eq!(super::take_pure_perl(v(&["Plack"])), (v(&["Plack"]), None));
        assert_eq!(super::take_pure_perl(v(&["--", "--pure-perl"])), (v(&["--", "--pure-perl"]), None));
    }

    #[test]
    fn cpanfile_taken_out() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(take(&["add", "Foo", "--cpanfile", "c.dev"]), (v(&["caravan", "add", "Foo"]), Some("c.dev".into())));
        assert_eq!(take(&["update", "--cpanfile=c.dev"]), (v(&["caravan", "update"]), Some("c.dev".into())));
        assert_eq!(take(&["diff", "--", "--cpanfile", "x"]), (v(&["caravan", "diff", "--", "--cpanfile", "x"]), None));
        assert_eq!(take(&["exec", "--cpanfile", "c.dev", "perl", "--cpanfile", "x"]), (v(&["caravan", "exec", "perl", "--cpanfile", "x"]), Some("c.dev".into())));
        assert_eq!(take(&["exec", "prove", "--cpanfile", "x"]).1, None);
        assert_eq!(take(&["run", "--with", "Foo", "--cpanfile", "c.dev", "x.pl"]), (v(&["caravan", "run", "--with", "Foo", "x.pl"]), Some("c.dev".into())));
        assert_eq!(take(&["run", "-e", "1", "--cpanfile", "x"]).1, None);
        assert_eq!(take(&["install", "--cpanfile", "c.dev"]).1, None);
        assert!(take_cpanfile(vec!["caravan".into(), "add".into(), "--cpanfile".into()]).is_err());
    }
}
