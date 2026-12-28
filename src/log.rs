//! The build logs and the jobs' events. A run has a build.log of its own, with its header
//! and every job's events (the run's timeline), and each dist it builds has a log of its own
//! beside it (`DistLog`, `Foo-1.0.log`): that dist's events and the output of its commands,
//! nothing of another dist's. A job's events go through its Logger: their text into
//! build.log, and into the dist's log while one of its steps runs (`DistScope`), and to the
//! renderer (src/event.rs) for the terminal. A command's output goes into the dist's log
//! (build.log, outside a dist's step) as it arrives, whole lines at a time (runner.rs), so
//! what a step printed is there even when the step never closes its output.

use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::event::{Event, Failure, Level, Sink, Step};

static FAILURES: Mutex<Vec<Failure>> = Mutex::new(Vec::new());

/// The failed steps so far: what was being done, the command and its output's tail, and
/// the log it's in.
pub fn take_failures() -> Vec<Failure> {
    std::mem::take(&mut *FAILURES.lock().unwrap())
}

/// Which file a dist's build log is (`Foo-1.0.log` in the run's log directory), and for
/// which source: what a job keeps between its steps. The file is open only while one of
/// its steps runs (`DistScope`), so a run's parked tasks hold no file handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DistLogFile {
    /// the dist (`Foo-1.0`)
    pub name: String,
    /// what it's built from (`Engine::open_dist_log`): one log for each source
    pub key: String,
    pub path: PathBuf,
}

/// A dist's build log, open: appended to, as the run may build the dist again
pub struct DistLog {
    pub name: String,
    pub path: PathBuf,
    file: Arc<Mutex<File>>,
}

impl DistLog {
    fn open(f: &DistLogFile) -> std::io::Result<DistLog> {
        let file = OpenOptions::new().create(true).append(true).open(&f.path)?;
        Ok(DistLog { name: f.name.clone(), path: f.path.clone(), file: Arc::new(Mutex::new(file)) })
    }
}

thread_local! {
    /// The log of the dist whose step this thread runs
    static DIST: RefCell<Option<Arc<DistLog>>> = const { RefCell::new(None) };
}

/// While it lives, this thread's output and events go into `log` (a dist's step), opened
/// for it; dropped, what was current before is again
pub struct DistScope(Option<Arc<DistLog>>);

impl DistScope {
    pub fn enter(log: Option<&DistLogFile>) -> DistScope {
        DistScope(DIST.replace(log.and_then(|f| DistLog::open(f).ok().map(Arc::new))))
    }
}

impl Drop for DistScope {
    fn drop(&mut self) {
        DIST.set(self.0.take());
    }
}

/// The dist log this thread writes into from now on, until the step's `DistScope` ends:
/// `log` opened, or none
pub fn set_dist_log(log: Option<&DistLogFile>) -> std::io::Result<()> {
    let open = log.map(DistLog::open).transpose()?;
    DIST.set(open.map(Arc::new));
    Ok(())
}

fn current_dist() -> Option<Arc<DistLog>> {
    DIST.with_borrow(|d| d.clone())
}

/// Report the failed steps at the end of a run (event::Event::Failures): their log tails when
/// CARAVAN_SHOW_LOGS is 1 (0 hides them), or by default when stderr isn't a terminal (CI) or the
/// status line replaced the step lines, and it isn't 0. `force` overrides both.
pub fn print_failures(force: Option<bool>, settings: &crate::settings::Settings) {
    let tails = force.or_else(|| crate::caravan_toml::env_bool("CARAVAN_SHOW_LOGS")).unwrap_or_else(|| !std::io::IsTerminal::is_terminal(&std::io::stderr()) || crate::event::LIVE_USED.load(std::sync::atomic::Ordering::Relaxed));
    let mut failures = take_failures();
    // a second resolve pass builds a failed dist again: its tail was shown already
    {
        // by step: the second pass's tail differs in its work dir
        static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut shown = SHOWN.lock().unwrap();
        failures.retain(|f| {
            let new = !shown.contains(&f.step);
            if new {
                shown.push(f.step.clone());
            }
            new
        });
    }
    if !failures.is_empty() {
        let hint = settings.disable().is_empty();
        // the same on every terminal renderer; the hint with -v only
        crate::event::report(&Event::Failures { failures: &failures, tails, hint });
    }
}

