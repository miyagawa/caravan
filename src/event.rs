//! What the engine reports while it works, as typed events, and the renderers that turn
//! them into output.
//!
//! The engine doesn't print. A job emits [`Event`]s through its [`Logger`](crate::log::Logger),
//! which writes each one to build.log (always cpanm's text, whatever the terminal shows)
//! and hands it to the logger's [`Sink`]:
//!
//! - [`Cpanm`]: cpanm's terminal lines ("Configuring Foo-1.0 ... OK", "! ..."), which the
//!   cpanm, cpm, Carmel and Carton front ends and bead's own commands all print today;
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
}

/// A job's id in the events: 0 is the engine itself, outside any job
pub fn next_job_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The renderer for a logger: BEAD_EVENTS picks JSON, else cpanm's lines
pub fn sink(quiet: bool, verbose: bool) -> Box<dyn Sink> {
    let cpanm = Cpanm { quiet, verbose, term: Mutex::new(()) };
    match std::env::var("BEAD_EVENTS").ok().as_deref() {
        Some("json") => Box::new(Json { out: JsonOut::Stdout }),
        Some(spec) if spec.starts_with("json:") => {
            match std::fs::OpenOptions::new().create(true).append(true).open(&spec[5..]) {
                Ok(f) => Box::new(Tee(cpanm, Json { out: JsonOut::File(Mutex::new(f)) })),
                Err(e) => {
                    eprintln!("! BEAD_EVENTS: {}: {e}", &spec[5..]);
                    Box::new(cpanm)
                }
            }
        }
        _ => Box::new(cpanm),
    }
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
