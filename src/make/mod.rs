//! `caravan make`: a make for the Makefiles ExtUtils::MakeMaker writes, run inside Caravan.
//!
//! It reads the Makefile as GNU make does (`read`, `expand`), decides what to remake by the
//! same rules (`remake`), and runs each recipe line as make would (`job`), except that the
//! lines whose effect is known exactly are done in this process (`builtin`). A Makefile
//! with a construct it doesn't know is refused before anything runs, and goes to the system
//! make.
//!
//! Nothing here uses the process's working directory or environment: a make runs in the
//! directory and with the environment its `Request` gives, so many can run at once in
//! Caravan's threads.

// the recipes' commands are done in process only on Unix (`builtin`): elsewhere their
// code is here and unused
#![cfg_attr(not(unix), allow(dead_code, unused_mut))]

mod builtin;
mod expand;
mod job;
mod read;
mod remake;

use expand::{Origin, Vars};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Why a make stopped before its goals were made
#[derive(Debug)]
pub enum Stop {
    /// something this make doesn't do: the system make should
    Refuse(String),
    /// an error make itself stops with
    Fatal(String),
}

/// Where a make's output goes and how its commands are started
/// The values of a perl's `%Config` that MakeMaker's commands go by
pub type PerlConfig = Arc<HashMap<String, String>>;

pub trait Host: Send + Sync {
    /// make's own lines: the commands it echoes (stdout) and its messages (stderr)
    fn write(&self, err: bool, bytes: &[u8]);
    /// Start `cmd`, whose program, arguments, directory and environment are set, and wait
    /// for it: its exit status, 128 + the signal if one ended it
    fn wait(&self, cmd: &mut std::process::Command) -> std::io::Result<i32>;
    /// The build was stopped (a timeout, a signal): no more commands
    fn cancelled(&self) -> bool {
        false
    }
    /// A program to start each command through (`taskpolicy -c utility`), and its arguments
    fn prefix(&self) -> Option<&'static [&'static str]> {
        None
    }
    /// `%Config` values of a perl (startperl, perlpath, sharpbang, eunicefix, dlsrc, and the
    /// library directories of its `@INC`)
    fn perl_config(&self, perl: &Path) -> Option<PerlConfig>;
}

/// The `%Config` values the builtins ask for, read by running the perl
pub fn read_perl_config(perl: &Path) -> Option<HashMap<String, String>> {
    const KEYS: &[&str] = &["startperl", "perlpath", "sharpbang", "eunicefix", "dlsrc", "sitearchexp", "sitelibexp", "vendorarchexp", "vendorlibexp", "archlibexp", "privlibexp", "version", "archname"];
    let out = std::process::Command::new(perl)
        .args(["-MConfig", "-e", "print map { (defined $Config{$_} ? $Config{$_} : '') . qq{\\0} } @ARGV; print join(qq{\\n}, grep !ref, @INC), qq{\\0}"])
        .args(KEYS)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8(out.stdout).ok()?;
    let values: Vec<&str> = text.split('\0').collect();
    // after the keys, @INC as the perl has it ("inc", one directory a line)
    (values.len() > KEYS.len() + 1).then(|| KEYS.iter().copied().chain(["inc"]).zip(values).map(|(k, v)| (k.to_string(), v.to_string())).collect())
}

/// Job slots shared by a make and the makes it starts in its own process, as GNU make's
/// jobserver shares them: each make runs one job on the slot it was started with, and
/// more on the slots it takes from here
/// Called with a slot taken for whoever waited
type Granted = Box<dyn FnOnce() + Send>;

pub struct Slots {
    state: Mutex<(usize, VecDeque<Granted>)>,
}

impl Slots {
    pub fn new(free: usize) -> Slots {
        Slots { state: Mutex::new((free, VecDeque::new())) }
    }

    /// A free slot, unless a make is already waiting for one
    fn try_take(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.0 > 0 && s.1.is_empty() {
            s.0 -= 1;
            true
        } else {
            false
        }
    }

    /// Ask for the next slot that's given back: `granted` is called with the slot taken,
    /// in the order the makes asked, so a make deep in a subdirectory doesn't keep the
    /// slots it frees from the one above it
    fn wait(&self, granted: Granted) {
        let mut s = self.state.lock().unwrap();
        if s.0 > 0 && s.1.is_empty() {
            s.0 -= 1;
            drop(s);
            granted();
        } else {
            s.1.push_back(granted);
        }
    }

    fn give(&self) {
        let next = {
            let mut s = self.state.lock().unwrap();
            match s.1.pop_front() {
                Some(next) => Some(next),
                None => {
                    s.0 += 1;
                    None
                }
            }
        };
        if let Some(granted) = next {
            granted();
        }
    }
}