pub struct Logger {
    /// the run's build.log
    pub path: PathBuf,
    file: Arc<Mutex<File>>,
    pub verbose: bool,
    sink: Box<dyn Sink>,
    /// the dists whose jobs failed while their log was current, and their logs
    failed: Mutex<Vec<(String, PathBuf)>>,
}

impl Logger {
    /// build.log at `path`, its events on the terminal as the verbosity says (the status
    /// line on a terminal); `verbose`: a step's output is shown as it runs
    pub fn new(path: &Path, verbose: bool) -> std::io::Result<Logger> {
        Logger::with_sink(path, verbose, crate::event::sink())
    }

    /// build.log at `path` and nothing on the terminal
    pub fn file_only(path: &Path, verbose: bool) -> std::io::Result<Logger> {
        Logger::with_sink(path, verbose, Box::new(crate::event::Silent))
    }

    fn with_sink(path: &Path, verbose: bool, sink: Box<dyn Sink>) -> std::io::Result<Logger> {
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(path)?;
        Ok(Logger { path: path.to_path_buf(), file: Arc::new(Mutex::new(file)), verbose, sink, failed: Mutex::new(vec![]) })
    }

    /// The log a failure on this thread is in: the dist's whose step runs, else build.log
    pub fn current_path(&self) -> PathBuf {
        current_dist().map_or_else(|| self.path.clone(), |d| d.path.clone())
    }

    /// The dists that failed so far, each with its own log
    pub fn failed_dists(&self) -> Vec<(String, PathBuf)> {
        self.failed.lock().unwrap().clone()
    }

    /// The run is over: a status line is cleared, so what's printed next starts on a clean
    /// line
    pub fn finish(&self) {
        self.sink.finish();
    }

    /// Raw text into the log only (a command's output, notes for the log), passwords in
    /// URLs masked: the dist's log during its step, else build.log
    pub fn log(&self, msg: &str) {
        let masked = masked(msg);
        let b = masked.as_deref().unwrap_or(msg).as_bytes();
        match current_dist() {
            Some(d) => {
                let _ = d.file.lock().unwrap().write_all(b);
            }
            None => self.write(b),
        }
    }

    /// Raw text into build.log, during a dist's step too (what isn't the dist's: an index
    /// that didn't load)
    pub fn log_run(&self, msg: &str) {
        let masked = masked(msg);
        self.write(masked.as_deref().unwrap_or(msg).as_bytes());
    }

    fn write(&self, b: &[u8]) {
        let _ = self.file.lock().unwrap().write_all(b);
    }

    /// A handle that writes into the log `log` would from another thread, one that may
    /// outlive the step it reads for (runner.rs: a process the step left running keeps
    /// printing)
    pub fn stream(&self) -> LogStream {
        LogStream { file: current_dist().map_or_else(|| self.file.clone(), |d| d.file.clone()) }
    }

