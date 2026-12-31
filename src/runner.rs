//! Running build commands with a controlled environment, output captured into build.log, and a
//! timeout that kills the whole process group.

use crate::log::Logger;
use crate::platform::{self, RawPath};
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicIsize, Ordering as AtomicOrdering};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Argv {
    List(Vec<String>),
    Shell(String),
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub argv: Argv,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    /// cpanm --interactive's configure: output is shown as it comes, and it reads caravan's stdin
    pub interactive: bool,
    /// cpanm --interactive's other steps: the command reads caravan's stdin, so it stays in caravan's
    /// process group (the terminal's foreground one). A timeout then signals the command alone.
    pub stdin: bool,
    /// run it at utility QoS: a long build is running, and this step makes way for it
    pub utility: bool,
}

// Build commands run in their own process groups, so a timeout can kill everything they started. That
// also keeps them from getting the terminal's Ctrl-C, so caravan forwards signals to every group.
const SLOTS: usize = 512;
static RUNNING: [AtomicIsize; SLOTS] = [const { AtomicIsize::new(0) }; SLOTS];

/// Once set, only the handler's own lines go to the terminal (`event::print_to`): what the other threads
/// would say about the steps the signal kills isn't news
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn interrupted() -> bool {
    INTERRUPTED.load(AtomicOrdering::SeqCst)
}

/// Each file's path, the bytes it had (None: there was no file) and the message saying so, all made
/// beforehand, as the handler may only make system calls
struct Restore {
    files: Vec<(RawPath, Option<Vec<u8>>, Vec<u8>)>,
}

static RESTORE: std::sync::atomic::AtomicPtr<Restore> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

pub struct RestoreOnSignal(());

impl Drop for RestoreOnSignal {
    fn drop(&mut self) {
        // left allocated: a handler on another thread may be reading it
        RESTORE.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    }
}

pub fn restore_on_signal(files: &[(&Path, Option<&[u8]>)]) -> RestoreOnSignal {
    let files = files
        .iter()
        .filter_map(|(path, old)| {
            let c = RawPath::new(path)?;
            Some((c, old.map(<[u8]>::to_vec), format!("! Restored {}\n", path.display()).into_bytes()))
        })
        .collect();
    let r = Box::leak(Box::new(Restore { files }));
    RESTORE.store(r, AtomicOrdering::SeqCst);
    RestoreOnSignal(())
}