#[derive(Clone)]
pub struct Request {
    pub cwd: PathBuf,
    /// make's arguments: options, `NAME=value`, goals
    pub args: Vec<String>,
    /// the whole environment make runs in
    pub env: Vec<(OsString, OsString)>,
    pub host: Arc<dyn Host>,
    /// the slots of the make that runs this one in its own process
    pub slots: Option<Arc<Slots>>,
}

#[derive(Debug)]
pub enum Outcome {
    /// make's exit status: 0, or 2 when a goal couldn't be made
    Done(i32),
    /// the system make should run this Makefile. `started`: some of its commands ran here
    /// already, which make then finds done
    Refused { why: String, started: bool },
}

#[derive(Default, Debug, PartialEq)]
pub struct Options {
    pub makefile: Option<String>,
    pub dirs: Vec<String>,
    /// None: one job at a time
    pub jobs: Option<usize>,
    pub dry_run: bool,
    pub silent: bool,
    pub ignore_errors: bool,
    pub print_dir: Option<bool>,
    pub no_builtin_rules: bool,
    pub overrides: Vec<(String, String)>,
    pub goals: Vec<String>,
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

impl Options {
    /// make's command line. An option this make doesn't have is refused
    pub fn parse(args: &[String]) -> Result<Options, Stop> {
        let mut o = Options::default();
        let mut it = args.iter();
        let mut only_goals = false;
        while let Some(a) = it.next() {
            if !only_goals && a.starts_with('-') && a.len() > 1 {
                // make reads every Makefile a -f names, one after the other
                let second = |o: &Options| if o.makefile.is_some() { Err(Stop::Refuse("more than one -f".into())) } else { Ok(()) };
                let mut value = |inline: &str, name: &str| -> Result<String, Stop> {
                    if !inline.is_empty() {
                        return Ok(inline.to_string());
                    }
                    it.next().cloned().ok_or_else(|| Stop::Fatal(format!("option requires an argument -- {name}")))
                };
                if let Some(long) = a.strip_prefix("--") {
                    let (name, val) = long.split_once('=').map_or((long, None), |(n, v)| (n, Some(v)));
                    match (name, val) {
                        ("", None) => only_goals = true,
                        ("file" | "makefile", v) => {
                            second(&o)?;
                            o.makefile = Some(value(v.unwrap_or(""), "f")?);
                        }
                        ("directory", v) => o.dirs.push(value(v.unwrap_or(""), "C")?),
                        ("jobs", Some(v)) => o.jobs = Some(v.parse().ok().filter(|n| *n > 0).ok_or_else(|| Stop::Fatal("the '-j' option requires a positive integer argument".into()))?),
                        ("just-print" | "dry-run" | "recon", None) => o.dry_run = true,
                        ("silent" | "quiet", None) => o.silent = true,
                        ("ignore-errors", None) => o.ignore_errors = true,
                        ("print-directory", None) => o.print_dir = Some(true),
                        ("no-print-directory", None) => o.print_dir = Some(false),
                        ("no-builtin-rules", None) => o.no_builtin_rules = true,
                        _ => return Err(Stop::Refuse(format!("the option {a}"))),
                    }
                    continue;
                }
                let flags = &a[1..];
                for (i, c) in flags.char_indices() {
                    let rest = &flags[i + c.len_utf8()..];
                    match c {
                        'f' => {
                            second(&o)?;
                            o.makefile = Some(value(rest, "f")?);
                            break;
                        }
                        'C' => {
                            o.dirs.push(value(rest, "C")?);
                            break;
                        }
                        'j' => {
                            // -jN, or `-j N`; a bare -j is as many jobs as there are, which
                            // this make doesn't do
                            let n = if !rest.is_empty() {
                                rest.to_string()
                            } else {
                                match it.clone().next() {
                                    Some(n) if n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() => it.next().cloned().unwrap(),
                                    _ => return Err(Stop::Refuse("-j without a number".into())),
                                }
                            };
                            o.jobs = Some(n.parse().ok().filter(|n| *n > 0).ok_or_else(|| Stop::Fatal("the '-j' option requires a positive integer argument".into()))?);
                            break;
                        }
                        'n' => o.dry_run = true,
                        's' => o.silent = true,
                        'i' => o.ignore_errors = true,
                        'w' => o.print_dir = Some(true),
                        'r' => o.no_builtin_rules = true,
                        _ => return Err(Stop::Refuse(format!("the option -{c}"))),
                    }
                }
                continue;
            }
            match a.split_once('=') {
                Some((name, value)) if is_name(name.trim_end_matches([':', '+', '?'])) && !name.ends_with(['+', '?']) => {
                    // as in a Makefile, the space before the value isn't part of it
                    if (name.ends_with(':') && value.contains('$')) || read::makes_own_variable(name.trim_end_matches(':')) {
                        return Err(Stop::Refuse(format!("the argument {a}")));
                    }
                    o.overrides.push((name.trim_end_matches(':').to_string(), value.trim_start_matches([' ', '\t']).to_string()));
                }
                Some(_) => return Err(Stop::Refuse(format!("the argument {a}"))),
                None => o.goals.push(a.strip_prefix("./").filter(|g| !g.is_empty()).unwrap_or(a).to_string()),
            }
        }
        Ok(o)
    }

