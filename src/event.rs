//! What the engine reports while it works, as typed events, and the renderers that turn
//! them into output.
//!
//! The engine doesn't print. A job emits [`Event`]s through its [`Logger`](crate::log::Logger),
//! which writes each one to build.log (always cpanm's text, whatever the terminal shows)
//! and hands it to the logger's [`Sink`]:
//!
//! - [`Cpanm`]: cpanm's terminal lines ("Configuring Foo-1.0 ... OK", "! ..."), which the
//!   cpanm, cpm, Carmel and Carton front ends print, and bead's own commands with -v or
//!   when stderr isn't a terminal;
//! - [`Live`]: bead's own commands on a terminal: one status line redrawn in place
//!   ("Building 12/131 · Moose, DBI"), cleared when the run ends;
//! - [`Json`]: one JSON object per line, for tests (`BEAD_EVENTS=json` on stdout in place
//!   of the terminal lines, or `BEAD_EVENTS=json:FILE` appended to FILE next to them).
//!
//! The renderer is chosen once per logger, so the cost per event is one virtual call; a
//! JSON object is only built when JSON is on.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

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
}

#[derive(Debug)]
pub enum Event<'a> {
    /// a requirement resolved to a dist (nothing on cpanm's terminal)
    Resolved { module: &'a str, dist: &'a str, pathname: Option<&'a str> },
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
    Finished { dist: &'a str, how: Done<'a> },
    /// any other line, in cpanm's words
    Message { level: Level, text: &'a str },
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

/// The renderer for a logger: BEAD_EVENTS picks JSON, else cpanm's lines, or for bead's
/// own commands (`live`) the status line when `live_wanted`
pub fn sink(quiet: bool, verbose: bool, live: bool) -> Box<dyn Sink> {
    let term: Box<dyn Sink> = if live && live_wanted(verbose) { Box::new(Live::start()) } else { Box::new(Cpanm { quiet, verbose, term: Mutex::new(()) }) };
    match std::env::var("BEAD_EVENTS").ok().as_deref() {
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
    }
}

/// Set once the status line has been shown: the step lines it replaces aren't on screen,
/// so a failure's log tail is printed by default ([`crate::log::print_failures`])
pub static LIVE_USED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether bead's own commands show the status line ([`Live`]) rather than cpanm's lines:
/// on a terminal (stderr), without -v, -q or BEAD_EVENTS=json, and not with TERM=dumb
pub fn live_wanted(verbose: bool) -> bool {
    !verbose
        && !ERRORS_ONLY.load(Ordering::Relaxed)
        && std::io::IsTerminal::is_terminal(&std::io::stderr())
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
        && std::env::var("BEAD_EVENTS").map_or(true, |e| e != "json")
}

/// An event's build.log text (cpanm's words), whatever the terminal shows
pub fn log_text(ev: &Event, out: &mut String) {
    match ev {
        Event::Resolved { .. } => {}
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
        Event::Finished { dist, how } => out.push_str(&finished_text(dist, *how)),
        Event::Message { text, .. } => out.push_str(text),
    }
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

/// `bead install -q`: print errors only (cpanm's -q still prints what it installed)
pub static ERRORS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// cpanm's terminal output. Jobs run in parallel, so a step's line is printed whole when
/// the step ends ("Configuring Foo-1.0 ... OK"); with --verbose, when it starts ("... ")
/// and its result after the command's own output.
pub struct Cpanm {
    pub quiet: bool,
    pub verbose: bool,
    term: Mutex<()>,
}

impl Cpanm {
    fn out(&self, msg: &str, always: bool, error: bool) {
        if !error && ERRORS_ONLY.load(Ordering::Relaxed) {
            return;
        }
        if always || self.verbose || !self.quiet {
            let _g = self.term.lock().unwrap();
            if error {
                let mut e = std::io::stderr();
                let _ = e.write_all(msg.as_bytes());
                let _ = e.flush();
            } else {
                let mut o = std::io::stdout();
                let _ = o.write_all(msg.as_bytes());
                let _ = o.flush();
            }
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
        }
    }
}

impl Sink for Cpanm {
    fn emit(&self, _job: u64, ev: &Event) {
        match ev {
            Event::Resolved { .. } => {}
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
            Event::Finished { dist, how } => self.message(Level::Diag { always: true }, &finished_text(dist, *how)),
            Event::Message { level, text } => self.message(*level, text),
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
            Event::Resolved { module, dist, pathname } => json!({"event": "resolved", "module": module, "dist": dist, "pathname": pathname}),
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
                };
                json!({"event": "message", "level": level, "text": text})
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

/// Both renderers: cpanm's lines on the terminal, JSON into a file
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
    /// Count an event in; what to print above the status line (on stderr if `.1`)
    fn update(&mut self, job: u64, ev: &Event) -> Option<(String, bool)> {
        self.dirty = true;
        match ev {
            Event::Resolved { .. } => None,
            Event::Ended { .. } => {
                if let Some(a) = self.active.get_mut(&job) {
                    a.0 = Phase::Waiting;
                }
                None
            }
            Event::Working { module } => {
                self.seen.insert(job);
                self.active.entry(job).or_insert((Phase::Fetch, module.to_string()));
                None
            }
            Event::Started(step) => {
                if job == 0 {
                    return None;
                }
                self.seen.insert(job);
                let (phase, name) = match step {
                    Step::Fetch(s) | Step::Clone(s) | Step::Checkout(s) => (Phase::Fetch, self.active.get(&job).map(|(_, n)| n.clone()).unwrap_or_else(|| short_name(s))),
                    Step::Configure(d) => (Phase::Configure, short_name(d)),
                    Step::Build { dist, .. } => (Phase::Build, short_name(dist)),
                };
                self.active.insert(job, (phase, name));
                None
            }
            Event::UsingArtifact { .. } => {
                self.seen.insert(job);
                None
            }
            Event::Failed { msg, always, .. } => {
                self.active.remove(&job);
                if self.seen.contains(&job) && self.ended.insert(job) {
                    self.done += 1;
                    self.failed += 1;
                }
                (*always && !msg.is_empty()).then(|| (format!("! {msg}\n"), true))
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
                None
            }
            Event::Message { level: Level::Diag { always: true }, text } => Some((text.to_string(), false)),
            Event::Message { .. } => None,
        }
    }

    /// "Building 12/131 · Moose, DBI +3", at most `width - 1` characters (a full line would wrap)
    fn status(&self, width: usize) -> String {
        let total = self.seen.len().max(self.done);
        let verb = match self.active.values().map(|(p, _)| *p).min() {
            Some(Phase::Configure) => "Configuring",
            Some(Phase::Fetch) => "Downloading",
            None if total == 0 => "Resolving",
            _ => "Building",
        };
        let max = width.saturating_sub(1).max(20);
        let mut out = format!("{verb} {}/{total}", self.done);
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

/// The terminal's width (stderr), or 80
fn term_width() -> usize {
    // SAFETY: TIOCGWINSZ fills a winsize, which is plain data
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(2, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 { ws.ws_col as usize } else { 80 }
}

const CLEAR: &str = "\r\x1b[2K";

/// Print with `f` without tearing the status line: it's cleared first, and redrawn on the
/// next tick. For the rare direct prints while the engine runs.
pub fn above_line(f: impl FnOnce()) {
    let mut g = LIVE.lock().unwrap();
    if let Some(st) = g.as_mut().filter(|st| st.shown) {
        let mut e = std::io::stderr();
        let _ = e.write_all(CLEAR.as_bytes());
        let _ = e.flush();
        st.shown = false;
        st.dirty = true;
    }
    f();
}

/// bead's own commands on a terminal, as uv shows an install: one status line on stderr,
/// redrawn in place a few times a second ("Building 12/131 · Moose, DBI"), cleared when the
/// run ends; the caller prints the summary. Failures and the messages cpanm prints even
/// with -q still print, above the line. No colour.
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
                        let mut e = std::io::stderr();
                        let _ = e.write_all(line.as_bytes());
                        let _ = e.flush();
                        st.shown = true;
                        st.dirty = false;
                    }
                }
            });
        });
        Live { generation }
    }
}