fn restore_now(nl: bool) {
    let r = RESTORE.swap(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    if r.is_null() {
        return;
    }
    let r = unsafe { &*r };
    if nl && !r.files.is_empty() {
        platform::stderr_raw(b"\n");
    }
    for (path, old, msg) in &r.files {
        match old {
            Some(bytes) => {
                if !path.overwrite(bytes, false) {
                    continue;
                }
            }
            None => {
                path.unlink();
            }
        }
        platform::stderr_raw(msg);
    }
}

pub enum UndoStep {
    Unlink(PathBuf),
    Write(PathBuf, Vec<u8>),
    RemoveTree(PathBuf),
}

enum Prepared {
    Unlink(RawPath),
    Write(RawPath, Vec<u8>),
    RemoveTree(RawPath),
}

struct Undo {
    steps: Vec<(Prepared, Vec<u8>)>,
}

static UNDO: std::sync::atomic::AtomicPtr<Undo> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

pub struct UndoOnSignal(());

impl Drop for UndoOnSignal {
    fn drop(&mut self) {
        // left allocated, as RESTORE is
        UNDO.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    }
}

pub fn undo_on_signal(steps: Vec<(UndoStep, String)>) -> UndoOnSignal {
    let c = |p: &Path| RawPath::new(p);
    let steps = steps
        .into_iter()
        .filter_map(|(s, name)| {
            let p = match s {
                UndoStep::Unlink(p) => Prepared::Unlink(c(&p)?),
                UndoStep::Write(p, b) => Prepared::Write(c(&p)?, b),
                UndoStep::RemoveTree(p) => Prepared::RemoveTree(c(&p)?),
            };
            Some((p, name.into_bytes()))
        })
        .collect();
    UNDO.store(Box::leak(Box::new(Undo { steps })), AtomicOrdering::SeqCst);
    UndoOnSignal(())
}

/// With plain system calls (a directory tree by fork and exec of rm, which needs nothing else from
/// this process)
fn undo_now(nl: bool) -> bool {
    let u = UNDO.swap(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    if u.is_null() {
        return false;
    }
    let u = unsafe { &*u };
    let say = platform::stderr_raw;
    let mut removed = false;
    for (step, name) in &u.steps {
        let gone = match step {
            Prepared::Unlink(p) => p.unlink(),
            Prepared::RemoveTree(p) => p.remove_tree(),
            Prepared::Write(..) => false,
        };
        if gone {
            say(if removed { b", " } else if nl { b"\n! Removed " } else { b"! Removed " });
            say(name);
            removed = true;
        }
    }
    if removed {
        say(b"\n");
    }
    for (step, name) in &u.steps {
        if let Prepared::Write(p, bytes) = step {
            if !p.overwrite(bytes, true) {
                continue;
            }
            say(b"! Restored ");
            say(name);
            say(b"\n");
        }
    }
    true
}

/// On Unix this runs in the signal handler, so only what's async-signal-safe
fn forward_signal() {
    INTERRUPTED.store(true, AtomicOrdering::SeqCst);
    for slot in RUNNING.iter() {
        let id = slot.load(AtomicOrdering::SeqCst);
        if id > 0 {
            platform::stop_group(id);
        }
    }
    // the status line off first, so what's taken back is said on lines of its own. A redraw or a message
    // another thread was writing ends first: nothing lands after these
    crate::event::wait_for_writers_on_signal();
    let nl = !crate::event::clear_line_on_signal();
    // a project the add started goes as a whole, its cpanfile with it
    if undo_now(nl) {
        RESTORE.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    } else {
        restore_now(nl);
    }
}

pub fn install_signal_handlers() {
    platform::on_interrupt(forward_signal);
}

fn register(pid: isize) -> Option<usize> {
    for (i, slot) in RUNNING.iter().enumerate() {
        if slot.compare_exchange(0, pid, AtomicOrdering::SeqCst, AtomicOrdering::SeqCst).is_ok() {
            return Some(i);
        }
    }
    None
}

const TAIL_LINES: usize = 30;

/// A step's first `HEAD_BYTES` of output and its last `TAIL_BYTES` are kept, so a step that prints
/// without end doesn't fill memory or the log
const HEAD_BYTES: usize = 1 << 20;
const TAIL_BYTES: usize = 4 << 20;

/// The timeout counts time without output; a step that keeps printing is stopped at this many times as
/// long, and not before `TOTAL_FLOOR`, so a configure step that builds a library isn't cut off (Carton #139)
const TOTAL_FACTOR: u32 = 3;
const TOTAL_FLOOR: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(3600) };

fn total_for(t: Duration) -> Duration {
    t.saturating_mul(TOTAL_FACTOR).max(TOTAL_FLOOR)
}

#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: u64,
    log: Option<crate::log::LogStream>,
    streamed: usize,
    /// the step is done: what a process it left running prints still goes into the log, up to
    /// `HEAD_BYTES` more
    late: Option<usize>,
}

impl Capture {
    fn streaming(log: crate::log::LogStream) -> Capture {
        Capture { log: Some(log), ..Default::default() }
    }

    fn push(&mut self, mut b: &[u8]) {
        if let Some(n) = &mut self.late {
            let take = b.len().min(HEAD_BYTES.saturating_sub(*n));
            *n += take;
            if let Some(log) = &self.log {
                log.write(&b[..take]);
            }
            return;
        }
        if self.head.len() < HEAD_BYTES {
            let n = b.len().min(HEAD_BYTES - self.head.len());
            self.head.extend_from_slice(&b[..n]);
            b = &b[n..];
            // whole lines, so another build's line doesn't land inside one; all of a full head
            let upto = if self.head.len() == HEAD_BYTES {
                Some(self.head.len())
            } else {
                self.head[self.streamed..].iter().rposition(|&c| c == b'\n').map(|i| self.streamed + i + 1)
            };
            if let (Some(upto), Some(log)) = (upto, &self.log) {
                log.write(&self.head[self.streamed..upto]);
                self.streamed = upto;
            }
        }
        if b.len() >= TAIL_BYTES {
            self.dropped += (self.tail.len() + b.len() - TAIL_BYTES) as u64;
            self.tail.clear();
            b = &b[b.len() - TAIL_BYTES..];
        } else if self.tail.len() + b.len() > TAIL_BYTES {
            let n = self.tail.len() + b.len() - TAIL_BYTES;
            self.tail.drain(..n);
            self.dropped += n as u64;
        }
        self.tail.extend(b);
    }