    /// The options a parent make passed down in MAKEFLAGS: its single letters, then after
    /// `--` its command-line variables, each with `\` before a space or a backslash
    fn from_makeflags(flags: &str) -> Result<Options, Stop> {
        let flags = flags.trim();
        if flags.is_empty() {
            return Ok(Options::default());
        }
        let (letters, vars) = match flags.split_once("-- ") {
            Some((l, v)) => (l.trim(), v),
            None if flags == "--" => ("", ""),
            // GNU make 3.81 with no options: only the variables
            None if flags.split(' ').next().is_some_and(|w| w.contains('=')) => ("", flags),
            None => (flags, ""),
        };
        let mut args: Vec<String> = vec![];
        for w in letters.split_whitespace() {
            if w.starts_with("--jobserver") || w == "-j" {
                // the parent's job pipe, which this make isn't on: one job at a time
                continue;
            }
            args.push(if w.starts_with('-') { w.to_string() } else { format!("-{w}") });
        }
        let mut o = Options::parse(&args)?;
        o.jobs = None;
        let mut cur = String::new();
        let mut chars = vars.chars();
        let mut words = vec![];
        while let Some(c) = chars.next() {
            match c {
                '\\' => cur.extend(chars.next()),
                ' ' => {
                    if !cur.is_empty() {
                        words.push(std::mem::take(&mut cur));
                    }
                }
                c => cur.push(c),
            }
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        for w in words {
            if let Some((n, v)) = w.split_once('=') {
                o.overrides.push((n.to_string(), v.trim_start_matches([' ', '\t']).to_string()));
            }
        }
        Ok(o)
    }

    fn makeflags(&self) -> String {
        let mut s = String::new();
        for (on, c) in [(self.ignore_errors, 'i'), (self.dry_run, 'n'), (self.silent, 's')] {
            if on {
                s.push(c);
            }
        }
        if !self.overrides.is_empty() {
            s.push_str(" --");
            for (n, v) in &self.overrides {
                s.push_str(&format!(" {n}={}", v.replace('\\', "\\\\").replace(' ', "\\ ")));
            }
        }
        s
    }
}

/// The message of an I/O error as the C library words it
pub fn os_error(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// GNU make's own variables that this make doesn't define: a Makefile that uses one isn't
/// MakeMaker's, and gets the system make
pub(crate) fn gnu_only_variable(name: &str) -> bool {
    ["COMPILE.", "LINK.", "PREPROCESS.", "LINT.", "YACC.", "LEX."].iter().any(|p| name.starts_with(p))
        || matches!(name, "OUTPUT_OPTION" | "CHECKOUT,v" | ".LIBPATTERNS" | ".FEATURES" | ".INCLUDE_DIRS" | "MAKEFILEPATH" | "MAKE_VERSION" | ".VARIABLES" | "GNUMAKE" | ".DEFAULT_GOAL" | "MAKE_RESTARTS" | "MAKE_TERMOUT" | "MAKE_TERMERR" | "MAKE_HOST" | ".RECIPEPREFIX" | ".SHELLFLAGS" | "VPATH" | "GPATH" | "MAKEFILES")
}

const DEFAULTS: &[(&str, &str)] = &[
    ("AR", "ar"),
    ("ARFLAGS", "rv"),
    ("AS", "as"),
    ("CC", "cc"),
    ("CXX", "c++"),
    ("CPP", "$(CC) -E"),
    ("FC", "f77"),
    ("F77", "$(FC)"),
    ("F77FLAGS", "$(FFLAGS)"),
    ("PC", "pc"),
    ("CO", "co"),
    ("GET", "get"),
    ("LD", "ld"),
    ("LEX", "lex"),
    ("LINT", "lint"),
    ("M2C", "m2c"),
    ("YACC", "yacc"),
    ("MAKEINFO", "makeinfo"),
    ("TEX", "tex"),
    ("TEXI2DVI", "texi2dvi"),
    ("WEAVE", "weave"),
    ("CWEAVE", "cweave"),
    ("TANGLE", "tangle"),
    ("CTANGLE", "ctangle"),
    ("RM", "rm -f"),
    ("SHELL", "/bin/sh"),
];

/// How `$(MAKE)` reaches this make again from a shell
fn make_value() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("{} make", crate::runner::shell_quote(exe.to_str()?)))
}

fn env_get(env: &[(OsString, OsString)], key: &str) -> Option<String> {
    env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.to_string_lossy().into_owned())
}

