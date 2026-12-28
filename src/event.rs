//! What the engine reports while it works, as typed events, and the renderers that turn
//! them into output.
//!
//! The engine doesn't print. A job emits [`Event`]s through its [`Logger`](crate::log::Logger),
//! which writes each one to build.log (always cpanm's text, whatever the terminal shows)
//! and hands it to the logger's [`Sink`]:
//!
//! - [`Cpanm`]: cpanm's terminal lines ("Configuring Foo-1.0 ... OK", "! ..."), which the
//!   cpanm, Carmel and Carton front ends print, each with its tool's -q and -v; and
//!   the main CLI with -v (the step lines) or -vv (and the commands' output);
//! - [`cpm::Cpm`]: cpm's lines ("DONE build Foo-1.0", "FAIL configure Foo-1.0", "N
//!   distributions installed."), or its terminal progress, for the cpm front end, which
//!   turns it on with [`cpm::set_mode`];
//! - [`Live`]: the main CLI on a terminal: one status line redrawn in place
//!   ("Building 12/131 · Moose, DBI"), cleared when the run ends;
//! - [`Plain`]: the main CLI otherwise (piped, CI, -q): no line per dist, only
//!   warnings and errors;
//! - [`Json`]: one JSON object per line, for tests (`BEAD_EVENTS=json` on stdout in place
//!   of the terminal lines, or `BEAD_EVENTS=json:FILE` appended to FILE next to them).
//!
//! The main CLI sets its [`Verbosity`] once (-q, default, -v, -vv); the front ends
//! leave it unset. Whatever it is, build.log gets every event and every command's output.
//! The main CLI prints progress, summaries and diagnostics on stderr; stdout is for
//! the data a command was asked for (list, tree, show).
//!
//! The renderer is chosen once per logger, so the cost per event is one virtual call; a
//! JSON object is only built when JSON is on.

pub mod cpm;

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};

/// How much the main CLI prints. The front ends (cpanm, cpm, Carmel, Carton) follow
/// their own tool's -q and -v and leave it unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verbosity {
    /// -q: errors only
    Quiet = 1,
    /// the status line on a terminal, then a summary and what changed
    Normal = 2,
    /// -v: each dist's steps (Fetching, Configuring, Building ... OK; Built, Using prebuilt)
    Steps = 3,
    /// -vv: and the commands' own output (Makefile.PL, make, tests)
    Raw = 4,
}

static VERBOSITY: AtomicU8 = AtomicU8::new(0);

impl Verbosity {
    /// -q, and how many -v
    pub fn from_flags(quiet: bool, verbose: u8) -> Verbosity {
        match (quiet, verbose) {
            (true, _) => Verbosity::Quiet,
            (_, 0) => Verbosity::Normal,
            (_, 1) => Verbosity::Steps,
            _ => Verbosity::Raw,
        }
    }
}

/// The main CLI sets how much it prints, once
pub fn set_verbosity(v: Verbosity) {
    VERBOSITY.store(v as u8, Ordering::Relaxed);
}

/// The main CLI's verbosity; None for a front end
pub fn verbosity() -> Option<Verbosity> {
    match VERBOSITY.load(Ordering::Relaxed) {
        1 => Some(Verbosity::Quiet),
        2 => Some(Verbosity::Normal),
        3 => Some(Verbosity::Steps),
        4 => Some(Verbosity::Raw),
        _ => None,
    }
}

static NO_SUMMARY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The main CLI's install summary ("Installed 3 dists ...", "Up to date") isn't printed: the
/// caller says what it comes to (`bead tool upgrade`: "Foo 1.0 is up to date")
pub fn hide_summary() {
    NO_SUMMARY.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// A summary held back (`hold_summary`), and whether one is being held
static HELD: Mutex<Option<String>> = Mutex::new(None);

/// The next install summaries are held back until [`release_summary`]: `bead tool install`
/// says what it installed only once it's a tool (a module with no commands isn't)
pub fn hold_summary() {
    *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(String::new());
}

/// Print the summaries held back (`print`), or drop them, and stop holding them
pub fn release_summary(print: bool) {
    let held = HELD.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(text) = held.filter(|t| print && !t.is_empty()) {
        above_line(|| print_to(&text, true));
    }
}

/// A summary's text kept while summaries are held: true if it was
fn held(text: &str) -> bool {
    match HELD.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        Some(h) => {
            h.push_str(text);
            true
        }
        None => false,
    }
}

/// The main CLI with -q: errors only
pub fn errors_only() -> bool {
    verbosity() == Some(Verbosity::Quiet)
}

/// The main CLI with -v or -vv
pub fn verbose_steps() -> bool {
    verbosity() >= Some(Verbosity::Steps)
}

/// A line of the main CLI's progress or outcome ("Adding Foo to cpanfile"): on stderr,
/// above the status line, and not with -q
pub fn say(text: &str) {
    if errors_only() {
        return;
    }
    let mut t = text.to_string();
    if !t.ends_with('\n') {
        t.push('\n');
    }
    above_line(|| print_to(&t, true));
}

/// A warning or a note from below the command lines (an index line skipped, a mirror that
/// can't be reached): a line on stderr, above the status line, whatever the renderer
pub fn warn(text: &str) {
    above_line(|| eprintln!("{text}"));
}

/// Whether to colour what goes to a stream (`tty`: it's a terminal): not with a non-empty
/// NO_COLOR, CLICOLOR=0 or TERM=dumb; a non-empty CLICOLOR_FORCE other than 0 forces it
pub fn color_ok(tty: bool) -> bool {
    let set = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if set("NO_COLOR").is_some() {
        return false;
    }
    if set("CLICOLOR_FORCE").is_some_and(|v| v != "0") {
        return true;
    }
    tty && set("CLICOLOR").is_none_or(|v| v != "0") && std::env::var("TERM").map_or(true, |t| t != "dumb")
}

/// A step of a job that runs and then ends in OK, N/A or FAIL: printed by cpanm as one line,
/// "Configuring Foo-1.0 ... OK".
#[derive(Clone, Debug)]
pub enum Step {
    /// the URI, passwords masked
    Fetch(String),
    Clone(String),
    Checkout(String),
    /// the dist ("Foo-1.0", or its directory when it has no META)
    Configure(String),
    /// the dist, and whether its tests run in the step too
    Build { dist: String, test: bool },
}

impl Step {
    /// cpanm's words for it
    pub fn label(&self) -> String {
        match self {
            Step::Fetch(u) => format!("Fetching {u}"),
            Step::Clone(u) => format!("Cloning {u}"),
            Step::Checkout(r) => format!("Checking out {r}"),
            Step::Configure(d) => format!("Configuring {d}"),
            Step::Build { dist, test } => format!("Building {}{dist}", if *test { "and testing " } else { "" }),
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Step::Fetch(_) => "fetch",
            Step::Clone(_) => "clone",
            Step::Checkout(_) => "checkout",
            Step::Configure(_) => "configure",
            Step::Build { .. } => "build",
        }
    }

    fn subject(&self) -> &str {
        match self {
            Step::Fetch(s) | Step::Clone(s) | Step::Checkout(s) | Step::Configure(s) => s,
            Step::Build { dist, .. } => dist,
        }
    }
}

/// How a dist ended up done
#[derive(Clone, Copy, Debug)]
pub enum Done<'a> {
    /// built into the artifact repository (installs into a project or a final lib)
    Built,
    /// installed into the lib: cpanm's "installed Foo-1.0", "installed Foo-1.0 (upgraded from 0.9)"
    Installed(&'a str),
    /// --test-only
    Tested,
    /// a prebuilt artifact used as it is; `into_lib`: and installed into the lib (cpanm)
    Prebuilt { into_lib: bool },
}

#[derive(Clone, Copy, Debug)]
pub enum Level {
    /// cpanm's diag: on the terminal unless quiet (`always`: even then)
    Diag { always: bool },
    /// cpanm's chat: on the terminal with --verbose only
    Chat,
    /// a step's detail ("==> Found dependencies: ..."): with the front ends' --verbose, and
    /// the main CLI's -v
    Detail,
}