    fn finish(&mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.head);
        let streamed = std::mem::take(&mut self.streamed);
        if self.dropped > 0 {
            if !out.ends_with(b"\n") {
                out.push(b'\n');
            }
            out.extend_from_slice(format!("[... {} bytes of output not kept ...]\n", self.dropped).as_bytes());
        }
        out.extend(std::mem::take(&mut self.tail));
        self.dropped = 0;
        if let Some(log) = &self.log {
            log.write(&out[streamed..]);
        }
        self.late = Some(0);
        out
    }
}

thread_local! {
    static LAST_FAILURE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// whether the last step that timed out had run too long in all, not gone silent
    static TIMED_OUT_IN_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn timeout_message(secs: u64) -> String {
    if TIMED_OUT_IN_ALL.with(|t| t.get()) {
        format!("Timed out (still running after {}s). Use --verbose to retry.", total_for(Duration::from_secs(secs)).as_secs())
    } else {
        format!("Timed out (no output for {secs}s). Use --verbose to retry.")
    }
}

/// A dist's steps move between the engine's worker threads
pub fn set_last_failure(tail: String) {
    LAST_FAILURE.with(|l| *l.borrow_mut() = Some(tail));
}

pub fn take_last_failure() -> Option<String> {
    LAST_FAILURE.with(|l| l.borrow_mut().take())
}

pub enum Outcome {
    Ok,
    Failed,
    TimedOut,
}

pub fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:+,@%".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// macOS drops DYLD_ variables when it starts a system program such as taskpolicy, so the command
/// would run without them
fn has_dyld(spec: &Spec, inherited: impl Iterator<Item = std::ffi::OsString>) -> bool {
    let dyld = |k: &OsStr| k.to_str().is_some_and(|k| k.starts_with("DYLD_"));
    spec.env.iter().any(|(k, _)| dyld(OsStr::new(k)))
        || inherited.into_iter().any(|k| dyld(&k) && !spec.env_remove.iter().any(|r| OsStr::new(r) == k))
}

/// Only the program and arguments carry over, as `cmd` has nothing else set yet
fn prefixed(cmd: &Command, prefix: &[&str]) -> Command {
    let mut c = Command::new(prefix[0]);
    c.args(&prefix[1..]).arg(cmd.get_program()).args(cmd.get_args());
    c
}

pub struct Session {
    utility: Option<&'static [&'static str]>,
    out: Option<std::io::PipeWriter>,
    err: Option<std::io::PipeWriter>,
    live: std::sync::Mutex<Vec<std::sync::Arc<platform::Group>>>,
    stopped: std::sync::atomic::AtomicBool,
    foreground: bool,
}

impl Session {
    pub fn wait(&self, cmd: &mut Command) -> std::io::Result<std::process::ExitStatus> {
        if self.stopped() {
            return Err(std::io::Error::other("the step was stopped"));
        }
        if !self.foreground {
            cmd.stdin(Stdio::null());
        }
        if let Some(w) = &self.out {
            cmd.stdout(Stdio::from(w.try_clone()?));
        }
        if let Some(w) = &self.err {
            cmd.stderr(Stdio::from(w.try_clone()?));
        }
        let spawned = platform::spawn_grouped(cmd, !self.foreground);
        // the command has its own copies of the pipe's write end now
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
        let (mut child, group) = spawned?;
        let group = std::sync::Arc::new(group);
        let slot = register(group.id());
        self.live.lock().unwrap().push(group.clone());
        // stopped between the check above and here: the watchdog didn't see this command
        if self.stopped() {
            group.terminate();
            group.kill();
        }
        let status = child.wait();
        self.live.lock().unwrap().retain(|g| !std::sync::Arc::ptr_eq(g, &group));
        if let Some(i) = slot {
            RUNNING[i].store(0, AtomicOrdering::SeqCst);
        }
        status
    }