/// The versions of ExtUtils::MakeMaker and ExtUtils::Install that caravan make was compared
/// with the system make on (tests/make-diff), oldest and newest. A Makefile from another
/// MakeMaker goes to the system make, and perl runs pm_to_blib for another
/// ExtUtils::Install: a new release may do something differently that nothing here would
/// notice. Raise the newest ones after comparing a new release.
const MAKEMAKER_CHECKED: (&str, &str) = ("7.10", "7.78");
pub(crate) const INSTALL_CHECKED: (&str, &str) = ("2.04", "2.22");

/// Whether a module's version is a release within the range (a development release, with
/// its `_`, never is)
pub(crate) fn checked_version(version: &str, (oldest, newest): (&str, &str)) -> bool {
    let number = |s: &str| s.parse::<f64>().ok().filter(|_| s.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    match (number(version), number(oldest), number(newest)) {
        (Some(v), Some(lo), Some(hi)) => lo <= v && v <= hi,
        _ => false,
    }
}

/// The version in a MakeMaker Makefile's header, as it's written there (`7.76`, `6.63_02`)
fn eumm_version_text(cwd: &Path, makefile: &str) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(cwd.join(makefile)).ok()?.read(&mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let rest = text.split_once("generated automatically by MakeMaker version")?.1;
    Some(rest.trim_start_matches(['\r', '\n', '#', ' ']).split_whitespace().next()?.to_string())
}

/// That version as (major, minor)
fn eumm_version(cwd: &Path, makefile: &str) -> Option<(u32, u32)> {
    let v = eumm_version_text(cwd, makefile)?;
    let (major, minor) = v.split_once('.')?;
    let digits: String = minor.chars().take_while(char::is_ascii_digit).take(2).collect();
    Some((major.parse().ok()?, digits.parse().ok()?))
}

pub fn run(req: Request) -> Outcome {
    let host = req.host.clone();
    let level: u32 = env_get(&req.env, "MAKELEVEL").and_then(|l| l.parse().ok()).unwrap_or(0);
    let prog = if level > 0 { format!("caravan make[{level}]") } else { "caravan make".to_string() };
    let mut started = false;
    let mut result = Ok(0);
    // again when a Makefile was remade; a Makefile that's remade every time is an error
    // make doesn't catch either
    for _ in 0..10 {
        let mut restart = false;
        result = run_inner(req.clone(), level, &mut started, &mut restart);
        if !restart {
            break;
        }
    }
    match result {
        Ok(status) => Outcome::Done(status),
        Err(Stop::Refuse(why)) => Outcome::Refused { why, started },
        Err(Stop::Fatal(msg)) => {
            let line = if msg.contains("***") { msg.lines().map(|l| format!("{prog}: {l}\n")).collect() } else { format!("{prog}: *** {msg}.  Stop.\n") };
            host.write(true, line.as_bytes());
            Outcome::Done(2)
        }
    }
}

fn run_inner(req: Request, level: u32, started: &mut bool, restart: &mut bool) -> Result<i32, Stop> {
    let mut opts = Options::parse(&req.args)?;
    if let Some(flags) = env_get(&req.env, "MAKEFLAGS") {
        let inherited = Options::from_makeflags(&flags)?;
        opts.dry_run |= inherited.dry_run;
        opts.silent |= inherited.silent;
        opts.ignore_errors |= inherited.ignore_errors;
        let mut overrides = inherited.overrides;
        overrides.retain(|(n, _)| !opts.overrides.iter().any(|(m, _)| m == n));
        overrides.append(&mut opts.overrides);
        opts.overrides = overrides;
    }
    if opts.makefile.as_deref() == Some("-") {
        return Err(Stop::Refuse("a Makefile on standard input".into()));
    }
    let mut cwd = req.cwd.clone();
    for d in &opts.dirs {
        cwd = cwd.join(d);
    }
    if let Some(v) = ["MAKEFILES", "GNUMAKEFLAGS", "MAKEFILE_LIST"].iter().find(|k| env_get(&req.env, k).is_some_and(|v| !v.is_empty())) {
        return Err(Stop::Refuse(format!("the environment variable {v}")));
    }
    let makefile = match &opts.makefile {
        Some(f) => f.clone(),
        None => {
            // by the names as the directory has them: `makefile` isn't `Makefile` on a
            // file system that ignores case
            let names: Vec<OsString> = std::fs::read_dir(&cwd).map(|rd| rd.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
            ["GNUmakefile", "makefile", "Makefile"].iter().find(|f| names.iter().any(|n| n == *f) && cwd.join(f).is_file()).map(|f| f.to_string()).ok_or_else(|| Stop::Fatal("No targets specified and no makefile found".into()))?
        }
    };

    // a Makefile with no MakeMaker header is somebody's own (a subdirectory's, often)
    if let Some(v) = eumm_version_text(&cwd, &makefile).filter(|v| !checked_version(v, MAKEMAKER_CHECKED) && env_get(&req.env, "CARAVAN_MAKE_NO_FALLBACK").is_none()) {
        return Err(Stop::Refuse(format!("ExtUtils::MakeMaker {v} wrote it, and caravan make is checked with {} to {}", MAKEMAKER_CHECKED.0, MAKEMAKER_CHECKED.1)));
    }

    let mut vars = Vars::new(cwd.clone());
    for (k, v) in DEFAULTS {
        vars.set(k, v.to_string(), true, Origin::Default);
    }
    for (k, v) in &req.env {
        let (Some(k), Some(v)) = (k.to_str(), v.to_str()) else { continue };
        // SHELL is never the environment's; the MAKE* ones are make's own
        if matches!(k, "SHELL" | "MAKEFLAGS" | "MAKELEVEL" | "MFLAGS" | "MAKEOVERRIDES") || k.is_empty() || k.contains(['$', '(', ')', ' ', '=', ':', '#']) {
            continue;
        }
        vars.set(k, v.to_string(), false, Origin::Env);
        vars.map.get_mut(k).unwrap().export = Some(true);
    }
    for (k, v) in &opts.overrides {
        vars.set(k, v.clone(), true, Origin::CmdLine);
        vars.map.get_mut(k.as_str()).unwrap().export = Some(true);
    }
    let make_value = make_value().ok_or_else(|| Stop::Refuse("caravan's own path isn't known".into()))?;
    let flags = opts.makeflags();
    // set as the command line would, so the Makefile's `MAKE = make` doesn't replace it
    vars.set("MAKE", make_value.clone(), false, Origin::Override);
    vars.set("MAKE_COMMAND", make_value.clone(), false, Origin::Default);
    vars.set("CURDIR", cwd.to_string_lossy().into_owned(), false, Origin::File);
    vars.set("MAKEFLAGS", flags.clone(), false, Origin::File);
    vars.set("MFLAGS", if flags.is_empty() || flags.starts_with(' ') { String::new() } else { format!("-{}", flags.split(' ').next().unwrap_or("")) }, false, Origin::File);
    vars.set("MAKEOVERRIDES", flags.split_once("-- ").map(|x| x.1.to_string()).unwrap_or_default(), false, Origin::File);
    vars.set("MAKELEVEL", level.to_string(), false, Origin::File);
    vars.set("MAKECMDGOALS", opts.goals.join(" "), false, Origin::File);

    let mut db = read::Db::new();
    read::read(&mut db, &mut vars, &cwd, &makefile)?;
    db.finish();
    read::precheck(&db, &vars)?;
    for w in &db.warnings {
        req.host.write(true, format!("{w}\n").as_bytes());
    }

    // the environment of the commands: make's own, with the variables it exports
    let mut env = req.env.clone();
    fn put(env: &mut Vec<(OsString, OsString)>, k: &str, v: String) {
        env.retain(|(name, _)| name != k);
        env.push((k.into(), v.into()));
    }
    put(&mut env, "MAKEFLAGS", vars.value("MAKEFLAGS", None)?);
    put(&mut env, "MFLAGS", vars.value("MFLAGS", None)?);
    put(&mut env, "MAKELEVEL", (level + 1).to_string());
    let shell_name = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !n.as_bytes()[0].is_ascii_digit();
    let mut names: Vec<&String> = vars.map.keys().collect();
    names.sort();
    for name in names {
        let v = &vars.map[name];
        if matches!(name.as_str(), "SHELL" | "MAKEFLAGS" | "MFLAGS" | "MAKELEVEL" | "MAKE" | "MAKE_COMMAND") && v.export != Some(true) || !shell_name(name) {
            continue;
        }
        if matches!(name.as_str(), "MAKEFLAGS" | "MFLAGS" | "MAKELEVEL") {
            continue;
        }
        let export = match v.export {
            Some(e) => e,
            None => v.origin == Origin::CmdLine || (db.export_all && v.origin != Origin::Default),
        };
        if export {
            // unchanged from the environment: nothing to do
            if v.origin == Origin::Env {
                continue;
            }
            put(&mut env, name, vars.value(name, None)?);
        } else if v.export == Some(false) {
            env.retain(|(k, _)| k.to_str() != Some(name.as_str()));
        }
    }
    let shell = vars.value("SHELL", None)?;
    // run by a parallel make in this process: as many jobs as its slots allow
    let jobs = if db.not_parallel {
        1
    } else if let Some(n) = opts.jobs.filter(|_| req.slots.is_some()) {
        // its own -j, as `$(MAKE) -j1` for a library that doesn't build in parallel
        n
    } else if req.slots.is_some() {
        usize::MAX
    } else {
        opts.jobs.unwrap_or(1)
    };
    let slots = req.slots.clone().filter(|_| opts.jobs.is_none()).unwrap_or_else(|| Arc::new(Slots::new(jobs.saturating_sub(1))));
    let ctx = Arc::new(job::Ctx {
        path: env_get(&env, "PATH").unwrap_or_default(),
        cwd: cwd.clone(),
        env,
        shell: if shell.is_empty() { "/bin/sh".into() } else { shell },
        host: req.host.clone(),
        dry_run: opts.dry_run,
        remaking: std::sync::atomic::AtomicBool::new(false),
        silent: opts.silent || db.silent_all,
        ignore_errors: opts.ignore_errors || db.ignore_all,
        make_value,
        eumm: eumm_version(&cwd, &makefile),
        level,
        delete_on_error: db.delete_on_error,
        slots,
        jobs,
        which: Mutex::new(HashMap::new()),
        list_started: std::env::var_os("CARAVAN_MAKE_STATS").is_some_and(|v| v == "2"),
        stats: Default::default(),
    });
    let print_dir = opts.print_dir.unwrap_or(level > 0 || !opts.dirs.is_empty()) && !opts.silent;
    if print_dir {
        ctx.say(&format!("{}: Entering directory '{}'\n", ctx.prog(), cwd.display()));
    }
    let mut make = remake::Make::new(db, vars, ctx.clone(), opts.no_builtin_rules);
    let result = make.run(&opts.goals);
    *started |= make.commands_started > 0;
    *restart = make.restart;
    if std::env::var_os("CARAVAN_MAKE_STATS").is_some() {
        let n = |i: usize| ctx.stats[i].load(std::sync::atomic::Ordering::Relaxed);
        ctx.complain(&format!("{}: {} commands in process, {} without a shell, {} through the shell\n", ctx.prog(), n(0), n(1), n(2)));
    }
    if print_dir {
        ctx.say(&format!("{}: Leaving directory '{}'\n", ctx.prog(), cwd.display()));
    }
    result
}

/// The host of `caravan make` run as a command: output to its own stdout and stderr,
/// commands in its own process group, reading its stdin
pub struct Terminal {
    perls: Mutex<HashMap<PathBuf, Option<PerlConfig>>>,
}

impl Terminal {
    pub fn new() -> Terminal {
        Terminal { perls: Mutex::new(HashMap::new()) }
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self::new()
    }
}

impl Host for Terminal {
    fn write(&self, err: bool, bytes: &[u8]) {
        use std::io::Write;
        if err {
            let _ = std::io::stderr().write_all(bytes);
        } else {
            let mut o = std::io::stdout();
            let _ = o.write_all(bytes);
            let _ = o.flush();
        }
    }

    fn wait(&self, cmd: &mut std::process::Command) -> std::io::Result<i32> {
        Ok(exit_code(cmd.status()?))
    }

    fn perl_config(&self, perl: &Path) -> Option<PerlConfig> {
        self.perls.lock().unwrap().entry(perl.to_path_buf()).or_insert_with(|| read_perl_config(perl).map(Arc::new)).clone()
    }
}

pub fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + sig;
    }
    status.code().unwrap_or(1)
}