/// A change to a project's snapshot, as its summary lists it
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Change {
    /// the dist's name, "Plack"
    pub name: String,
    /// the version it had (None: added)
    pub old: Option<String>,
    /// the version it has (None: removed)
    pub new: Option<String>,
    /// one of the cpanfile's own requirements
    pub direct: bool,
    /// the commit a dist from git was built from, before and after
    pub old_commit: Option<String>,
    pub new_commit: Option<String>,
    /// pinned only for this cpanfile feature, which the install didn't select: not on @INC
    pub feature: Option<String>,
}

impl Change {
    /// " + Plack 1.0057", " - Foo 1.0", " ~ URI 5.30 -> 5.40"; a dist from git that moved
    /// to another commit: " ~ Foo 0.32: 3f2a9c1 -> 8b0e7d2", or with another version too,
    /// " ~ Foo 0.32 -> 0.33 (3f2a9c1 -> 8b0e7d2)"
    pub fn line(&self) -> String {
        let commits = commit_change(self.old_commit.as_deref(), self.new_commit.as_deref());
        let line = match (&self.old, &self.new, commits) {
            (None, Some(n), _) => format!(" + {} {n}", self.name),
            (Some(o), None, _) => format!(" - {} {o}", self.name),
            (Some(o), Some(n), Some(c)) if o == n => format!("{}: {c}", format!(" ~ {} {o}", self.name).trim_end()),
            (Some(o), Some(n), Some(c)) => format!(" ~ {} {o} -> {n} ({c})", self.name),
            (Some(o), Some(n), None) => format!(" ~ {} {o} -> {n}", self.name),
            (None, None, _) => format!("   {}", self.name),
        };
        // a dist without a version (from a directory)
        let line = line.trim_end().to_string();
        match (&self.new, &self.feature) {
            (Some(_), Some(f)) => format!("{line} (feature {f}, not selected)"),
            _ => line,
        }
    }
}

/// A commit ID as bead shows it in messages: git's short form, 7 hex digits
pub fn short_commit(c: &str) -> &str {
    &c[..c.len().min(7)]
}

/// How a dist's git commit changed, "3f2a9c1 -> 8b0e7d2" (short IDs); None when it didn't.
/// A dist that came from elsewhere before, or goes elsewhere now: "git 8b0e7d2", "was git 3f2a9c1".
pub fn commit_change(old: Option<&str>, new: Option<&str>) -> Option<String> {
    match (old, new) {
        (Some(o), Some(n)) if o != n => Some(format!("{} -> {}", short_commit(o), short_commit(n))),
        (None, Some(n)) => Some(format!("git {}", short_commit(n))),
        (Some(o), None) => Some(format!("was git {}", short_commit(o))),
        _ => None,
    }
}

/// How many changes a summary lists whole; past that, the cpanfile's own requirements
/// and a count of the rest (all of them with -v)
const CHANGES_SHOWN: usize = 10;

/// Where a module is looked up (cpanm says "Searching Foo on ...")
#[derive(Clone, Copy, Debug)]
pub enum Via<'a> {
    /// a mirror index file of pinned versions (cpanm's --mirror-index, a cpanfile.snapshot)
    Pins(&'a str),
    /// cpanmetadb, or the cached 02packages of CPAN's own mirror (the same data)
    MetaDB,
    MetaCPAN,
    /// a mirror's 02packages (URL, passwords masked)
    Mirror(&'a str),
    /// a 02packages file on disk
    File(&'a Path),
}

impl Via<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Via::Pins(_) => "pins",
            Via::MetaDB => "metadb",
            Via::MetaCPAN => "metacpan",
            Via::Mirror(_) => "mirror",
            Via::File(_) => "file",
        }
    }
}