    /// An event: its text into build.log, and to the renderer, with passwords and tokens in
    /// URLs masked (a git URL from the command line or the cpanfile, say). A failed command's
    /// log tail goes in the failure list too, under the step (or what failed).
    pub fn emit(&self, job: u64, ev: &Event) {
        let m = |s: &str| masked(s);
        let ms = |s: &Step| mask_step(s);
        match *ev {
            Event::Resolving { module, via } => {
                if let Some(module) = m(module) {
                    return self.emit_masked(job, &Event::Resolving { module: &module, via });
                }
            }
            Event::Resolved { module, dist, pathname, uri } => {
                let (mm, mu) = (m(module), uri.and_then(m));
                if mm.is_some() || mu.is_some() {
                    return self.emit_masked(job, &Event::Resolved { module: mm.as_deref().unwrap_or(module), dist, pathname, uri: mu.as_deref().or(uri) });
                }
            }
            Event::ResolveFailed { module } => {
                if let Some(module) = m(module) {
                    return self.emit_masked(job, &Event::ResolveFailed { module: &module });
                }
            }
            Event::Satisfied { module, version, latest, quiet } => {
                if let Some(module) = m(module) {
                    return self.emit_masked(job, &Event::Satisfied { module: &module, version, latest, quiet });
                }
            }
            Event::Working { module } => {
                if let Some(module) = m(module) {
                    return self.emit_masked(job, &Event::Working { module: &module });
                }
            }
            Event::Started(step) => {
                if let Some(step) = ms(step) {
                    return self.emit_masked(job, &Event::Started(&step));
                }
            }
            Event::Ended { step, result } => {
                if let Some(step) = step.and_then(ms) {
                    return self.emit_masked(job, &Event::Ended { step: Some(&step), result });
                }
            }
            Event::Failed { step, msg, always, log } => {
                let (s2, m2, l2) = (step.and_then(ms), m(msg), log.and_then(m));
                if s2.is_some() || m2.is_some() || l2.is_some() {
                    let step = s2.as_ref().or(step);
                    return self.emit_masked(job, &Event::Failed { step, msg: m2.as_deref().unwrap_or(msg), always, log: l2.as_deref().or(log) });
                }
            }
            Event::Message { level, text } => {
                if let Some(text) = m(text) {
                    return self.emit_masked(job, &Event::Message { level, text: &text });
                }
            }
            _ => {}
        }
        self.emit_masked(job, ev)
    }

    fn emit_masked(&self, job: u64, ev: &Event) {
        let dist = current_dist();
        if let Event::Failed { step, msg, log, .. } = ev {
            if let Some(tail) = log {
                let step = step.map(Step::label).unwrap_or_else(|| msg.trim_end().to_string());
                FAILURES.lock().unwrap().push(Failure { step, tail: tail.to_string(), log: Some(self.current_path()) });
            }
            if let Some(d) = &dist {
                let mut failed = self.failed.lock().unwrap();
                if !failed.iter().any(|(n, _)| n == &d.name) {
                    failed.push((d.name.clone(), d.path.clone()));
                }
            }
        }
        let mut text = String::new();
        crate::event::log_text(ev, &mut text);
        if !text.is_empty() {
            // the run's timeline, and the dist's own log
            self.log_run(&text);
            if let Some(d) = &dist {
                let masked = masked(&text);
                let _ = d.file.lock().unwrap().write_all(masked.as_deref().unwrap_or(&text).as_bytes());
            }
        }
        self.sink.emit(job, ev);
    }

    pub fn diag(&self, msg: &str, always: bool) {
        self.emit(0, &Event::Message { level: Level::Diag { always }, text: msg });
    }

    pub fn chat(&self, msg: &str) {
        self.emit(0, &Event::Message { level: Level::Chat, text: msg });
    }
}

/// A dist's log (or build.log), for a step's output read on its own thread (`Logger::stream`)
#[derive(Clone)]
pub struct LogStream {
    file: Arc<Mutex<File>>,
}

impl LogStream {
    pub fn write(&self, b: &[u8]) {
        if b.is_empty() {
            return;
        }
        let _ = self.file.lock().unwrap().write_all(b);
    }
}

/// One dist's job: its events carry its id, and it knows which step is running, so the
/// step's end or failure is reported against it.
pub struct Job {
    pub log: std::sync::Arc<Logger>,
    id: u64,
    step: Option<Step>,
    /// artifacts this job's build sees (its dependencies' closures), without a staging lib
    pub closure: Vec<std::path::PathBuf>,
    /// module -> the artifact this job's dependency on it resolved to (the graph's edges)
    pub providers: Vec<crate::resolve::Resolved>,
    /// the cpanfile's build options for this dist: added to Makefile.PL/Build.PL,
    /// and set for every step
    pub configure_args: Option<String>,
    pub build_env: Vec<(String, String)>,
    /// the distroprefs document that applies to this dist's build
    pub pref: Option<std::sync::Arc<crate::distroprefs::Applied>>,
    /// the dist's build lock in the artifact repository, while this job builds it
    pub build_lock: Option<crate::store::BuildLock>,
    /// the dist's tests failed (and it isn't installed anyway, as -f would)
    pub tests_failed: bool,
    /// the dist's own build log, which its steps write into once it's known
    pub dist_log: Option<DistLogFile>,
}