/// The system make to run when this make refuses a Makefile: the one Caravan names, or
/// `make` on PATH; None when there's none, or it's this program again
pub fn system_make() -> Option<PathBuf> {
    let name = std::env::var("CARAVAN_SYSTEM_MAKE").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "make".into());
    let found = crate::perl::which(&name)?;
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    (found.canonicalize().ok() != me).then_some(found)
}

/// `caravan make ARGS`: its exit status
pub fn main(args: Vec<String>) -> i32 {
    let Ok(cwd) = std::env::current_dir() else {
        eprintln!("caravan make: the current directory isn't there");
        return 2;
    };
    let no_fallback = std::env::var_os("CARAVAN_MAKE_NO_FALLBACK").is_some();
    let req = Request { cwd, args: args.clone(), env: std::env::vars_os().collect(), host: Arc::new(Terminal::new()), slots: None };
    match run(req) {
        Outcome::Done(status) => status,
        Outcome::Refused { why, .. } => {
            let make = if no_fallback { None } else { system_make() };
            let Some(make) = make else {
                eprintln!("caravan make: this Makefile needs a full make, and there's none to run it: {why}");
                return 2;
            };
            if std::env::var_os("CARAVAN_MAKE_STATS").is_some() {
                eprintln!("caravan make: running {} ({why})", make.display());
            }
            let mut cmd = std::process::Command::new(make);
            cmd.args(args);
            let e = crate::platform::exec(&mut cmd);
            eprintln!("caravan make: {e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(args: &[&str]) -> Result<Options, Stop> {
        Options::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn command_line() {
        let o = opts(&["-j4", "-f", "Makefile", "MKPATH=mkdir -p", "all", "-sn", "install", "--", "-x"]).unwrap();
        assert_eq!(o.jobs, Some(4));
        assert_eq!(o.makefile.as_deref(), Some("Makefile"));
        assert_eq!(o.overrides, [("MKPATH".to_string(), "mkdir -p".to_string())]);
        assert_eq!(o.goals, ["all", "install", "-x"]);
        assert!(o.dry_run && o.silent);
        assert_eq!(opts(&["-j", "8", "-C", "sub"]).unwrap().jobs, Some(8));
        for refused in [&["-k"][..], &["-B"], &["-j"], &["--trace"], &["-e"], &["-t"], &["-q"], &["-o", "x"]] {
            assert!(matches!(opts(refused), Err(Stop::Refuse(_))), "{refused:?}");
        }
    }

    #[test]
    fn refused_arguments() {
        for refused in [&["-f", "a", "-f", "b"][..], &["-fa", "--file=b"], &["--makefile", "a", "-sfb"], &["MAKEFILES=a b"], &["MAKEFLAGS=-k"], &["VPATH:=src"]] {
            assert!(matches!(opts(refused), Err(Stop::Refuse(_))), "{refused:?}");
        }
        assert_eq!(opts(&["-C", "fdir", "-Cfoo", "-f", "a"]).unwrap().makefile.as_deref(), Some("a"));
    }

    /// A host that keeps what make and its commands print
    struct Capture(Mutex<Vec<u8>>);

    impl Host for Capture {
        fn write(&self, _err: bool, bytes: &[u8]) {
            self.0.lock().unwrap().extend_from_slice(bytes);
        }
        fn wait(&self, cmd: &mut std::process::Command) -> std::io::Result<i32> {
            let out = cmd.stdin(std::process::Stdio::null()).output()?;
            let mut all = self.0.lock().unwrap();
            all.extend_from_slice(&out.stdout);
            all.extend_from_slice(&out.stderr);
            Ok(exit_code(out.status))
        }
        fn perl_config(&self, _perl: &Path) -> Option<PerlConfig> {
            None
        }
    }

    /// Run make on a Makefile in a directory of its own, with these empty files, each a
    /// second newer than the one before: what was printed, and how it ended
    fn make(name: &str, makefile: &str, files: &[&str], args: &[&str]) -> (String, Outcome) {
        let dir = std::env::temp_dir().join(format!("caravan-make-run-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Makefile"), makefile).unwrap();
        let start = std::time::SystemTime::now() - std::time::Duration::from_secs(100);
        for (i, f) in files.iter().enumerate() {
            std::fs::write(dir.join(f), "").unwrap();
            std::fs::File::options().write(true).open(dir.join(f)).unwrap().set_modified(start + std::time::Duration::from_secs(i as u64)).unwrap();
        }
        let host = Arc::new(Capture(Mutex::new(vec![])));
        let env = vec![("PATH".into(), "/usr/bin:/bin".into()), ("CARAVAN_MAKE_NO_FALLBACK".into(), "1".into())];
        let outcome = run(Request { cwd: dir.clone(), args: args.iter().map(|s| s.to_string()).collect(), env, host: host.clone(), slots: None });
        let _ = std::fs::remove_dir_all(&dir);
        let out = String::from_utf8_lossy(&host.0.lock().unwrap()).into_owned();
        (out, outcome)
    }

    #[cfg(unix)]
    #[test]
    fn recipes_as_gnu_make_runs_them() {
        // a prefix written before a variable is for each of its lines; one inside it isn't
        let mk = "define TWO\necho hello\necho world\nendef\ndefine ONE\n@echo hello\necho world\nendef\nall: a b c\na: ; @$(TWO)\nb: ; $(ONE)\nc: ; -@$(FAIL)\ndefine FAIL\nfalse\necho after\nendef\n.PHONY: all a b c\n";
        let (out, outcome) = make("prefix", mk, &[], &[]);
        assert!(matches!(outcome, Outcome::Done(0)), "{out}");
        assert_eq!(out, "hello\nworld\nhello\necho world\nworld\ncaravan make: [Makefile:12: c] Error 1 (ignored)\nafter\n");
        // `$|` hasn't a prerequisite that is a normal one too
        let mk = "foo: bar | baz qux qux\n\t@echo '$| / $^'\nfoo: baz\nbar baz qux: ; @:\n.PHONY: foo bar baz qux\n";
        assert_eq!(make("order", mk, &[], &[]).0, "qux / bar baz\n");
        // the recipe after a `;` keeps its backslash-newlines for the shell
        let mk = "all:;@echo fa\\\n\tst; echo \"dq\\\n\t  uote\"\n";
        assert_eq!(make("inline", mk, &[], &[]).0, "fast\ndq  uote\n");
        // a suffix rule with prerequisites is a suffix rule, without them
        let mk = ".SUFFIXES:\n.SUFFIXES: .biz .baz\n.baz.biz: foo.bar ; @echo $@ from $^\n";
        assert_eq!(make("suffix", mk, &["foo.baz"], &["foo.biz"]).0, "foo.biz from foo.baz\n");
    }

    #[cfg(unix)]
    #[test]
    fn dry_run_and_plus() {
        // under -n a `+` line runs, and so do the lines after it from the same variable;
        // a recipe of such lines only doesn't count as having made its target
        let mk = "define P\necho a\n+echo b\necho c\nendef\nall: x\n\t$(P)\n\techo d\nx: ; $(P)\n.PHONY: all x\n";
        assert_eq!(make("plus", mk, &[], &["-n"]).0, "echo a\necho b\nb\necho c\nc\necho a\necho b\nb\necho c\nc\necho d\n");
        let mk = "PLUS = +$(NOTHING)\na: b ; echo remade > $@\nb: c ; $(PLUS)\n";
        // b's recipe is only a `+`: it ran, b is as old as it was, and a is newer
        let (out, outcome) = make("plus2", mk, &["b", "a", "c"], &["-n"]);
        assert!(matches!(outcome, Outcome::Done(0)));
        assert_eq!(out, "");
    }

    #[cfg(unix)]
    #[test]
    fn refused_when_the_run_gets_there() {
        let refused = |name: &str, mk: &str, files: &[&str]| match make(name, mk, files, &[]) {
            (_, Outcome::Refused { why, .. }) => why,
            (out, other) => panic!("{name}: {other:?} {out}"),
        };
        // hello.c is only another target's prerequisite: GNU make 4.4 looks further
        assert!(refused("ought", "all: hello\nunrelated: hello.c\n", &["hello.f"]).contains("only another target names"));
        assert!(refused("phony", "all: ; @true\ninclude inc.mk\ninc.mk: ; touch $@\n.PHONY: inc.mk\n", &["inc.mk"]).contains("phony"));
        assert!(refused("quote", "all:\n\t@echo 'squ\\\n\tote'\n", &[]).contains("backslash-newline"));
    }

    #[test]
    fn makeflags_round_trip() {
        let o = opts(&["-s", "A=b c", "B=x\\y"]).unwrap();
        let flags = o.makeflags();
        assert_eq!(flags, "s -- A=b\\ c B=x\\\\y");
        let back = Options::from_makeflags(&flags).unwrap();
        assert!(back.silent);
        assert_eq!(back.overrides, o.overrides);
        let gnu = Options::from_makeflags(" -j --jobserver-fds=3,4 -- X=1").unwrap();
        assert_eq!((gnu.jobs, gnu.overrides.len()), (None, 1));
        assert_eq!(Options::from_makeflags("w").unwrap().print_dir, Some(true));
    }

    #[test]
    fn makemaker_version() {
        let dir = std::env::temp_dir().join(format!("caravan-make-ver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Makefile"), "# This Makefile is for the X extension to perl.\n#\n# It was generated automatically by MakeMaker version\n# 7.76 (Revision: 77600) from the contents of\n").unwrap();
        assert_eq!(eumm_version(&dir, "Makefile"), Some((7, 76)));
        std::fs::write(dir.join("Makefile"), "# generated automatically by MakeMaker version\n# 6.63_02 (Revision: 66302) from\n").unwrap();
        assert_eq!(eumm_version(&dir, "Makefile"), Some((6, 63)));
        std::fs::write(dir.join("Makefile"), "# It was generated automatically by MakeMaker version\r\n# 7.76 (Revision: 77600) from the contents of\r\n").unwrap();
        assert_eq!(eumm_version_text(&dir, "Makefile").as_deref(), Some("7.76"));
        std::fs::write(dir.join("Makefile"), "all:\n").unwrap();
        assert_eq!(eumm_version(&dir, "Makefile"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checked_versions() {
        let range = ("7.10", "7.78");
        for v in ["7.10", "7.1002", "7.64", "7.78"] {
            assert!(checked_version(v, range), "{v}");
        }
        for v in ["6.66", "7.04", "7.7801", "7.79", "7.80", "8.00", "7.77_01", "7.70_02", "", "v7.70", "7.70 "] {
            assert!(!checked_version(v, range), "{v}");
        }
        assert!(checked_version("2.2", ("2.04", "2.22")));
        assert!(!checked_version("2.23", ("2.04", "2.22")));
    }
}