    pub fn write(&self, err: bool, bytes: &[u8]) {
        match if err { &self.err } else { &self.out } {
            Some(w) => {
                let mut w: &std::io::PipeWriter = w;
                let _ = w.write_all(bytes);
            }
            None if err => {
                let _ = std::io::stderr().write_all(bytes);
            }
            None => {
                let mut o = std::io::stdout();
                let _ = o.write_all(bytes);
                let _ = o.flush();
            }
        }
    }

    fn stop(&self, done: &std::sync::mpsc::Receiver<()>) {
        self.stopped.store(true, AtomicOrdering::SeqCst);
        let groups = self.live.lock().unwrap().clone();
        for g in &groups {
            g.terminate();
        }
        // the rest of each group may outlive its command or ignore SIGTERM
        let _ = done.recv_timeout(Duration::from_millis(200));
        for g in &groups {
            g.kill();
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(AtomicOrdering::SeqCst) || interrupted()
    }

    pub fn utility_prefix(&self) -> Option<&'static [&'static str]> {
        self.utility
    }
}

pub fn run(log: &Logger, spec: &Spec, timeout: Option<Duration>) -> Outcome {
    run_session(log, spec, timeout, &|session| {
        let mut cmd = match &spec.argv {
            Argv::List(v) => {
                let mut c = Command::new(&v[0]);
                c.args(&v[1..]);
                c
            }
            Argv::Shell(s) => platform::shell(s),
        };
        if let Some(prefix) = session.utility_prefix() {
            cmd = prefixed(&cmd, prefix);
        }
        cmd.current_dir(&spec.cwd);
        for k in &spec.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        session.wait(&mut cmd).map(|st| st.success())
    })
}

struct Reader {
    pipe: std::io::PipeReader,
    echo: Option<Echo>,
}

#[derive(Clone, Copy)]
enum Echo {
    Stdout,
    Stderr,
}

/// Through a pipe, not a temp file: builds writing their output to a file run ~3x slower (Moose's XS
/// make: 1.5s vs 0.65s). One pipe for both preserves the order.
fn output_pipes(verbose: bool) -> (Option<std::io::PipeWriter>, Option<std::io::PipeWriter>, Vec<Reader>) {
    if !verbose {
        if let Ok((r, w)) = std::io::pipe()
            && let Ok(w2) = w.try_clone()
        {
            return (Some(w), Some(w2), vec![Reader { pipe: r, echo: None }]);
        }
    } else if let (Ok((r1, w1)), Ok((r2, w2))) = (std::io::pipe(), std::io::pipe()) {
        return (Some(w1), Some(w2), vec![Reader { pipe: r1, echo: Some(Echo::Stdout) }, Reader { pipe: r2, echo: Some(Echo::Stderr) }]);
    }
    (None, None, vec![])
}

fn read_output(readers: Vec<Reader>, started: std::time::Instant, last_output: &std::sync::Arc<std::sync::atomic::AtomicU64>, captured: &std::sync::Arc<std::sync::Mutex<Capture>>) -> std::sync::mpsc::Receiver<()> {
    let (out_tx, out_rx) = std::sync::mpsc::channel::<()>();
    for Reader { mut pipe, echo } in readers {
        let (out_tx, last_output, captured) = (out_tx.clone(), last_output.clone(), captured.clone());
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        captured.lock().unwrap().push(&chunk[..n]);
                        last_output.store(started.elapsed().as_millis() as u64, AtomicOrdering::Relaxed);
                        match echo {
                            Some(Echo::Stderr) => {
                                let _ = std::io::stderr().write_all(&chunk[..n]);
                            }
                            Some(Echo::Stdout) => {
                                let mut o = std::io::stdout();
                                let _ = o.write_all(&chunk[..n]);
                                let _ = o.flush();
                            }
                            None => {}
                        }
                    }
                }
            }
            let _ = out_tx.send(());
        });
    }
    out_rx
}

enum Limit {
    Silence,
    Total,
}