impl Job {
    pub fn new(log: &std::sync::Arc<Logger>) -> Job {
        Job { log: log.clone(), id: crate::event::next_job_id(), step: None, closure: vec![], providers: vec![], configure_args: None, build_env: vec![], pref: None, build_lock: None, tests_failed: false, dist_log: None }
    }

    pub fn emit(&self, ev: &Event) {
        self.log.emit(self.id, ev);
    }

    pub fn diag(&mut self, msg: &str, always: bool) {
        self.emit(&Event::Message { level: Level::Diag { always }, text: msg });
    }

    pub fn chat(&mut self, msg: &str) {
        self.emit(&Event::Message { level: Level::Chat, text: msg });
    }

    /// A step's detail, which the main CLI's -v shows ([`Level::Detail`])
    pub fn detail(&mut self, msg: &str) {
        self.emit(&Event::Message { level: Level::Detail, text: msg });
    }

    /// A step starts; `ok` or `fail` ends it
    pub fn start(&mut self, step: Step) {
        self.emit(&Event::Started(&step));
        self.step = Some(step);
    }

    pub fn ok(&mut self, result: &str) {
        let result = if result.is_empty() { "OK" } else { result.trim_end_matches('\n') };
        let step = self.step.take();
        self.emit(&Event::Ended { step: step.as_ref(), result });
    }

    /// A step that failed without failing the job (configure, which cpanm reports as N/A):
    /// its output tail goes in the failure list under `step`
    pub fn record_failure(&mut self, step: &str) {
        if let Some(tail) = crate::runner::take_last_failure() {
            FAILURES.lock().unwrap().push(Failure { step: step.to_string(), tail, log: Some(self.log.current_path()) });
        }
    }

    pub fn fail(&mut self, msg: &str, always: bool) {
        let tail = crate::runner::take_last_failure();
        let step = self.step.take();
        let msg = msg.trim_end_matches('\n');
        self.emit(&Event::Failed { step: step.as_ref(), msg, always, log: tail.as_deref() });
    }
}

/// `s` with passwords and query values in URLs masked (`redact_uri`), if it has any
fn masked(s: &str) -> Option<String> {
    if !(s.contains("://") && s.contains(['@', '?', '#'])) {
        return None;
    }
    let m = redact_uri(s);
    (m != s).then_some(m)
}

fn mask_step(s: &Step) -> Option<Step> {
    match s {
        Step::Fetch(u) => masked(u).map(Step::Fetch),
        Step::Clone(u) => masked(u).map(Step::Clone),
        Step::Checkout(r) => masked(r).map(Step::Checkout),
        _ => None,
    }
}

/// Hide passwords in URLs: http://user:secret@host -> http://user:*****@host; an http(s)
/// URL's user alone is often a token (https://TOKEN@github.com/...), and is masked whole
pub fn mask_uri_passwords(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        rest = &rest[i + 3..];
        // the authority ends at the path, the query or the fragment (a `@` in a query isn't a login)
        let end = rest.find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace()).unwrap_or(rest.len());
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
            let scheme = out[..out.len() - 3].rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '+' || c == '.' || c == '-')).next().unwrap_or("");
            // caravan's git+https://TOKEN@host/repo.git target
            let scheme = scheme.strip_prefix("git+").unwrap_or(scheme);
            if !userinfo.is_empty() && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")) {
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