impl Sink for Live {
    fn emit(&self, job: u64, ev: &Event) {
        let mut g = LIVE.lock().unwrap();
        let Some(st) = g.as_mut().filter(|st| st.generation == self.generation) else { return };
        let Some((text, to_stderr)) = st.update(job, ev) else { return };
        if st.shown {
            let mut e = std::io::stderr();
            let _ = e.write_all(CLEAR.as_bytes());
            let _ = e.flush();
            st.shown = false;
        }
        if to_stderr {
            let mut e = std::io::stderr();
            let _ = e.write_all(text.as_bytes());
            let _ = e.flush();
        } else {
            let mut o = std::io::stdout();
            let _ = o.write_all(text.as_bytes());
            let _ = o.flush();
        }
    }

    fn finish(&self) {
        let mut g = LIVE.lock().unwrap();
        if let Some(st) = g.as_mut().filter(|st| st.generation == self.generation) {
            if st.shown {
                let mut e = std::io::stderr();
                let _ = e.write_all(CLEAR.as_bytes());
                let _ = e.flush();
            }
            st.on = false;
            st.shown = false;
        }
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
        assert_eq!(st.status(80), "Resolving 0/0");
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
        // what cpanm prints even with -q still prints, above the line
        let shown = st.update(3, &Event::Failed { step: None, msg: "Configure failed for DBI-1.643.", always: true, log: None });
        assert_eq!(shown, Some(("! Configure failed for DBI-1.643.\n".to_string(), true)));
        assert_eq!(st.update(1, &Event::Message { level: Level::Chat, text: "chat\n" }), None);
        assert_eq!(st.update(1, &Event::Message { level: Level::Diag { always: true }, text: "You have Foo\n" }), Some(("You have Foo\n".to_string(), false)));
        st.update(1, &Event::Finished { dist: "Moose-2.2207", how: Done::Built });
        assert_eq!(st.status(80), "Building 3/3");
        assert_eq!((st.done, st.built, st.reused, st.failed), (3, 1, 1, 1));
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
        assert!(st.status(10).chars().count() <= 20);
        assert_eq!(short_name("Foo-Bar-v1.2.3"), "Foo-Bar");
        assert_eq!(short_name("https://github.com/me/foo-bar.git"), "foo-bar");
        assert_eq!(short_name("/tmp/Plack-1.0057.tar.gz"), "Plack");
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