#[derive(Debug)]
pub enum Event<'a> {
    /// a requirement is looked up (cpanm's "Searching ..." chat line says it too)
    Resolving { module: &'a str, via: Via<'a> },
    /// a requirement resolved to a dist (nothing on cpanm's terminal); `uri`: the url or git
    /// repository the cpanfile gives for it, when the dist has no CPAN name
    Resolved { module: &'a str, dist: &'a str, pathname: Option<&'a str>, uri: Option<&'a str> },
    /// no dist has the module (a Failed with cpanm's "Couldn't find ..." follows)
    ResolveFailed { module: &'a str },
    /// a requirement is met by the installed `version` and nothing is built (a Message with
    /// cpanm's words follows). `latest`: the release it resolved to is the one installed
    /// ("Foo is up to date."), else the installed one meets it without a lookup ("You have
    /// Foo"); `quiet`: the run says it in build.log only
    Satisfied { module: &'a str, version: &'a str, latest: bool, quiet: bool },
    /// a module's dist is to be fetched and built
    Working { module: &'a str },
    Started(&'a Step),
    /// the step running (if one is) ended with `result` ("OK", "N/A")
    Ended { step: Option<&'a Step>, result: &'a str },
    /// something failed: the step running (if one is) ends in FAIL, and `msg` (if not
    /// empty) says what; `log` is the failed command and the end of its output
    Failed { step: Option<&'a Step>, msg: &'a str, always: bool, log: Option<&'a str> },
    /// a prebuilt artifact is used instead of a build
    UsingArtifact { dir: &'a Path },
    /// another process sharing the artifact repository is building `dist`: this job waits
    /// for it, to use its artifact
    WaitingForBuild { dist: &'a str },
    Finished { dist: &'a str, how: Done<'a> },
    /// any other line, in cpanm's words
    Message { level: Level, text: &'a str },
    /// The events below come from a front end after the engine's run ([`report`]).
    /// cpm's and bead install -L's: `n` dists installed into the lib `into`; `kept`
    /// build-only dependencies stay in the artifact repository; `perl`: the version of the
    /// perl they're for, named in the summary (bead lib install); `pure_perl`: a pure-Perl
    /// bead lib install, which the summary says
    Installed { n: usize, into: &'a str, kept: usize, perl: Option<&'a str>, pure_perl: bool },
    /// a project's install: `dists` in the snapshot, `runtime` of them on @INC, `built` in this
    /// run, `secs` since bead started; `changes`: the snapshot's dists added, removed or changed;
    /// `pure_perl`: the main CLI's pure-Perl install, which the line says
    Summary { dists: usize, runtime: usize, built: usize, secs: f64, changes: &'a [Change], pure_perl: bool },
    /// artifacts copied into the lib `into` (Carmel's rollout, Carton's and a project's local/):
    /// each dist and the files it wrote there (relative to `into`)
    RolledOut { into: &'a Path, dists: &'a [(String, Vec<std::path::PathBuf>)], lines: RolloutLines },
    /// the failed steps (what was being done, the command and its output's end) at the end of
    /// a run; `tails`: their log tails are shown; `hint`: say how to narrow it down
    Failures { failures: &'a [(String, String)], tails: bool, hint: bool },
}

/// What a rollout prints on the terminal
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RolloutLines {
    /// "Installing Foo-1.0 to local" for each dist (Carmel), and each file with --verbose
    Each,
    /// "Copied 36 dists into local" (the main CLI)
    Count,
    /// nothing (Carton)
    Nothing,
}

/// Where events go besides build.log
pub trait Sink: Send + Sync {
    fn emit(&self, job: u64, ev: &Event);
    /// the run is over (a status line is cleared)
    fn finish(&self) {}
}

impl Sink for Box<dyn Sink> {
    fn emit(&self, job: u64, ev: &Event) {
        (**self).emit(job, ev)
    }
    fn finish(&self) {
        (**self).finish()
    }
}

/// A job's id in the events: 0 is the engine itself, outside any job
pub fn next_job_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Whose output a renderer gives: the main CLI's (bead install, add, ...) or a compatibility
/// front end's (bead cpanm, cpm, carmel, carton)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ui {
    MainCli,
    Compat,
}

impl Ui {
    /// The full stop that ends an error message the main CLI shares with the front ends:
    /// theirs keep it, the main CLI's style has none
    pub fn full_stop(self) -> &'static str {
        if self == Ui::Compat { "." } else { "" }
    }
}

/// The renderer for a logger: BEAD_EVENTS picks JSON; else for a front end, cpanm's lines
/// with its tool's -q and -v (`quiet`, `verbose`), or cpm's for the cpm front end; for the
/// main CLI, by [`verbosity`]: the step lines with -v, the status line on a terminal, else
/// [`Plain`]
pub fn sink(quiet: bool, verbose: bool, ui: Ui) -> Box<dyn Sink> {
    let term: Box<dyn Sink> = if ui == Ui::Compat && cpm::mode().is_some() {
        Box::new(cpm::Cpm::new(true))
    } else if ui == Ui::Compat {
        Box::new(Cpanm::new(quiet, verbose, Ui::Compat))
    } else {
        match verbosity().unwrap_or(Verbosity::Normal) {
            Verbosity::Raw => Box::new(Cpanm::new(false, true, Ui::MainCli)),
            Verbosity::Steps => Box::new(Cpanm::new(false, false, Ui::MainCli)),
            _ if live_wanted() => Box::new(Live::start()),
            _ => Box::new(Plain),
        }
    };
    with_json(term, |s| s)
}

/// An event from a front end outside the engine's run (a summary, a rollout), rendered as the
/// run's are
pub fn report(verbose: bool, ui: Ui, ev: &Event) {
    let term: Box<dyn Sink> = if ui == Ui::MainCli {
        Box::new(Plain)
    } else if cpm::mode().is_some() {
        Box::new(cpm::Cpm::new(false))
    } else {
        Box::new(Cpanm::new(false, verbose, Ui::Compat))
    };
    with_json(term, |s| s.emit(0, ev));
}

/// The terminal renderer `term`, or BEAD_EVENTS's JSON in its place or next to it
fn with_json<T>(term: Box<dyn Sink>, f: impl FnOnce(Box<dyn Sink>) -> T) -> T {
    f(match std::env::var("BEAD_EVENTS").ok().as_deref() {
        Some("json") => Box::new(Json { out: JsonOut::Stdout }),
        Some(spec) if spec.starts_with("json:") => {
            match std::fs::OpenOptions::new().create(true).append(true).open(&spec[5..]) {
                Ok(f) => Box::new(Tee(term, Json { out: JsonOut::File(Mutex::new(f)) })),
                Err(e) => {
                    eprintln!("! BEAD_EVENTS: {}: {e}", &spec[5..]);
                    term
                }
            }
        }
        _ => term,
    })
}

/// Set once the status line has been shown: the step lines it replaces aren't on screen,
/// so a failure's log tail is printed by default ([`crate::log::print_failures`])
pub static LIVE_USED: AtomicBool = AtomicBool::new(false);

/// The status line is on the terminal now: a signal clears it ([`clear_line_on_signal`])
static LINE_ON_SCREEN: AtomicBool = AtomicBool::new(false);

/// For a signal handler, before the process ends: clear the status line, if it's on the
/// terminal, so the prompt starts on a clean line. Only write(2): async-signal-safe.
/// Whether there was a status line to clear
pub fn clear_line_on_signal() -> bool {
    if LINE_ON_SCREEN.swap(false, Ordering::SeqCst) {
        crate::platform::stderr_raw(CLEAR.as_bytes());
        return true;
    }
    false
}

/// Whether the main CLI shows the status line ([`Live`]): at the default verbosity, on
/// a terminal (stderr), without BEAD_EVENTS=json, and not with TERM=dumb
pub fn live_wanted() -> bool {
    verbosity().unwrap_or(Verbosity::Normal) == Verbosity::Normal
        && std::io::IsTerminal::is_terminal(&std::io::stderr())
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
        && std::env::var("BEAD_EVENTS").map_or(true, |e| e != "json")
}

/// An event's build.log text (cpanm's words), whatever the terminal shows
pub fn log_text(ev: &Event, out: &mut String) {
    match ev {
        Event::Resolving { .. } | Event::Resolved { .. } | Event::ResolveFailed { .. } | Event::Satisfied { .. } => {}
        Event::Working { module } => {
            out.push_str("--> Working on ");
            out.push_str(module);
            out.push('\n');
        }
        Event::Started(step) => {
            out.push_str(&step.label());
            out.push('\n');
        }
        Event::Ended { result, .. } => {
            out.push_str("-> ");
            out.push_str(result);
            out.push('\n');
        }
        Event::Failed { msg, .. } => {
            if !msg.is_empty() {
                out.push_str("-> FAIL ");
                out.push_str(msg);
                out.push('\n');
            }
        }
        Event::UsingArtifact { dir } => out.push_str(&format!("Using the prebuilt artifact {}\n", dir.display())),
        Event::WaitingForBuild { dist } => out.push_str(&waiting_text(dist)),
        Event::Finished { dist, how } => out.push_str(&finished_text(dist, *how)),
        Event::Message { text, .. } => out.push_str(text),
        Event::Installed { .. } | Event::Summary { .. } | Event::RolledOut { .. } | Event::Failures { .. } => {}
    }
}

fn dists(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A front end's event ([`report`]) on the terminal: the text, and whether it goes to stderr
fn report_text(ev: &Event, verbose: bool) -> Option<(String, bool)> {
    Some(match ev {
        Event::Summary { dists: n, built, secs, changes, .. } => (summary_text(*n, *built, *secs, changes, false), false),
        Event::RolledOut { into, dists: arts, lines } => (rollout_text(into, arts, *lines, verbose), false),
        Event::Failures { failures, tails, hint } => (failures_text(failures, *tails, *hint, "---> "), true),
        _ => return None,
    })
}

/// "Installing Foo-1.0 to local" for each dist (and each file, `files`), or a count
fn rollout_text(into: &Path, arts: &[(String, Vec<std::path::PathBuf>)], lines: RolloutLines, files: bool) -> String {
    let mut out = String::new();
    match lines {
        RolloutLines::Each => {
            for (name, written) in arts.iter() {
                out.push_str(&format!("Installing {name} to {}\n", into.display()));
                if files {
                    for f in written {
                        out.push_str(&format!("Installing {}\n", into.join(f).display()));
                    }
                }
            }
        }
        RolloutLines::Count => out = format!("Copied {} into {}\n", dists(arts.len(), "dist"), into.display()),
        RolloutLines::Nothing => {}
    }
    out
}

/// The failed steps' log tails, each under a header (`prefix`: cpanm's `---> ` in the front
/// ends, nothing in the main CLI), and with `hint` how to narrow a failure down
fn failures_text(failures: &[(String, String)], tails: bool, hint: bool, prefix: &str) -> String {
    let mut out = String::new();
    if tails {
        for (step, tail) in failures.iter() {
            // a step named by its failure ("Installing the dependencies failed: Foo failed")
            // isn't failed twice
            let failed = if step.contains("failed") { "" } else { " failed" };
            out.push_str(&format!("{prefix}{step}{failed}. The end of its build log:\n"));
            for l in tail.lines() {
                out.push_str(&format!("  | {l}\n"));
            }
        }
    }
    if hint && !failures.is_empty() {
        out.push_str("! If cpanm builds it, try again with BEAD_DISABLE=all (bead's build shortcuts off), then with -j1;\n");
        out.push_str("! which one fixes it tells what to report.\n");
    }
    out
}

/// A path under $HOME as ~/...
pub fn tilde(p: &str) -> String {
    tilde_under(p, std::env::var("HOME").ok())
}

fn tilde_under(p: &str, home: Option<String>) -> String {
    match home.filter(|h| h.len() > 1) {
        Some(h) if p == h => "~".into(),
        Some(h) if p.strip_prefix(h.as_str()).is_some_and(|r| r.starts_with(std::path::is_separator)) => format!("~{}", &p[h.len()..]),
        _ => p.to_string(),
    }
}

/// The changes a summary lists: all of them when there are few (or with -v, `all`); else the
/// cpanfile's own requirements, and how many more
fn change_lines(changes: &[Change], all: bool) -> String {
    let mut out = String::new();
    let shown: Vec<&Change> = if all || changes.len() <= CHANGES_SHOWN {
        changes.iter().collect()
    } else {
        let direct: Vec<&Change> = changes.iter().filter(|c| c.direct).collect();
        if direct.is_empty() { changes.iter().take(CHANGES_SHOWN).collect() } else { direct }
    };
    for c in &shown {
        out.push_str(&c.line());
        out.push('\n');
    }
    if shown.len() < changes.len() {
        out.push_str(&format!(" … and {} more\n", changes.len() - shown.len()));
    }
    out
}

/// A run's summary, the same for the main CLI and the front ends: "Installed 3 dists in
/// 1.20s (built 1, reused 2)" and the snapshot's changes
fn summary_text(n: usize, built: usize, secs: f64, changes: &[Change], pure_perl: bool) -> String {
    let took = if secs < 1.0 { format!("{:.0}ms", secs * 1000.0) } else { format!("{secs:.2}s") };
    // a dist built twice (a second pass) isn't counted past the total
    let built = built.min(n);
    let how = match (built, n - built) {
        (0, _) => "all reused".to_string(),
        (b, 0) => format!("built {b}"),
        (b, r) => format!("built {b}, reused {r}"),
    };
    let pp = if pure_perl { ", pure-Perl" } else { "" };
    let mut out = format!("Installed {} in {took} ({how}{pp})\n", dists(n, "dist"));
    out.push_str(&change_lines(changes, verbose_steps()));
    out
}

/// The main CLI's summaries ([`report`]) on stderr: the text, and whether it's an error
/// (shown with -q too)
fn main_cli_report_text(ev: &Event) -> Option<(String, bool)> {
    Some(match ev {
        Event::Installed { n, into, kept, perl, pure_perl } => {
            let notes: Vec<String> = perl.map(|v| format!("perl {v}")).into_iter().chain(pure_perl.then(|| "pure-Perl".to_string())).collect();
            let perl = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
            let extra = match kept {
                0 => String::new(),
                1 => " (1 build-only dependency stays in the artifact repository)".into(),
                k => format!(" ({k} build-only dependencies stay in the artifact repository)"),
            };
            (format!("Installed {} into {}{perl}{extra}\n", dists(*n, "dist"), tilde(into)), false)
        }
        Event::Summary { .. } if NO_SUMMARY.load(std::sync::atomic::Ordering::Relaxed) => return None,
        // nothing built and nothing changed: no time, no "all reused"
        Event::Summary { dists: n, built: 0, changes: [], pure_perl, .. } => (format!("Up to date ({}{})\n", dists(*n, "dist"), if *pure_perl { ", pure-Perl" } else { "" }), false),
        Event::Summary { dists: n, built, secs, changes, pure_perl, .. } => (summary_text(*n, *built, *secs, changes, *pure_perl), false),
        Event::RolledOut { into, dists: arts, lines } => (rollout_text(into, arts, *lines, verbosity() == Some(Verbosity::Raw)), false),
        // how to narrow a build failure down: with -v
        Event::Failures { failures, tails, hint } => {
            let mut text = failures_text(failures, *tails, *hint && verbose_steps(), "");
            if let Some(h) = hardened_hint(failures) {
                text.push_str(h);
            }
            (text, true)
        }
        _ => return None,
    })
}

/// The main CLI's hint for a build that macOS's hardened runtime stopped: /usr/bin/perl
/// won't load a library by a relative path (Term::ReadKey's tests, through blib)
fn hardened_hint(failures: &[(String, String)]) -> Option<&'static str> {
    failures
        .iter()
        .any(|(_, tail)| tail.contains("relative path not allowed in hardened program"))
        .then_some("! macOS's /usr/bin/perl can't load this build's library (hardened runtime): use a perl of your own, `bead perl install 5.44` and `bead perl pin 5.44`\n")
}

/// What the main CLI prints for an event without -v: warnings and errors, and the
/// summaries. The text (for stderr), and whether it's an error (shown with -q too).
fn main_cli_line(ev: &Event) -> Option<(String, bool)> {
    match ev {
        Event::Failed { msg, always: true, .. } if !msg.is_empty() => Some((format!("! {msg}\n"), true)),
        Event::Message { level: Level::Diag { always: true }, text } => Some((text.to_string(), false)),
        Event::Summary { .. } => main_cli_report_text(ev).filter(|(text, _)| errors_only() || !held(text)),
        Event::Installed { .. } | Event::RolledOut { .. } | Event::Failures { .. } => main_cli_report_text(ev),
        _ => None,
    }
}

fn waiting_text(dist: &str) -> String {
    format!("Waiting for another process building {dist}\n")
}

fn finished_text(dist: &str, how: Done) -> String {
    match how {
        Done::Built => format!("Built {dist}\n"),
        Done::Installed(how) => format!("Successfully {how}\n"),
        Done::Tested => format!("Successfully tested {dist}\n"),
        Done::Prebuilt { into_lib: false } => format!("Using prebuilt {dist}\n"),
        Done::Prebuilt { into_lib: true } => format!("Successfully installed {dist} (prebuilt)\n"),
    }
}

/// cpanm's terminal output. Jobs run in parallel, so a step's line is printed whole when
/// the step ends ("Configuring Foo-1.0 ... OK"); with --verbose, when it starts ("... ")
/// and its result after the command's own output.
pub struct Cpanm {
    pub quiet: bool,
    pub verbose: bool,
    /// the main CLI's -v and -vv: everything on stderr, with the step details and the reused
    /// builds
    ui: Ui,
    term: Mutex<()>,
}

impl Cpanm {
    fn new(quiet: bool, verbose: bool, ui: Ui) -> Cpanm {
        Cpanm { quiet, verbose, ui, term: Mutex::new(()) }
    }

    fn out(&self, msg: &str, always: bool, error: bool) {
        if always || self.verbose || !self.quiet {
            let _g = self.term.lock().unwrap();
            print_to(msg, error || self.ui == Ui::MainCli);
        }
    }

    fn message(&self, level: Level, text: &str) {
        match level {
            Level::Diag { always } => self.out(text, always, false),
            Level::Chat => {
                if self.verbose {
                    self.out(text, true, true)
                }
            }
            // the front ends print it as cpanm's diag does (unless -q); the main CLI's -v shows it
            Level::Detail if self.ui == Ui::Compat => self.out(text, false, false),
            Level::Detail => self.out(text, true, true),
        }
    }
}

impl Sink for Cpanm {
    fn emit(&self, _job: u64, ev: &Event) {
        match ev {
            Event::Resolving { .. } | Event::Resolved { .. } | Event::ResolveFailed { .. } | Event::Satisfied { .. } => {}
            Event::Working { module } => self.message(Level::Diag { always: false }, &format!("--> Working on {module}\n")),
            Event::Started(step) => {
                if self.verbose {
                    self.out(&format!("{} ... ", step.label()), false, false);
                }
            }
            Event::Ended { step: Some(step), result } => {
                if self.verbose {
                    self.out(&format!("{result}\n"), false, false);
                } else {
                    self.out(&format!("{} ... {result}\n", step.label()), false, false);
                }
            }
            Event::Ended { step: None, .. } => {}
            Event::Failed { step, msg, always, .. } => {
                if let Some(step) = step {
                    if self.verbose {
                        self.out("FAIL\n", false, false);
                    } else {
                        self.out(&format!("{} ... FAIL\n", step.label()), false, false);
                    }
                }
                if !msg.is_empty() {
                    self.out(&format!("! {msg}\n"), *always, true);
                }
            }
            Event::UsingArtifact { dir } => self.message(Level::Chat, &format!("Using the prebuilt artifact {}\n", dir.display())),
            Event::WaitingForBuild { dist } => self.message(Level::Detail, &waiting_text(dist)),
            // reusing a build is the normal case: say so with --verbose only (the log has it)
            Event::Finished { dist, how: how @ Done::Prebuilt { into_lib: false } } => self.message(Level::Detail, &finished_text(dist, *how)),
            Event::Finished { dist, how } => self.message(Level::Diag { always: true }, &finished_text(dist, *how)),
            Event::Message { level, text } => self.message(*level, text),
            Event::Installed { .. } | Event::Summary { .. } | Event::RolledOut { .. } | Event::Failures { .. } => {
                let text = if self.ui == Ui::MainCli { main_cli_report_text(ev).map(|(t, _)| (t, true)) } else { report_text(ev, self.verbose) };
                if let Some((text, err)) = text {
                    self.out(&text, true, err);
                }
            }
        }
    }
}

/// The main CLI when the status line isn't wanted (stderr isn't a terminal, -q):
/// no line per dist; warnings, errors and the summaries, on stderr; with -q, errors only
pub struct Plain;

impl Sink for Plain {
    fn emit(&self, _job: u64, ev: &Event) {
        if let Some((text, error)) = main_cli_line(ev)
            && !text.is_empty()
            && (error || !errors_only())
        {
            above_line(|| print_to(&text, true));
        }
    }
}

enum JsonOut {
    Stdout,
    File(Mutex<std::fs::File>),
}

/// One JSON object per event and line: {"event": ..., "job": N, "ms": since start, ...}
pub struct Json {
    out: JsonOut,
}

impl Json {
    fn value(job: u64, ev: &Event) -> serde_json::Value {
        use serde_json::json;
        let mut v = match ev {
            Event::Resolving { module, via } => {
                let mut v = json!({"event": "resolving", "module": module, "via": via.kind()});
                match via {
                    Via::Pins(s) | Via::Mirror(s) => v["source"] = (*s).into(),
                    Via::File(p) => v["source"] = p.display().to_string().into(),
                    Via::MetaDB | Via::MetaCPAN => {}
                }
                v
            }
            Event::Resolved { module, dist, pathname, .. } => json!({"event": "resolved", "module": module, "dist": dist, "pathname": pathname}),
            Event::ResolveFailed { module } => json!({"event": "resolve_failed", "module": module}),
            Event::Satisfied { module, version, latest, .. } => json!({"event": "satisfied", "module": module, "version": version, "latest": latest}),
            Event::Working { module } => json!({"event": "working", "module": module}),
            Event::Started(step) => {
                let mut v = json!({"event": "started", "step": step.kind(), "subject": step.subject()});
                if let Step::Build { test, .. } = step {
                    v["test"] = (*test).into();
                }
                v
            }
            Event::Ended { step, result } => json!({"event": "ended", "step": step.map(|s| s.kind()), "subject": step.map(|s| s.subject()), "result": result}),
            Event::Failed { step, msg, log, .. } => json!({"event": "failed", "step": step.map(|s| s.kind()), "subject": step.map(|s| s.subject()), "message": msg, "log": log}),
            Event::UsingArtifact { dir } => json!({"event": "using_artifact", "dir": dir.display().to_string()}),
            Event::WaitingForBuild { dist } => json!({"event": "waiting_for_build", "dist": dist}),
            Event::Finished { dist, how } => {
                let (how, detail) = match how {
                    Done::Built => ("built", None),
                    Done::Installed(h) => ("installed", Some(*h)),
                    Done::Tested => ("tested", None),
                    Done::Prebuilt { into_lib: false } => ("prebuilt", None),
                    Done::Prebuilt { into_lib: true } => ("prebuilt_installed", None),
                };
                json!({"event": "finished", "dist": dist, "how": how, "detail": detail})
            }
            Event::Message { level, text } => {
                let level = match level {
                    Level::Diag { always: true } => "always",
                    Level::Diag { always: false } => "diag",
                    Level::Chat => "chat",
                    Level::Detail => "detail",
                };
                json!({"event": "message", "level": level, "text": text})
            }
            Event::Installed { n, into, kept, pure_perl, .. } => {
                let mut j = json!({"event": "installed", "count": n, "lib": into, "kept": kept});
                if *pure_perl {
                    j["pure_perl"] = true.into();
                }
                j
            }
            Event::Summary { dists, runtime, built, secs, changes, pure_perl } => {
                // an upgrade is the old version removed and the new one added; a dist from
                // git is "Foo 0.32 #COMMIT" (the full commit)
                let entry = |name: &str, v: &Option<String>, commit: &Option<String>| -> Option<String> {
                    let at = commit.as_ref().map(|c| format!(" #{c}")).unwrap_or_default();
                    Some(format!("{name} {}", v.as_ref()?).trim_end().to_string() + &at)
                };
                let added: Vec<String> = changes.iter().filter_map(|c| entry(&c.name, &c.new, &c.new_commit)).collect();
                let removed: Vec<String> = changes.iter().filter_map(|c| entry(&c.name, &c.old, &c.old_commit)).collect();
                let mut j = json!({"event": "summary", "dists": dists, "runtime": runtime, "built": built, "secs": (secs * 1000.0).round() / 1000.0, "added": added, "removed": removed});
                // the key is there only when on
                if *pure_perl {
                    j["pure_perl"] = true.into();
                }
                j
            }
            Event::RolledOut { into, dists, .. } => {
                let dists: Vec<serde_json::Value> = dists.iter().map(|(d, files)| json!({"dist": d, "files": files.len()})).collect();
                json!({"event": "rolled_out", "lib": into.display().to_string(), "dists": dists})
            }
            Event::Failures { failures, .. } => {
                let failures: Vec<serde_json::Value> = failures.iter().map(|(step, log)| json!({"step": step, "log": log})).collect();
                json!({"event": "failures", "failures": failures})
            }
        };
        v["job"] = job.into();
        v["ms"] = ((crate::trace::elapsed_ms() * 10.0).round() / 10.0).into();
        v
    }
}

impl Sink for Json {
    fn emit(&self, job: u64, ev: &Event) {
        let mut line = Json::value(job, ev).to_string();
        line.push('\n');
        match &self.out {
            JsonOut::Stdout => {
                let mut o = std::io::stdout().lock();
                let _ = o.write_all(line.as_bytes());
                let _ = o.flush();
            }
            JsonOut::File(f) => {
                let _ = f.lock().unwrap().write_all(line.as_bytes());
            }
        }
    }
}

/// Both renderers: the terminal's lines, and JSON into a file
struct Tee<A, B>(A, B);

impl<A: Sink, B: Sink> Sink for Tee<A, B> {
    fn emit(&self, job: u64, ev: &Event) {
        self.0.emit(job, ev);
        self.1.emit(job, ev);
    }
    fn finish(&self) {
        self.0.finish();
        self.1.finish();
    }
}

/// What a dist's job is doing, in the order the status line names them
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Build,
    Configure,
    Fetch,
    /// waiting for another process building the dist (named)
    Blocked,
    /// between steps: waiting for its dependencies or a build slot (not named)
    Waiting,
}

/// The status line's counts: every dist a job worked on, the ones done, and what the
/// others are doing
#[derive(Default)]
struct LiveState {
    /// the Live that owns the line (a new run takes it over)
    generation: u64,
    on: bool,
    /// the line is on the terminal
    shown: bool,
    /// changed since it was drawn
    dirty: bool,
    active: std::collections::BTreeMap<u64, (Phase, String)>,
    seen: std::collections::HashSet<u64>,
    ended: std::collections::HashSet<u64>,
    done: usize,
    built: usize,
    reused: usize,
    failed: usize,
}

/// "Foo-Bar-1.0" -> "Foo-Bar"; a URL or path -> its last part, the same way
fn short_name(s: &str) -> String {
    let base = s.trim_end_matches('/').rsplit('/').next().unwrap_or(s);
    let base = [".tar.gz", ".tgz", ".tar.bz2", ".zip", ".git"].iter().find_map(|x| base.strip_suffix(x)).unwrap_or(base);
    match base.rsplit_once('-') {
        Some((n, v)) if !n.is_empty() && (v.starts_with(|c: char| c.is_ascii_digit()) || v.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))) => n.to_string(),
        _ => base.to_string(),
    }
}

impl LiveState {
    /// Count an event in
    fn update(&mut self, job: u64, ev: &Event) {
        self.dirty = true;
        match ev {
            Event::Ended { .. } => {
                if let Some(a) = self.active.get_mut(&job) {
                    a.0 = Phase::Waiting;
                }
            }
            Event::Working { module } => {
                self.seen.insert(job);
                // a job that waited for another process's build, which didn't make the
                // artifact, builds it itself
                if self.active.get(&job).is_none_or(|(p, _)| *p == Phase::Blocked) {
                    self.active.insert(job, (Phase::Fetch, module.to_string()));
                }
            }
            Event::Started(step) => {
                if job == 0 {
                    return;
                }
                self.seen.insert(job);
                let (phase, name) = match step {
                    Step::Fetch(s) | Step::Clone(s) | Step::Checkout(s) => (Phase::Fetch, self.active.get(&job).map(|(_, n)| n.clone()).unwrap_or_else(|| short_name(s))),
                    Step::Configure(d) => (Phase::Configure, short_name(d)),
                    Step::Build { dist, .. } => (Phase::Build, short_name(dist)),
                };
                self.active.insert(job, (phase, name));
            }
            Event::UsingArtifact { .. } => {
                self.seen.insert(job);
            }
            Event::WaitingForBuild { dist } => {
                self.seen.insert(job);
                self.active.insert(job, (Phase::Blocked, format!("{} (waiting)", short_name(dist))));
            }
            Event::Failed { .. } => {
                self.active.remove(&job);
                if self.seen.contains(&job) && self.ended.insert(job) {
                    self.done += 1;
                    self.failed += 1;
                }
            }
            Event::Finished { how, .. } => {
                self.active.remove(&job);
                self.seen.insert(job);
                if self.ended.insert(job) {
                    self.done += 1;
                } else {
                    // it failed a step and went on (--force)
                    self.failed = self.failed.saturating_sub(1);
                }
                match how {
                    Done::Prebuilt { .. } => self.reused += 1,
                    _ => self.built += 1,
                }
            }
            _ => {}
        }
    }

    /// "Building 12/131 · Moose, DBI +3", at most `width - 1` characters (a full line would wrap)
    fn status(&self, width: usize) -> String {
        let total = self.seen.len().max(self.done);
        // no job running: resolving (before the first, after the last, between passes)
        let mut out = match self.active.values().map(|(p, _)| *p).min() {
            Some(Phase::Configure) => format!("Configuring {}/{total}", self.done),
            Some(Phase::Fetch) => format!("Downloading {}/{total}", self.done),
            Some(Phase::Blocked) => format!("Waiting {}/{total}", self.done),
            Some(_) => format!("Building {}/{total}", self.done),
            None if self.done < total => format!("Resolving {}/{total}", self.done),
            None => "Resolving".to_string(),
        };
        let max = width.saturating_sub(1);
        let mut names: Vec<(Phase, u64, &str)> = self.active.iter().filter(|(_, (p, _))| *p != Phase::Waiting).map(|(id, (p, n))| (*p, *id, n.as_str())).collect();
        names.sort();
        let mut shown = 0;
        for (i, (_, _, n)) in names.iter().enumerate() {
            let rest = names.len() - i - 1;
            let more = if rest > 0 { format!(" +{rest}") } else { String::new() };
            let next = format!("{out}{}{n}", if i == 0 { " · " } else { ", " });
            if next.chars().count() + more.len() > max {
                break;
            }
            out = next;
            shown += 1;
        }
        if shown < names.len() {
            out.push_str(&format!(" +{}", names.len() - shown));
        }
        out.chars().take(max).collect()
    }
}

static LIVE: Mutex<Option<LiveState>> = Mutex::new(None);

/// The threads writing to the terminal now (`unless_interrupted`), which a signal handler
/// waits out before it writes its own lines (`wait_for_writers_on_signal`)
static WRITING: AtomicUsize = AtomicUsize::new(0);

/// Run `f`, a write to the terminal, unless a signal is ending bead: what's said about the
/// steps it killed isn't news. Counted in WRITING before the check, so a handler that sets
/// the flag and then sees no writer knows none can start (both SeqCst)
fn unless_interrupted(f: impl FnOnce()) {
    WRITING.fetch_add(1, Ordering::SeqCst);
    if !crate::runner::interrupted() {
        f();
    }
    WRITING.fetch_sub(1, Ordering::SeqCst);
}

/// For a signal handler, after it set the interrupted flag: wait (up to 50ms; the signal may
/// have stopped a writer on this very thread) for a write in progress to end, so it doesn't
/// land after the handler's lines. Only nanosleep(2): async-signal-safe.
pub fn wait_for_writers_on_signal() {
    for _ in 0..50 {
        if WRITING.load(Ordering::SeqCst) == 0 {
            return;
        }
        crate::platform::sleep_1ms_raw();
    }
}

fn print_to(text: &str, stderr: bool) {
    unless_interrupted(|| {
        if stderr {
            let mut e = std::io::stderr();
            let _ = e.write_all(text.as_bytes());
            let _ = e.flush();
        } else {
            let mut o = std::io::stdout();
            let _ = o.write_all(text.as_bytes());
            let _ = o.flush();
        }
    });
}

/// The terminal's width (stderr), asked at each redraw (a resized window); else $COLUMNS, or 80
fn term_width() -> usize {
    if let Some(w) = crate::platform::terminal_width() {
        return w;
    }
    std::env::var("COLUMNS").ok().and_then(|c| c.parse().ok()).filter(|&c: &usize| c > 0).unwrap_or(80)
}

const CLEAR: &str = "\r\x1b[2K";

/// Print with `f` without tearing the status line: it's cleared first, and redrawn on the
/// next tick. For the rare direct prints while the engine runs.
pub fn above_line(f: impl FnOnce()) {
    let mut g = LIVE.lock().unwrap();
    if let Some(st) = g.as_mut().filter(|st| st.shown) {
        clear_line();
        st.shown = false;
        st.dirty = true;
    }
    f();
}

/// Take the status line off the terminal
fn clear_line() {
    // the signal handler cleared it, and says what it takes back where it was
    unless_interrupted(|| {
        let mut e = std::io::stderr();
        let _ = e.write_all(CLEAR.as_bytes());
        let _ = e.flush();
        LINE_ON_SCREEN.store(false, Ordering::Relaxed);
    });
}

/// The main CLI on a terminal, as uv shows an install: one status line on stderr,
/// redrawn in place a few times a second ("Building 12/131 · Moose, DBI"), cleared when the
/// run ends; the caller prints the summary. Warnings and errors print above the line, as
/// [`Plain`] prints them. The first draw waits a tick (80ms), so a quick run never shows
/// it. No colour.
pub struct Live {
    generation: u64,
}

impl Live {
    fn start() -> Live {
        LIVE_USED.store(true, Ordering::Relaxed);
        static GENERATION: AtomicU64 = AtomicU64::new(1);
        let generation = GENERATION.fetch_add(1, Ordering::Relaxed);
        *LIVE.lock().unwrap() = Some(LiveState { generation, on: true, ..Default::default() });
        static TICKER: std::sync::Once = std::sync::Once::new();
        TICKER.call_once(|| {
            std::thread::spawn(|| {
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    let mut g = LIVE.lock().unwrap();
                    if let Some(st) = g.as_mut().filter(|st| st.on && st.dirty) {
                        let line = format!("{CLEAR}{}", st.status(term_width()));
                        unless_interrupted(|| {
                            let mut e = std::io::stderr();
                            let _ = e.write_all(line.as_bytes());
                            let _ = e.flush();
                            st.shown = true;
                            st.dirty = false;
                            LINE_ON_SCREEN.store(true, Ordering::SeqCst);
                        });
                    }
                }
            });
        });
        Live { generation }
    }
}

impl Sink for Live {
    fn emit(&self, job: u64, ev: &Event) {
        if matches!(ev, Event::Installed { .. } | Event::Summary { .. } | Event::RolledOut { .. } | Event::Failures { .. }) {
            if let Some((text, _)) = main_cli_report_text(ev)
                && !text.is_empty()
            {
                above_line(|| print_to(&text, true));
            }
            return;
        }
        let mut g = LIVE.lock().unwrap();
        let Some(st) = g.as_mut().filter(|st| st.generation == self.generation) else { return };
        st.update(job, ev);
        let Some((text, _)) = main_cli_line(ev) else { return };
        if st.shown {
            clear_line();
            st.shown = false;
        }
        print_to(&text, true);
    }

    fn finish(&self) {
        let mut g = LIVE.lock().unwrap();
        if let Some(st) = g.as_mut().filter(|st| st.generation == self.generation) {
            if st.shown {
                clear_line();
            }
            st.on = false;
            st.shown = false;
        }
    }
}

/// The status line off for the rest of the run, cleared if it's on screen: an interactive
/// program (`bead lib look`'s shell) has the terminal now
pub fn stop_live_line() {
    let mut g = LIVE.lock().unwrap();
    if let Some(st) = g.as_mut() {
        if st.shown {
            clear_line();
        }
        st.on = false;
        st.shown = false;
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines() {
        let step = Step::Build { dist: "Foo-1.0".into(), test: true };
        let mut s = String::new();
        log_text(&Event::Started(&step), &mut s);
        log_text(&Event::Ended { step: Some(&step), result: "OK" }, &mut s);
        log_text(&Event::Failed { step: None, msg: "", always: false, log: None }, &mut s);
        log_text(&Event::Failed { step: None, msg: "oops", always: true, log: None }, &mut s);
        log_text(&Event::Finished { dist: "Foo-1.0", how: Done::Installed("installed Foo-1.0 (upgraded from 0.9)") }, &mut s);
        assert_eq!(s, "Building and testing Foo-1.0\n-> OK\n-> FAIL oops\nSuccessfully installed Foo-1.0 (upgraded from 0.9)\n");
    }

    #[test]
    fn live_counts() {
        let mut st = LiveState::default();
        assert_eq!(st.status(80), "Resolving");
        st.update(1, &Event::Working { module: "Moose" });
        let fetch = Step::Fetch("https://cpan.example/authors/id/E/ET/ETHER/Moose-2.2207.tar.gz".into());
        st.update(1, &Event::Started(&fetch));
        assert_eq!(st.status(80), "Downloading 0/1 · Moose");
        st.update(1, &Event::Ended { step: Some(&fetch), result: "OK" });
        let conf = Step::Configure("Moose-2.2207".into());
        st.update(1, &Event::Started(&conf));
        // a prebuilt artifact: reused, not built
        st.update(2, &Event::Working { module: "Try::Tiny" });
        st.update(2, &Event::UsingArtifact { dir: Path::new("/x/Try-Tiny-0.32") });
        assert_eq!(st.status(80), "Configuring 0/2 · Moose, Try::Tiny");
        st.update(2, &Event::Finished { dist: "Try-Tiny-0.32", how: Done::Prebuilt { into_lib: false } });
        st.update(1, &Event::Ended { step: Some(&conf), result: "OK" });
        // between steps (waiting for its requirements): counted, not named
        assert_eq!(st.status(80), "Building 1/2");
        let build = Step::Build { dist: "Moose-2.2207".into(), test: false };
        st.update(1, &Event::Started(&build));
        assert_eq!(st.status(80), "Building 1/2 · Moose");
        st.update(3, &Event::Working { module: "DBI" });
        st.update(3, &Event::Started(&Step::Configure("DBI-1.643".into())));
        assert_eq!(st.status(80), "Building 1/3 · Moose, DBI");
        let failed = Event::Failed { step: None, msg: "Configure failed for DBI-1.643.", always: true, log: None };
        st.update(3, &failed);
        st.update(1, &Event::Finished { dist: "Moose-2.2207", how: Done::Built });
        // nothing building any more: not "Building 3/3"
        assert_eq!(st.status(80), "Resolving");
        assert_eq!((st.done, st.built, st.reused, st.failed), (3, 1, 1, 1));
        // what prints above the line: warnings and errors, on stderr
        assert_eq!(main_cli_line(&failed), Some(("! Configure failed for DBI-1.643.\n".to_string(), true)));
        assert_eq!(main_cli_line(&Event::Message { level: Level::Chat, text: "chat\n" }), None);
        assert_eq!(main_cli_line(&Event::Message { level: Level::Detail, text: "==> Found dependencies: Foo\n" }), None);
        assert_eq!(main_cli_line(&Event::Message { level: Level::Diag { always: true }, text: "You have Foo\n" }), Some(("You have Foo\n".to_string(), false)));
        assert_eq!(main_cli_line(&Event::Finished { dist: "Moose-2.2207", how: Done::Built }), None);
    }

    #[test]
    fn live_waiting_for_another_build() {
        let mut st = LiveState::default();
        st.update(1, &Event::WaitingForBuild { dist: "Moose-2.2207" });
        assert_eq!(st.status(80), "Waiting 0/1 · Moose (waiting)");
        // the other process made the artifact
        st.update(1, &Event::UsingArtifact { dir: Path::new("/x/Moose-2.2207") });
        st.update(1, &Event::Finished { dist: "Moose-2.2207", how: Done::Prebuilt { into_lib: false } });
        assert_eq!((st.done, st.reused), (1, 1));
        // or it didn't: this one builds it
        st.update(2, &Event::WaitingForBuild { dist: "DBI-1.643" });
        st.update(2, &Event::Working { module: "DBI" });
        assert_eq!(st.status(80), "Downloading 1/2 · DBI");
    }

    #[test]
    fn live_line_fits() {
        let mut st = LiveState::default();
        for (i, m) in ["Moose", "DBI", "Plack", "HTTP-Message", "Try-Tiny"].iter().enumerate() {
            let id = i as u64 + 1;
            st.update(id, &Event::Working { module: m });
            st.update(id, &Event::Started(&Step::Build { dist: format!("{m}-1.0"), test: false }));
        }
        assert_eq!(st.status(200), "Building 0/5 · Moose, DBI, Plack, HTTP-Message, Try-Tiny");
        assert_eq!(st.status(36), "Building 0/5 · Moose, DBI, Plack +2");
        // names go before the counts; nothing wraps a narrow terminal
        assert_eq!(st.status(20), "Building 0/5 +5");
        assert!(st.status(10).chars().count() <= 9);
        assert_eq!(short_name("Foo-Bar-v1.2.3"), "Foo-Bar");
        assert_eq!(short_name("https://github.com/me/foo-bar.git"), "foo-bar");
        assert_eq!(short_name("/tmp/Plack-1.0057.tar.gz"), "Plack");
    }

    fn change(name: &str, old: Option<&str>, new: Option<&str>, direct: bool) -> Change {
        Change { name: name.into(), old: old.map(String::from), new: new.map(String::from), direct, old_commit: None, new_commit: None, feature: None }
    }

    #[test]
    fn summaries() {
        let summary = |dists, built, secs| {
            let ev = Event::Summary { dists, runtime: 3, built, secs, changes: &[], pure_perl: false };
            main_cli_report_text(&ev).unwrap().0
        };
        assert_eq!(summary(131, 131, 4.02), "Installed 131 dists in 4.02s (built 131)\n");
        assert_eq!(summary(36, 7, 1.1), "Installed 36 dists in 1.10s (built 7, reused 29)\n");
        assert_eq!(summary(1, 0, 0.017), "Up to date (1 dist)\n");
        // a dist built twice (a second pass) isn't counted past the total
        assert_eq!(summary(2, 3, 1.0), "Installed 2 dists in 1.00s (built 2)\n");
        let changes = [change("Plack", None, Some("1.0057"), true), change("URI", Some("5.30"), Some("5.40"), false), change("Foo", Some("1.0"), None, false)];
        let ev = Event::Summary { dists: 1, runtime: 1, built: 0, secs: 0.5, changes: &changes, pure_perl: false };
        assert_eq!(main_cli_report_text(&ev).unwrap().0, "Installed 1 dist in 500ms (all reused)\n + Plack 1.0057\n ~ URI 5.30 -> 5.40\n - Foo 1.0\n");
        // a no-op
        let noop = Event::Summary { dists: 35, runtime: 30, built: 0, secs: 0.039, changes: &[], pure_perl: false };
        assert_eq!(main_cli_report_text(&noop).unwrap().0, "Up to date (35 dists)\n");
        // a pure-Perl install says so
        let pp = Event::Summary { dists: 35, runtime: 30, built: 0, secs: 0.039, changes: &[], pure_perl: true };
        assert_eq!(main_cli_report_text(&pp).unwrap().0, "Up to date (35 dists, pure-Perl)\n");
        let pp = Event::Summary { dists: 36, runtime: 3, built: 7, secs: 1.1, changes: &[], pure_perl: true };
        assert_eq!(main_cli_report_text(&pp).unwrap().0, "Installed 36 dists in 1.10s (built 7, reused 29, pure-Perl)\n");
        assert_eq!(report_text(&noop, false).unwrap().0, "Installed 35 dists in 39ms (all reused)\n", "the front ends keep theirs");
        let v = Json::value(0, &ev);
        assert_eq!(v["added"], serde_json::json!(["Plack 1.0057", "URI 5.40"]));
        assert_eq!(v["removed"], serde_json::json!(["URI 5.30", "Foo 1.0"]));
        // pure-Perl is in the JSON only when on
        assert!(v.get("pure_perl").is_none());
        assert_eq!(Json::value(0, &pp)["pure_perl"], true);
        assert!(Json::value(0, &Event::Installed { n: 1, into: "/x/l", kept: 0, perl: None, pure_perl: false }).get("pure_perl").is_none());
        assert_eq!(Json::value(0, &Event::Installed { n: 1, into: "/x/l", kept: 0, perl: None, pure_perl: true })["pure_perl"], true);
        // a dist from git that moved to another commit
        let (c1, c2) = ("3f2a9c1".to_string() + &"0".repeat(33), "8b0e7d2".to_string() + &"1".repeat(33));
        let git = |old: &str, new: &str| Change { old_commit: Some(c1.clone()), new_commit: Some(c2.clone()), ..change("Try-Tiny", Some(old), Some(new), true) };
        assert_eq!(git("0.32", "0.32").line(), " ~ Try-Tiny 0.32: 3f2a9c1 -> 8b0e7d2");
        assert_eq!(git("0.32", "0.33").line(), " ~ Try-Tiny 0.32 -> 0.33 (3f2a9c1 -> 8b0e7d2)");
        assert_eq!(git("", "").line(), " ~ Try-Tiny: 3f2a9c1 -> 8b0e7d2");
        assert_eq!(Change { old_commit: None, ..git("0.32", "0.32") }.line(), " ~ Try-Tiny 0.32: git 8b0e7d2");
        assert_eq!(Change { old_commit: Some(c2.clone()), ..git("0.32", "0.33") }.line(), " ~ Try-Tiny 0.32 -> 0.33");
        // pinned for a feature the install didn't select
        let json = Change { feature: Some("json".into()), ..change("Cpanel-JSON-XS", None, Some("4.86"), false) };
        assert_eq!(json.line(), " + Cpanel-JSON-XS 4.86 (feature json, not selected)");
        assert_eq!(Change { new: None, old: Some("4.86".into()), ..json }.line(), " - Cpanel-JSON-XS 4.86");
        let gits = [git("0.32", "0.32")];
        let v = Json::value(0, &Event::Summary { dists: 1, runtime: 1, built: 1, secs: 0.5, changes: &gits, pure_perl: false });
        assert_eq!(v["added"], serde_json::json!([format!("Try-Tiny 0.32 #{c2}")]));
        assert_eq!(v["removed"], serde_json::json!([format!("Try-Tiny 0.32 #{c1}")]));
        // many: the cpanfile's own, and a count
        let many: Vec<Change> = (0..12).map(|i| change(&format!("D{i:02}"), None, Some("1"), i == 3 || i == 7)).collect();
        assert_eq!(change_lines(&many, false), " + D03 1\n + D07 1\n … and 10 more\n");
        assert_eq!(change_lines(&many, true).lines().count(), 12);
        assert_eq!(change_lines(&many[..10], false).lines().count(), 10);
        assert_eq!(report_text(&Event::Installed { n: 1, into: "/x/local", kept: 2, perl: None, pure_perl: false }, false), None);
        assert_eq!(main_cli_report_text(&Event::Installed { n: 2, into: "/x/local", kept: 0, perl: None, pure_perl: false }), Some(("Installed 2 dists into /x/local\n".to_string(), false)));
        assert_eq!(main_cli_report_text(&Event::Installed { n: 1, into: "/x/l", kept: 0, perl: Some("5.40.0"), pure_perl: false }).unwrap().0, "Installed 1 dist into /x/l (perl 5.40.0)\n");
        assert_eq!(main_cli_report_text(&Event::Installed { n: 1, into: "/x/l", kept: 0, perl: Some("5.40.0"), pure_perl: true }).unwrap().0, "Installed 1 dist into /x/l (perl 5.40.0, pure-Perl)\n");
        assert_eq!(main_cli_report_text(&Event::Installed { n: 2, into: "/x/l", kept: 0, perl: None, pure_perl: true }).unwrap().0, "Installed 2 dists into /x/l (pure-Perl)\n");
        let dists = [("Foo-1.0".to_string(), vec![std::path::PathBuf::from("lib/perl5/Foo.pm")])];
        let ev = Event::RolledOut { into: Path::new("/x/local"), dists: &dists, lines: RolloutLines::Each };
        assert_eq!(report_text(&ev, true).unwrap().0, format!("Installing Foo-1.0 to /x/local\nInstalling {}\n", Path::new("/x/local").join("lib/perl5/Foo.pm").display()));
        #[cfg(unix)]
        assert_eq!(report_text(&ev, true).unwrap().0, "Installing Foo-1.0 to /x/local\nInstalling /x/local/lib/perl5/Foo.pm\n");
        let ev = Event::RolledOut { into: Path::new("/x/local"), dists: &dists, lines: RolloutLines::Count };
        assert_eq!(main_cli_report_text(&ev).unwrap().0, "Copied 1 dist into /x/local\n");
        let failures = [("Building Foo-1.0".to_string(), "make\nError 1\n".to_string())];
        let ev = Event::Failures { failures: &failures, tails: true, hint: false };
        assert_eq!(report_text(&ev, false).unwrap().0, "---> Building Foo-1.0 failed. The end of its build log:\n  | make\n  | Error 1\n");
        assert_eq!(Json::value(0, &ev)["failures"][0]["step"], "Building Foo-1.0");
        let failures = [("Installing the dependencies failed: Bar failed".to_string(), "make\n".to_string())];
        let ev = Event::Failures { failures: &failures, tails: true, hint: false };
        assert_eq!(report_text(&ev, false).unwrap().0, "---> Installing the dependencies failed: Bar failed. The end of its build log:\n  | make\n");
        // the main CLI's: a plain line
        assert_eq!(main_cli_report_text(&ev).unwrap().0, "Installing the dependencies failed: Bar failed. The end of its build log:\n  | make\n");
        // the hint: the front ends', and the main CLI's with -v only
        let ev = Event::Failures { failures: &failures, tails: false, hint: true };
        assert!(report_text(&ev, false).unwrap().0.contains("BEAD_DISABLE=all"));
        assert_eq!(main_cli_report_text(&ev).unwrap().0, "");
        // a build macOS's hardened runtime stopped: the main CLI says to use another perl
        let failures = [("Building Term-ReadKey-2.38".to_string(), "Can't load 'blib/arch/auto/Term/ReadKey/ReadKey.bundle' for module Term::ReadKey: dlopen(blib/arch/auto/Term/ReadKey/ReadKey.bundle, 0x0001): tried: 'blib/arch/auto/Term/ReadKey/ReadKey.bundle' (relative path not allowed in hardened program)\n".to_string())];
        assert!(hardened_hint(&failures).is_some_and(|h| h.contains("bead perl install")));
        let ev = Event::Failures { failures: &failures, tails: false, hint: false };
        assert!(main_cli_report_text(&ev).unwrap().0.contains("macOS's /usr/bin/perl can't load"));
        assert!(!report_text(&ev, false).unwrap().0.contains("bead perl install"), "the front ends keep their tools' output");
        assert_eq!(hardened_hint(&[("Building Foo-1.0".to_string(), "make\nError 1\n".to_string())]), None);
    }

    #[test]
    fn colors_and_paths() {
        // SAFETY: tests that touch these variables run in this one test
        unsafe {
            std::env::remove_var("CLICOLOR_FORCE");
            std::env::set_var("TERM", "xterm");
            std::env::set_var("NO_COLOR", "");
            std::env::remove_var("CLICOLOR");
        }
        assert!(color_ok(true), "an empty NO_COLOR doesn't count");
        assert!(!color_ok(false));
        unsafe { std::env::set_var("NO_COLOR", "1") };
        assert!(!color_ok(true));
        unsafe {
            std::env::remove_var("NO_COLOR");
            std::env::set_var("CLICOLOR", "0");
        }
        assert!(!color_ok(true));
        unsafe {
            std::env::remove_var("CLICOLOR");
            std::env::set_var("TERM", "dumb");
        }
        assert!(!color_ok(true));
        unsafe { std::env::set_var("CLICOLOR_FORCE", "1") };
        assert!(color_ok(false));
        unsafe { std::env::remove_var("CLICOLOR_FORCE") };
        // (Windows has no HOME until bead's main sets it)
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/me".into());
        let tilde = |p: &str| tilde_under(p, Some(home.clone()));
        #[cfg(unix)]
        assert_eq!(super::tilde(&format!("{home}/perl5")), "~/perl5");
        assert_eq!(tilde(&format!("{home}/perl5")), "~/perl5");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(tilde(&format!("{home}{sep}perl5")), format!("~{sep}perl5"));
        assert_eq!(tilde(&home), "~");
        assert_eq!(tilde(&format!("{home}x/perl5")), format!("{home}x/perl5"));
        assert_eq!(tilde("/opt/perl5"), "/opt/perl5");
    }

    #[test]
    fn json_shape() {
        let step = Step::Configure("Foo-1.0".into());
        let v = Json::value(3, &Event::Ended { step: Some(&step), result: "N/A" });
        assert_eq!(v["event"], "ended");
        assert_eq!(v["step"], "configure");
        assert_eq!(v["subject"], "Foo-1.0");
        assert_eq!(v["result"], "N/A");
        assert_eq!(v["job"], 3);
    }
}