/// `mask_uri_passwords`, and each URL's query values and fragment masked too
/// (`https://pan/x?token=s3cret#frag` -> `https://pan/x?token=*****#*****`): a token in
/// a query is a password as much as one in the userinfo. For traces and the index
/// diagnostics, where a URL may come from the command line or the environment.
pub fn redact_uri(s: &str) -> String {
    mask_queries(&mask_uri_passwords(s))
}

/// Each URL's query values and fragment masked (`?token=*****#*****`), but a git URL's
/// `#REF`
fn mask_queries(s: &str) -> String {
    let s = s.to_string();
    if !s.contains("://") {
        return s;
    }
    // word by word (a URL ends at whitespace): in one with a scheme, everything after its
    // `?` and `#` is masked, but the query's keys
    let mut out = String::with_capacity(s.len());
    for word in s.split_inclusive(char::is_whitespace) {
        let body = word.trim_end_matches(char::is_whitespace);
        let space = &word[body.len()..];
        let Some(cut) = body.find("://").and_then(|i| body[i..].find(['?', '#']).map(|j| i + j)) else {
            out.push_str(word);
            continue;
        };
        out.push_str(&body[..cut]);
        let rest = &body[cut..];
        let (query, frag) = match rest.strip_prefix('?') {
            Some(q) => match q.split_once('#') {
                Some((q, _)) => (Some(q), true),
                None => (Some(q), false),
            },
            None => (None, true),
        };
        if let Some(q) = query {
            out.push('?');
            let masked: Vec<String> = q.split('&').map(|kv| match kv.split_once('=') {
                Some((k, _)) => format!("{k}=*****"),
                None if kv.is_empty() => String::new(),
                None => "*****".to_string(),
            }).collect();
            out.push_str(&masked.join("&"));
        }
        // a git URL's fragment is the ref to check out, not a secret
        let git = body.starts_with("git+") || body.starts_with("git://");
        match rest.split_once('#') {
            Some((_, r)) if frag && git => out.push_str(&format!("#{r}")),
            _ if frag => out.push_str("#*****"),
            _ => {}
        }
        out.push_str(space);
    }
    out
}

/// URLs in `s` without their userinfo (`https://user:secret@host/` -> `https://host/`), for
/// what build.log's header records of the command line and the environment, where not even
/// a masked user name is needed
pub fn strip_userinfo(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("://") {
        out.push_str(&rest[..i + 3]);
        rest = &rest[i + 3..];
        // the authority ends at the path, the query or the fragment (a `@` in a query isn't a login)
        let end = rest.find(|c: char| matches!(c, '/' | '?' | '#') || c.is_whitespace()).unwrap_or(rest.len());
        let authority = &rest[..end];
        out.push_str(authority.rfind('@').map_or(authority, |at| &authority[at + 1..]));
        rest = &rest[end..];
    }
    out.push_str(rest);
    // and a token in a query is a password as much as one in the userinfo
    mask_queries(&out)
}

/// A value that looks like a token or a key (one long word of letters and digits, as
/// GitHub's `ghp_...`), which build.log's header leaves out
fn token_like(v: &str) -> bool {
    v.len() >= 20 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && v.chars().any(|c| c.is_ascii_digit()) && v.chars().any(|c| c.is_ascii_alphabetic())
}