fn out_of_time(started: std::time::Instant, quiet: &dyn Fn() -> Duration, timeout: Duration, total: Duration, done: &std::sync::mpsc::Receiver<()>) -> Option<Limit> {
    loop {
        let next = timeout.saturating_sub(quiet()).min(total.saturating_sub(started.elapsed()));
        match done.recv_timeout(next.max(Duration::from_millis(100))) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if started.elapsed() >= total {
                    return Some(Limit::Total);
                }
                if quiet() >= timeout {
                    return Some(Limit::Silence);
                }
            }
            _ => return None,
        }
    }
}

/// `spec.argv` names the step in the trace and in a failure's report
pub fn run_session(log: &Logger, spec: &Spec, timeout: Option<Duration>, body: &dyn Fn(&std::sync::Arc<Session>) -> std::io::Result<bool>) -> Outcome {
    crate::trace::mark(|| format!("start {}", crate::paths::file_name(&spec.cwd)));
    let words: Vec<&str> = match &spec.argv {
        Argv::List(v) => v.iter().map(String::as_str).collect(),
        Argv::Shell(s) => s.split_whitespace().collect(),
    };
    if words.iter().any(|w| w.ends_with("Makefile.PL") || w.ends_with("Build.PL")) {
        crate::trace::CONFIGURES.add(1);
    } else if words.last() == Some(&"install") {
        crate::trace::INSTALLS.add(1);
    } else {
        crate::trace::BUILDS.add(1);
    }
    let foreground = spec.interactive || spec.stdin;

    let (out_w, err_w, readers) = output_pipes(log.verbose || spec.interactive);
    let utility = (spec.utility && !has_dyld(spec, std::env::vars_os().map(|(k, _)| k))).then(platform::utility_qos_prefix).flatten();
    let session = std::sync::Arc::new(Session { utility, out: out_w, err: err_w, live: std::sync::Mutex::new(vec![]), stopped: std::sync::atomic::AtomicBool::new(false), foreground });

    let started = std::time::Instant::now();
    // ms after start: the timeout counts silence, so a configure that keeps making progress (IO-Tty
    // compiles hundreds of probes) isn't killed because other builds slow it down
    let last_output = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Capture::streaming(log.stream())));
    let n_readers = readers.len();
    let out_rx = (n_readers > 0).then(|| read_output(readers, started, &last_output, &captured));
    let timed_out = std::sync::atomic::AtomicBool::new(false);
    let in_all = std::sync::atomic::AtomicBool::new(false);
    let result = std::thread::scope(|sc| {
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        if let Some(t) = timeout {
            let (timed_out, in_all) = (&timed_out, &in_all);
            let (last_output, session) = (&last_output, &session);
            let total = total_for(t);
            sc.spawn(move || {
                let quiet = || started.elapsed().saturating_sub(Duration::from_millis(last_output.load(AtomicOrdering::Relaxed)));
                match out_of_time(started, &quiet, t, total, &done_rx) {
                    None => return,
                    Some(Limit::Silence) => {}
                    Some(Limit::Total) => in_all.store(true, AtomicOrdering::SeqCst),
                }
                timed_out.store(true, AtomicOrdering::SeqCst);
                session.stop(&done_rx);
            });
        }
        let r = body(&session);
        drop(done_tx);
        r
    });
    // closes our copies of the pipe's write end
    drop(session);
    let status = match result {
        _ if timed_out.load(AtomicOrdering::SeqCst) => None,
        Ok(ok) => Some(ok),
        Err(e) => {
            log.log(&format!("! Couldn't run {:?}: {}\n", spec.argv, e));
            Some(false)
        }
    };
    TIMED_OUT_IN_ALL.with(|t| t.set(in_all.load(AtomicOrdering::SeqCst)));

    let failed = status != Some(true);
    crate::trace::mark(|| {
        let dist = crate::paths::file_name(&spec.cwd);
        let what = match &spec.argv {
            Argv::List(v) => v.iter().skip(1).take(2).cloned().collect::<Vec<_>>().join(" "),
            Argv::Shell(s) => s.chars().take(40).collect(),
        };
        let what = if what.is_empty() { match &spec.argv { Argv::List(v) => v[0].rsplit('/').next().unwrap_or("").to_string(), _ => String::new() } } else { what };
        format!("step {dist} [{what}] {:.0}ms", started.elapsed().as_secs_f64() * 1000.0)
    });
    // a process the step left running (a test server) may hold the pipe open: don't wait for it beyond a
    // moment
    if let Some(rx) = out_rx {
        let until = std::time::Instant::now() + Duration::from_secs(2);
        for _ in 0..n_readers {
            if rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())).is_err() {
                break;
            }
        }
        let buf = captured.lock().unwrap().finish();
        if failed {
            let text = String::from_utf8_lossy(&buf);
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
            let cmd = match &spec.argv {
                Argv::List(v) => v.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" "),
                Argv::Shell(s) => s.clone(),
            };
            LAST_FAILURE.with(|l| *l.borrow_mut() = Some(format!("$ {cmd}\n{tail}")));
        }
    }

    match status {
        Some(true) => Outcome::Ok,
        Some(false) => Outcome::Failed,
        None => Outcome::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dyld_in_env() {
        let mut spec = Spec { argv: Argv::List(vec!["true".into()]), cwd: PathBuf::from("."), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: true };
        let inherited = || [std::ffi::OsString::from("PATH"), "DYLD_LIBRARY_PATH".into()].into_iter();
        assert!(!has_dyld(&spec, [std::ffi::OsString::from("PATH")].into_iter()));
        assert!(has_dyld(&spec, inherited()));
        spec.env_remove.push("DYLD_LIBRARY_PATH".into());
        assert!(!has_dyld(&spec, inherited()));
        spec.env.push(("DYLD_FALLBACK_LIBRARY_PATH".into(), "/opt/lib".into()));
        assert!(has_dyld(&spec, inherited()));
    }

    #[cfg(unix)]
    #[test]
    fn prefixed_command() {
        let mut cmd = Command::new("echo");
        cmd.args(["a b", "c"]);
        let out = prefixed(&cmd, &["/usr/bin/env", "-u", "NO_SUCH_VAR"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a b c\n");
    }

    #[test]
    fn captured_output_doesnt_wait_after_exit() {
        let dir = crate::testutil::TempDir::new("runner");
        for verbose in [false, true] {
            let log = Logger::file_only(&dir.join("build.log"), verbose).unwrap();
            let spec = Spec { argv: Argv::List(vec!["true".into()]), cwd: dir.to_path_buf(), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: false };
            let started = std::time::Instant::now();
            assert!(matches!(run(&log, &spec, None), Outcome::Ok));
            assert!(started.elapsed() < Duration::from_secs(1), "verbose={verbose}: {:?}", started.elapsed());
        }
    }

    #[test]
    #[cfg(unix)]
    fn chatty_hang_times_out() {
        let dir = crate::testutil::TempDir::new("runner-chatty");
        let log = Logger::file_only(&dir.join("build.log"), false).unwrap();
        let pidfile = dir.join("pid");
        let script = format!("(trap '' TERM; sleep 30) & echo $! > {}; while :; do echo still going; sleep 0.1; done", pidfile.display());
        let spec = Spec { argv: Argv::Shell(script), cwd: dir.to_path_buf(), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: false };
        let started = std::time::Instant::now();
        assert!(matches!(run(&log, &spec, Some(Duration::from_secs(1))), Outcome::TimedOut));
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(3) && took < Duration::from_secs(10), "{took:?}");
        assert!(timeout_message(1).contains("still running after 3s"), "{}", timeout_message(1));
        let pid: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!platform::pid_alive(pid), "the grandchild ignoring SIGTERM was killed");
    }

    #[test]
    fn chatty_perl_times_out() {
        let dir = crate::testutil::TempDir::new("runner-chatty-perl");
        let path = dir.join("build.log");
        let log = Logger::file_only(&path, false).unwrap();
        // system(1, ...) is Windows perl's spawn-and-return, whose value is the process id
        let script = r#"
            binmode STDOUT; $| = 1;
            my @sleeper = ($^X, '-e', 'sleep 30');
            my $pid = $^O eq 'MSWin32' ? system(1, @sleeper) : fork // die qq(fork: $!);
            exec @sleeper if !$pid;
            open my $f, '>', 'pid' or die qq(pid: $!);
            print $f $pid; close $f;
            while (1) { print qq(still going\n); select undef, undef, undef, 0.1 }
        "#;
        let spec = Spec { argv: Argv::List(vec!["perl".into(), "-e".into(), script.into()]), cwd: dir.to_path_buf(), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: false };
        let started = std::time::Instant::now();
        std::thread::scope(|sc| {
            let h = sc.spawn(|| run(&log, &spec, Some(Duration::from_secs(1))));
            std::thread::sleep(Duration::from_millis(2000));
            assert!(std::fs::read_to_string(&path).unwrap().starts_with("still going\n"), "in the log before the step ends");
            assert!(matches!(h.join().unwrap(), Outcome::TimedOut));
        });
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(3) && took < Duration::from_secs(10), "{took:?}");
        let pid: u32 = std::fs::read_to_string(dir.join("pid")).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!platform::pid_alive(pid), "the perl it started ended with it");
    }

    #[test]
    fn capture_keeps_head_and_tail() {
        let mut c = Capture::default();
        let total = HEAD_BYTES + TAIL_BYTES + 12_345;
        let mut i = 0usize;
        while i < total {
            let n = 8192.min(total - i);
            let chunk: Vec<u8> = (i..i + n).map(|k| (k % 251) as u8).collect();
            c.push(&chunk);
            i += n;
        }
        let big: Vec<u8> = (0..TAIL_BYTES + 7).map(|k| (k % 13) as u8).collect();
        c.push(&big);
        let out = c.finish();
        let marker = format!("[... {} bytes of output not kept ...]\n", 12_345 + TAIL_BYTES + 7);
        assert_eq!(out.len(), HEAD_BYTES + 1 + marker.len() + TAIL_BYTES);
        assert!((0..HEAD_BYTES).all(|k| out[k] == (k % 251) as u8));
        assert_eq!(&out[HEAD_BYTES + 1..HEAD_BYTES + 1 + marker.len()], marker.as_bytes());
        assert_eq!(&out[out.len() - TAIL_BYTES..], &big[7..]);
        let mut c = Capture::default();
        c.push(b"hello\n");
        assert_eq!(c.finish(), b"hello\n");
    }

    #[test]
    #[cfg(unix)]
    fn output_streams_into_the_log() {
        let dir = crate::testutil::TempDir::new("runner-stream");
        let path = dir.join("build.log");
        let log = Logger::file_only(&path, false).unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        let spec = Spec { argv: Argv::Shell("echo early; sleep 2; echo done".into()), cwd: dir.to_path_buf(), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: false };
        std::thread::scope(|sc| {
            let h = sc.spawn(|| run(&log, &spec, None));
            std::thread::sleep(Duration::from_millis(1000));
            assert_eq!(read(), "early\n", "in the log before the step ends");
            assert!(matches!(h.join().unwrap(), Outcome::Ok));
        });
        assert_eq!(read(), "early\ndone\n");
        // a child holds the pipe open past the 2s wait, then says why
        let _ = std::fs::write(&path, "");
        let log = Logger::file_only(&path, false).unwrap();
        let spec = Spec { argv: Argv::Shell("echo configuring; (sleep 3; echo 'OS unsupported') & exit 1".into()), cwd: dir.to_path_buf(), env: vec![], env_remove: vec![], interactive: false, stdin: false, utility: false };
        assert!(matches!(run(&log, &spec, None), Outcome::Failed));
        assert!(take_last_failure().unwrap().ends_with("configuring"));
        std::thread::sleep(Duration::from_millis(2000));
        assert_eq!(read(), "configuring\nOS unsupported\n");
    }

    #[test]
    fn capture_streams_whole_lines() {
        let dir = crate::testutil::TempDir::new("runner-lines");
        let path = dir.join("build.log");
        let log = Logger::file_only(&path, false).unwrap();
        let mut c = Capture::streaming(log.stream());
        c.push(b"one\ntw");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        c.push(b"o\nthr");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        assert_eq!(c.finish(), b"one\ntwo\nthr");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthr");
    }
}
