//! Output: cpanm-style progress lines on the terminal, and the full build.log.
//!
//! Jobs run in parallel, so each job keeps its own "in progress" line and prints it
//! whole ("Configuring Foo-1.0 ... OK") when the step ends. Command output goes into
//! build.log one command at a time, so a command's output is never interleaved.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

static FAILURES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The failed steps so far: (what was being done, command and output tail).
pub fn take_failures() -> Vec<(String, String)> {
    std::mem::take(&mut *FAILURES.lock().unwrap())
}

/// Print the failed steps' log tails to stderr: when BEAD_BUILD_LOG_ON_FAILURE is 1, or
/// by default when stderr isn't a terminal (CI) and it isn't 0. `force` overrides both.
pub fn print_failures(force: Option<bool>) {
    let env = std::env::var("BEAD_BUILD_LOG_ON_FAILURE").ok();
    let show = force.unwrap_or_else(|| match env.as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => !std::io::IsTerminal::is_terminal(&std::io::stderr()),
    });
    let mut failures = take_failures();
    // a second resolve pass builds a failed dist again: its tail was shown already
    {
        // by step: the second pass's tail differs in its work dir
        static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut shown = SHOWN.lock().unwrap();
        failures.retain(|(step, _)| {
            let new = !shown.contains(step);
            if new {
                shown.push(step.clone());
            }
            new
        });
    }
    if show {
        for (step, tail) in &failures {
            eprintln!("---> {step} failed. The end of its build log:");
            for l in tail.lines() {
                eprintln!("  | {l}");
            }
        }
    }
    if !failures.is_empty() && std::env::var("BEAD_DISABLE").unwrap_or_default().is_empty() {
        eprintln!("! If cpanm builds it, try again with BEAD_DISABLE=all (bead's build shortcuts off), then with -j1;");
        eprintln!("! which one fixes it tells what to report.");
    }
}

/// `bead install -q`: print errors only (cpanm's -q still prints what it installed)
pub static ERRORS_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Logger {
    pub path: PathBuf,
    file: Mutex<File>,
    pub quiet: bool,
    pub verbose: bool,
    term: Mutex<()>,
}

impl Logger {
    pub fn new(path: &Path, quiet: bool, verbose: bool) -> std::io::Result<Logger> {
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(path)?;
        Ok(Logger { path: path.to_path_buf(), file: Mutex::new(file), quiet, verbose, term: Mutex::new(()) })
    }

    pub fn log(&self, msg: &str) {
        let mut f = self.file.lock().unwrap();
        let _ = f.write_all(msg.as_bytes());
    }

    pub fn log_bytes(&self, b: &[u8]) {
        let mut f = self.file.lock().unwrap();
        let _ = f.write_all(b);
    }

    fn out(&self, msg: &str, always: bool, error: bool) {
        if !error && ERRORS_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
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

    pub fn diag(&self, msg: &str, always: bool) {
        self.out(msg, always, false);
        self.log(msg);
    }

    pub fn chat(&self, msg: &str) {
        if self.verbose {
            self.out(msg, true, true);
        }
        self.log(msg);
    }
}

/// Per-job progress state, so a job's "Doing X ... OK" line stays together.
pub struct Job<'a> {
    pub log: &'a Logger,
    progress: Option<String>,
    /// artifacts this job's build sees (its dependencies' closures), without a staging lib
    pub closure: Vec<std::path::PathBuf>,
    /// module -> the artifact this job's dependency on it resolved to (the graph's edges)
    pub providers: Vec<(String, std::path::PathBuf)>,
    /// the cpanfile's build options for this dist (PER-73): added to Makefile.PL/Build.PL,
    /// and set for every step
    pub configure_args: Option<String>,
    pub build_env: Vec<(String, String)>,
}

impl<'a> Job<'a> {
    pub fn new(log: &'a Logger) -> Job<'a> {
        Job { log, progress: None, closure: vec![], providers: vec![], configure_args: None, build_env: vec![] }
    }

    pub fn diag(&mut self, msg: &str, always: bool) {
        self.log.diag(msg, always);
    }

    pub fn chat(&mut self, msg: &str) {
        self.log.chat(msg);
    }

    pub fn progress(&mut self, msg: &str) {
        let msg = msg.trim_end_matches('\n');
        self.log.log(&format!("{msg}\n"));
        if self.log.verbose {
            self.log.out(&format!("{msg} ... "), false, false);
            self.progress = Some(String::new());
        } else {
            self.progress = Some(msg.to_string());
        }
    }

    pub fn ok(&mut self, msg: &str) {
        let msg = if msg.is_empty() { "OK" } else { msg.trim_end_matches('\n') };
        if let Some(p) = self.progress.take() {
            if p.is_empty() {
                self.log.out(&format!("{msg}\n"), false, false);
            } else {
                self.log.out(&format!("{p} ... {msg}\n"), false, false);
            }
        }
        self.log.log(&format!("-> {msg}\n"));
    }

    /// A step that failed without failing the job (configure, which cpanm reports as N/A):
    /// its output tail goes in the failure list under `step`
    pub fn record_failure(&mut self, step: &str) {
        if let Some(tail) = crate::runner::take_last_failure() {
            FAILURES.lock().unwrap().push((step.to_string(), tail));
        }
    }

    pub fn fail(&mut self, msg: &str, always: bool) {
        if let Some(tail) = crate::runner::take_last_failure() {
            let step = self.progress.clone().filter(|p| !p.is_empty()).unwrap_or_else(|| msg.trim_end().to_string());
            FAILURES.lock().unwrap().push((step, tail));
        }
        if let Some(p) = self.progress.take() {
            if p.is_empty() {
                self.log.out("FAIL\n", false, false);
            } else {
                self.log.out(&format!("{p} ... FAIL\n"), false, false);
            }
        }
        let msg = msg.trim_end_matches('\n');
        if !msg.is_empty() {
            self.log.out(&format!("! {msg}\n"), always, true);
            self.log.log(&format!("-> FAIL {msg}\n"));
        }
    }
}

/// Hide passwords in URLs: http://user:secret@host -> http://user:*****@host
pub fn mask_uri_passwords(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        rest = &rest[i + 3..];
        let end = rest.find(|c: char| c == '/' || c.is_whitespace()).unwrap_or(rest.len());
        let authority = &rest[..end];
        if let Some(at) = authority.rfind('@') {
            let userinfo = &authority[..at];
            if let Some(colon) = userinfo.find(':') {
                out.push_str(&userinfo[..colon + 1]);
                out.push_str("*****");
                out.push_str(&authority[at..]);
                rest = &rest[end..];
                continue;
            }
        }
        out.push_str(authority);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}