/// The environment variables that change what a run does, for build.log's header (cpanminus
/// #495): caravan's, the front ends' (PERL_CPANM_OPT and the rest) and the build tools' and
/// local::lib's. A name that says it holds a secret, or a value that looks like one, is
/// listed without its value; URLs lose their userinfo.
pub fn env_for_log(vars: impl Iterator<Item = (String, String)>) -> Vec<String> {
    const PREFIXES: &[&str] = &["CARAVAN_", "PERL_CPANM_", "PERL_CPM_", "PERL_CARTON_", "PERL_CARMEL_"];
    const NAMES: &[&str] = &["PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT", "PERL5LIB", "PERL5OPT"];
    const SECRET: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "AUTH", "KEY"];
    let mut out: Vec<String> = vars
        .filter(|(k, _)| PREFIXES.iter().any(|p| k.starts_with(p)) || NAMES.contains(&k.as_str()))
        .map(|(k, v)| {
            let upper = k.to_ascii_uppercase();
            if SECRET.iter().any(|w| upper.contains(w)) || token_like(&v) {
                format!("{k} (value not shown)")
            } else {
                format!("{k}={}", strip_userinfo(&v))
            }
        })
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn redact_uri_masks_queries() {
        assert_eq!(super::redact_uri("get https://alice:pw@pan/x?token=s3cret&b=2#f 404"), "get https://alice:*****@pan/x?token=*****&b=*****#***** 404");
        assert_eq!(super::redact_uri("what? https://pan/x/ ok"), "what? https://pan/x/ ok");
        assert_eq!(super::redact_uri("no url?"), "no url?");
        // the whole value, whatever it holds
        assert_eq!(super::redact_uri("(https://pan/?auth=a)FAKE'x) y"), "(https://pan/?auth=***** y");
        // not ASCII before the URL
        assert_eq!(super::redact_uri("\u{3000}https://pan.example/?t=x"), "\u{3000}https://pan.example/?t=*****");
        assert_eq!(super::redact_uri("名https://pan/?t=x"), "名https://pan/?t=*****");
        // a `@` in the query isn't a login
        assert_eq!(super::redact_uri("https://pan.example?token=alice@FAKE"), "https://pan.example?token=*****");
    }

    use super::*;

    #[test]
    fn header_keeps_credentials_out() {
        assert_eq!(strip_userinfo("--mirror https://alice:s3cret@host/pan -n"), "--mirror https://host/pan -n");
        assert_eq!(strip_userinfo("https://ghp_TOKEN@github.com/a/b.git and ssh://git@h/x"), "https://github.com/a/b.git and ssh://h/x");
        assert_eq!(strip_userinfo("no url, a@b"), "no url, a@b");
        assert_eq!(strip_userinfo("https://alice:pw@pan/?token=t0k#f x"), "https://pan/?token=*****#***** x");
        let env = [
            ("PERL_CPANM_OPT", "--notest --mirror http://u:p@m/"),
            ("CARAVAN_GITHUB_TOKEN", "x"),
            ("CARAVAN_DISABLE", "make-j"),
            ("CARAVAN_COOLDOWN_EXEMPT", "ghp_0123456789abcdefghijABCDEFGHIJ"),
            ("HOME", "/home/me"),
            ("PERL_MM_OPT", "INSTALL_BASE=/x"),
        ];
        assert_eq!(
            env_for_log(env.iter().map(|(k, v)| (k.to_string(), v.to_string()))),
            vec!["CARAVAN_COOLDOWN_EXEMPT (value not shown)", "CARAVAN_DISABLE=make-j", "CARAVAN_GITHUB_TOKEN (value not shown)", "PERL_CPANM_OPT=--notest --mirror http://m/", "PERL_MM_OPT=INSTALL_BASE=/x"]
        );
    }

    #[test]
    fn masks_passwords_and_tokens() {
        assert_eq!(mask_uri_passwords("Cloning https://alice:s3cret@host/priv.git"), "Cloning https://alice:*****@host/priv.git");
        assert_eq!(mask_uri_passwords("at https://ghp_TOKEN@github.com/a/b.git and http://u:p@x/"), "at https://*****@github.com/a/b.git and http://u:*****@x/");
        // an ssh user is a login name, not a secret
        assert_eq!(mask_uri_passwords("ssh://git@github.com/a/b.git"), "ssh://git@github.com/a/b.git");
        assert_eq!(mask_uri_passwords("git+https://TOKEN@host/r.git#v1"), "git+https://*****@host/r.git#v1");
        assert_eq!(redact_uri("https://h/Foo.tar.gz?token=SECRET#x"), "https://h/Foo.tar.gz?token=*****#*****");
        assert_eq!(redact_uri("git+https://T@h/r.git#v1"), "git+https://*****@h/r.git#v1");
        assert_eq!(mask_uri_passwords("no url, a@b"), "no url, a@b");
        assert_eq!(masked("https://host/x.git"), None);
    }
}
