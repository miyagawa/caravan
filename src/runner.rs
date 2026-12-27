//! Running build commands (perl Makefile.PL, make, ./Build ...) with a controlled
//! environment, output captured into build.log, and a timeout that kills the whole
//! process group.

use crate::log::Logger;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering as AtomicOrdering};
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
    /// cpanm --interactive's configure: the command's output is shown as it comes, and it
    /// reads bead's stdin (as with `stdin`)
    pub interactive: bool,
    /// cpanm --interactive's other steps: the command reads bead's stdin, as every command
    /// cpanm runs does, and stays in bead's process group (the terminal's foreground one,
    /// which may read from it). A timeout then signals the command alone.
    pub stdin: bool,
}

// Build commands run in their own process groups (so a timeout can kill everything they
// started). That also keeps them from getting the terminal's Ctrl-C, so bead forwards
// SIGINT/SIGTERM/SIGHUP to every running group, then dies of the same signal.
const SLOTS: usize = 512;
static RUNNING: [AtomicI32; SLOTS] = [const { AtomicI32::new(0) }; SLOTS];

/// Set once a SIGINT/SIGTERM/SIGHUP arrives: the steps it kills fail, and what the other
/// threads would say about them (a configure step "without MYMETA") isn't news, so nothing
/// more goes to the terminal but the handler's own lines (`event::print_to`)
static INTERRUPTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a signal is ending bead
pub fn interrupted() -> bool {
    INTERRUPTED.load(AtomicOrdering::SeqCst)
}

/// Files to put back as they were if a signal ends bead (`bead add`'s cpanfile, and the
/// bead.toml `bead add -i` writes): each one's path, the bytes it had (None: there was no
/// file) and the message saying so, all made beforehand, as the handler may only make
/// system calls
struct Restore {
    files: Vec<(std::ffi::CString, Option<Vec<u8>>, Vec<u8>)>,
}

static RESTORE: std::sync::atomic::AtomicPtr<Restore> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// While this lives, a SIGINT/SIGTERM/SIGHUP restores the file
pub struct RestoreOnSignal(());

impl Drop for RestoreOnSignal {
    fn drop(&mut self) {
        // left allocated: a handler on another thread may be reading it
        RESTORE.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    }
}

/// Restore each path to its old bytes (remove it, if None) should a signal end bead before
/// the guard is dropped
pub fn restore_on_signal(files: &[(&Path, Option<&[u8]>)]) -> RestoreOnSignal {
    use std::os::unix::ffi::OsStrExt;
    let files = files
        .iter()
        .filter_map(|(path, old)| {
            let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
            Some((c, old.map(<[u8]>::to_vec), format!("! Restored {}\n", path.display()).into_bytes()))
        })
        .collect();
    let r = Box::leak(Box::new(Restore { files }));
    RESTORE.store(r, AtomicOrdering::SeqCst);
    RestoreOnSignal(())
}

/// The handler's part: write the old bytes back (or unlink), with plain system calls; `nl`:
/// start on a new line
fn restore_now(nl: bool) {
    let r = RESTORE.swap(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    if r.is_null() {
        return;
    }
    let r = unsafe { &*r };
    if nl && !r.files.is_empty() {
        unsafe { libc::write(2, b"\n".as_ptr().cast(), 1) };
    }
    for (path, old, msg) in &r.files {
        unsafe {
            match old {
                Some(bytes) => {
                    let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_TRUNC);
                    if fd < 0 {
                        continue;
                    }
                    let mut done = 0;
                    while done < bytes.len() {
                        let n = libc::write(fd, bytes[done..].as_ptr().cast(), bytes.len() - done);
                        if n <= 0 {
                            break;
                        }
                        done += n as usize;
                    }
                    libc::close(fd);
                }
                None => {
                    libc::unlink(path.as_ptr());
                }
            }
            libc::write(2, msg.as_ptr().cast(), msg.len());
        }
    }
}

/// One thing a signal takes back of a project `bead add` started: a file it created, a file
/// it changed (and the bytes it had), or a directory it created
pub enum UndoStep {
    Unlink(PathBuf),
    Write(PathBuf, Vec<u8>),
    RemoveTree(PathBuf),
}

/// An `UndoStep` made ready for the handler: its path as a C string
enum Prepared {
    Unlink(std::ffi::CString),
    Write(std::ffi::CString, Vec<u8>),
    RemoveTree(std::ffi::CString),
}

struct Undo {
    steps: Vec<(Prepared, Vec<u8>)>,
}

static UNDO: std::sync::atomic::AtomicPtr<Undo> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

/// While this lives, a SIGINT/SIGTERM/SIGHUP takes back what `bead add` created to start a
/// project; a cpanfile restore registered meanwhile is then moot
pub struct UndoOnSignal(());

impl Drop for UndoOnSignal {
    fn drop(&mut self) {
        // left allocated, as RESTORE is
        UNDO.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    }
}

/// Take `steps` back, should a signal end bead before the guard is dropped. Each step is
/// reported by `name` (its path relative to the project, say).
pub fn undo_on_signal(steps: Vec<(UndoStep, String)>) -> UndoOnSignal {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).ok();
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

/// The handler's part: unlink, write back and remove, with plain system calls (a directory
/// tree by fork and exec of rm, which needs nothing else from this process). Whether there
/// was anything to undo. `nl`: start on a new line.
fn undo_now(nl: bool) -> bool {
    let u = UNDO.swap(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    if u.is_null() {
        return false;
    }
    let u = unsafe { &*u };
    let say = |b: &[u8]| unsafe {
        libc::write(2, b.as_ptr().cast(), b.len());
    };
    let mut removed = false;
    for (step, name) in &u.steps {
        let gone = unsafe {
            match step {
                Prepared::Unlink(p) => libc::unlink(p.as_ptr()) == 0,
                Prepared::RemoveTree(p) if libc::access(p.as_ptr(), libc::F_OK) == 0 => {
                    let argv = [c"/bin/rm".as_ptr(), c"-rf".as_ptr(), c"--".as_ptr(), p.as_ptr(), std::ptr::null()];
                    let envp = [std::ptr::null()];
                    let pid = libc::fork();
                    if pid == 0 {
                        libc::execve(argv[0], argv.as_ptr(), envp.as_ptr());
                        libc::_exit(127);
                    }
                    if pid > 0 {
                        let mut status = 0;
                        libc::waitpid(pid, &mut status, 0);
                    }
                    libc::access(p.as_ptr(), libc::F_OK) != 0
                }
                _ => false,
            }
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
            unsafe {
                let fd = libc::open(p.as_ptr(), libc::O_WRONLY | libc::O_TRUNC | libc::O_CREAT, 0o644 as libc::c_uint);
                if fd < 0 {
                    continue;
                }
                let mut done = 0;
                while done < bytes.len() {
                    let n = libc::write(fd, bytes[done..].as_ptr().cast(), bytes.len() - done);
                    if n <= 0 {
                        break;
                    }
                    done += n as usize;
                }
                libc::close(fd);
            }
            say(b"! Restored ");
            say(name);
            say(b"\n");
        }
    }
    true
}

extern "C" fn forward_signal(sig: libc::c_int) {
    INTERRUPTED.store(true, AtomicOrdering::SeqCst);
    for slot in RUNNING.iter() {
        let pid = slot.load(AtomicOrdering::SeqCst);
        if pid > 0 {
            unsafe {
                libc::kill(-pid, libc::SIGTERM);
            }
        }
    }
    // the status line off first, so what's taken back is said on lines of its own; with no
    // status line, on a new line (the terminal's ^C may be at the end of the last one).
    // A redraw or a message another thread was writing ends first: nothing lands after these
    crate::event::wait_for_writers_on_signal();
    let nl = !crate::event::clear_line_on_signal();
    // a project the add started goes as a whole, its cpanfile with it
    if undo_now(nl) {
        RESTORE.store(std::ptr::null_mut(), AtomicOrdering::SeqCst);
    } else {
        restore_now(nl);
    }
    crate::log::flush_blocks_on_signal();
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

pub fn install_signal_handlers() {
    unsafe {
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, forward_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
    }
}

fn register(pid: i32) -> Option<usize> {
    for (i, slot) in RUNNING.iter().enumerate() {
        if slot.compare_exchange(0, pid, AtomicOrdering::SeqCst, AtomicOrdering::SeqCst).is_ok() {
            return Some(i);
        }
    }
    None
}

const TAIL_LINES: usize = 30;

/// A step's output, for build.log and the failure's tail: its first `HEAD_BYTES` go into the
/// log as they arrive (whole lines), and its last `TAIL_BYTES` when the step is done, with a
/// line saying how much was left out between them, so a step that prints without end
/// doesn't fill memory or the log
const HEAD_BYTES: usize = 1 << 20;
const TAIL_BYTES: usize = 4 << 20;

/// The timeout counts time without output; a step that keeps printing is stopped once it
/// has run this many times as long in all (a chatty hang: a test looping on a warning), and
/// not before `TOTAL_FLOOR`, so a configure step that builds a library and says so as it goes
/// isn't cut off at three minutes (Carton #139)
const TOTAL_FACTOR: u32 = 3;
const TOTAL_FLOOR: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(3600) };

/// How long a step with a timeout of `t` may run in all while it keeps printing
fn total_for(t: Duration) -> Duration {
    t.saturating_mul(TOTAL_FACTOR).max(TOTAL_FLOOR)
}

#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: u64,
    /// build.log, which the head streams into (None: kept in memory only)
    log: Option<crate::log::LogStream>,
    /// how much of the head is in the log
    streamed: usize,
    /// the step is done (`finish`): what a process it left running prints still goes into
    /// the log, up to `HEAD_BYTES` more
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

    /// The step is done: what's not in the log yet goes in, and the whole output kept is
    /// returned (for the failure's tail)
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
    /// whether the last step on this thread that timed out had run too long in all, not
    /// gone silent
    static TIMED_OUT_IN_ALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Why the last step on this thread with a timeout of `secs` timed out
pub fn timeout_message(secs: u64) -> String {
    if TIMED_OUT_IN_ALL.with(|t| t.get()) {
        format!("Timed out (still running after {}s). Use --verbose to retry.", total_for(Duration::from_secs(secs)).as_secs())
    } else {
        format!("Timed out (no output for {secs}s). Use --verbose to retry.")
    }
}

/// Put back a failure `take_last_failure` took on another thread: a dist's steps move
/// between the engine's worker threads
pub fn set_last_failure(tail: String) {
    LAST_FAILURE.with(|l| *l.borrow_mut() = Some(tail));
}

/// The command and output tail of the last step that failed on this thread, if any.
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

pub fn run(log: &Logger, spec: &Spec, timeout: Option<Duration>) -> Outcome {
    crate::trace::mark(|| format!("start {}", spec.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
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
    let mut cmd = match &spec.argv {
        Argv::List(v) => {
            let mut c = Command::new(&v[0]);
            c.args(&v[1..]);
            c
        }
        Argv::Shell(s) => {
            let mut c = Command::new("/bin/sh");
            c.arg("-c").arg(s);
            c
        }
    };
    cmd.current_dir(&spec.cwd);
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    let foreground = spec.interactive || spec.stdin;
    if !foreground {
        cmd.stdin(Stdio::null());
        cmd.process_group(0);
    }

    // capture stdout and stderr through one pipe (order preserved), read by a thread, not
    // in a temp file: builds writing their output to a file run ~3x slower (Moose's XS
    // make: 1.5s vs 0.65s through a pipe).
    // With -v (cpanm's) or -vv (the main CLI's), the output goes to the terminal as it comes, the
    // command's stdout to stdout and its stderr to stderr, and into build.log too, as cpanm
    // tees it there
    let verbose = log.verbose || spec.interactive;
    let mut readers: Vec<(std::io::PipeReader, Option<bool>)> = vec![];
    if !verbose {
        if let Ok((r, w)) = std::io::pipe()
            && let Ok(w2) = w.try_clone()
        {
            cmd.stdout(Stdio::from(w));
            cmd.stderr(Stdio::from(w2));
            readers.push((r, None));
        }
    } else if let (Ok((r1, w1)), Ok((r2, w2))) = (std::io::pipe(), std::io::pipe()) {
        cmd.stdout(Stdio::from(w1));
        cmd.stderr(Stdio::from(w2));
        readers.push((r1, Some(false)));
        readers.push((r2, Some(true)));
    }

    let spawned = cmd.spawn();
    drop(cmd); // closes our copies of the pipe's write end
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            log.log(&format!("! Couldn't run {:?}: {}\n", spec.argv, e));
            return Outcome::Failed;
        }
    };
    let started = std::time::Instant::now();
    // when the step last printed anything (ms after start): the timeout counts silence, not
    // total time, so a configure that keeps making progress (IO-Tty compiles hundreds of
    // probes) isn't killed because other builds slow it down; one that hangs still is
    let last_output = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    // the output, as it arrived from either pipe; each reader says when its pipe closed
    let captured = std::sync::Arc::new(std::sync::Mutex::new(Capture::streaming(log.stream())));
    let n_readers = readers.len();
    let out_rx = (n_readers > 0).then(|| {
        let (out_tx, out_rx) = std::sync::mpsc::channel::<()>();
        for (mut r, echo) in readers {
            let (out_tx, last_output, captured) = (out_tx.clone(), last_output.clone(), captured.clone());
            std::thread::spawn(move || {
                let mut chunk = [0u8; 8192];
                loop {
                    match r.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            captured.lock().unwrap().push(&chunk[..n]);
                            last_output.store(started.elapsed().as_millis() as u64, AtomicOrdering::Relaxed);
                            match echo {
                                Some(true) => {
                                    let _ = std::io::stderr().write_all(&chunk[..n]);
                                }
                                Some(false) => {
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
    });
    let pid = child.id() as i32;
    let slot = register(pid);
    // wait for it (no polling); a watchdog kills the process group on timeout
    let timed_out = std::sync::atomic::AtomicBool::new(false);
    let in_all = std::sync::atomic::AtomicBool::new(false);
    let status = std::thread::scope(|sc| {
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        if let Some(t) = timeout {
            let (timed_out, in_all) = (&timed_out, &in_all);
            let last_output = &last_output;
            let total = total_for(t);
            sc.spawn(move || {
                let too_long = || loop {
                    let quiet = || started.elapsed().saturating_sub(Duration::from_millis(last_output.load(AtomicOrdering::Relaxed)));
                    let next = t.saturating_sub(quiet()).min(total.saturating_sub(started.elapsed()));
                    match done_rx.recv_timeout(next.max(Duration::from_millis(100))) {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if started.elapsed() >= total {
                                in_all.store(true, AtomicOrdering::SeqCst);
                                return true;
                            }
                            if quiet() >= t {
                                return true;
                            }
                        }
                        _ => return false,
                    }
                };
                if too_long() {
                    timed_out.store(true, AtomicOrdering::SeqCst);
                    // SAFETY: signalling the child's own process group; the child alone
                    // when it runs in bead's
                    let pid = if foreground { -pid } else { pid };
                    unsafe { libc::kill(-pid, libc::SIGTERM) };
                    // then the rest of the group, which may outlive the child or ignore
                    // SIGTERM, whether or not the child is gone
                    let _ = done_rx.recv_timeout(Duration::from_millis(200));
                    unsafe { libc::kill(-pid, libc::SIGKILL) };
                }
            });
        }
        let st = child.wait().ok();
        drop(done_tx);
        st
    });
    let status = if timed_out.load(AtomicOrdering::SeqCst) { None } else { status };
    TIMED_OUT_IN_ALL.with(|t| t.set(in_all.load(AtomicOrdering::SeqCst)));

    if let Some(i) = slot {
        RUNNING[i].store(0, AtomicOrdering::SeqCst);
    }

    let failed = !matches!(status, Some(st) if st.success());
    crate::trace::mark(|| {
        let dist = spec.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let what = match &spec.argv {
            Argv::List(v) => v.iter().skip(1).take(2).cloned().collect::<Vec<_>>().join(" "),
            Argv::Shell(s) => s.chars().take(40).collect(),
        };
        let what = if what.is_empty() { match &spec.argv { Argv::List(v) => v[0].rsplit('/').next().unwrap_or("").to_string(), _ => String::new() } } else { what };
        format!("step {dist} [{what}] {:.0}ms", started.elapsed().as_secs_f64() * 1000.0)
    });
    {
        // a process the step left running (a test server) may hold the pipe open: don't wait
        // for it beyond a moment after the step itself is done. What it prints later still
        // goes into build.log (Capture::finish)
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
    }

    match status {
        Some(st) if st.success() => Outcome::Ok,
        Some(_) => Outcome::Failed,
        None => Outcome::TimedOut,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_output_doesnt_wait_after_exit() {
        // a step's output is read through pipes, with -v or without: one that leaves
        // nothing running isn't waited for after it ends
        let dir = std::env::temp_dir().join(format!("bead-runner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for verbose in [false, true] {
            let log = Logger::new(&dir.join("build.log"), true, verbose, crate::event::Ui::Compat).unwrap();
            let spec = Spec { argv: Argv::List(vec!["true".into()]), cwd: dir.clone(), env: vec![], env_remove: vec![], interactive: false, stdin: false };
            let started = std::time::Instant::now();
            assert!(matches!(run(&log, &spec, None), Outcome::Ok));
            assert!(started.elapsed() < Duration::from_secs(1), "verbose={verbose}: {:?}", started.elapsed());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a step that never stops printing still times out, after TOTAL_FACTOR times its
    /// timeout (and TOTAL_FLOOR, zero in tests), and the grandchild it started goes with it
    #[test]
    fn chatty_hang_times_out() {
        let dir = std::env::temp_dir().join(format!("bead-runner-chatty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Logger::new(&dir.join("build.log"), true, false, crate::event::Ui::Compat).unwrap();
        let pidfile = dir.join("pid");
        let script = format!("(trap '' TERM; sleep 30) & echo $! > {}; while :; do echo still going; sleep 0.1; done", pidfile.display());
        let spec = Spec { argv: Argv::Shell(script), cwd: dir.clone(), env: vec![], env_remove: vec![], interactive: false, stdin: false };
        let started = std::time::Instant::now();
        assert!(matches!(run(&log, &spec, Some(Duration::from_secs(1))), Outcome::TimedOut));
        let took = started.elapsed();
        assert!(took >= Duration::from_secs(3) && took < Duration::from_secs(10), "{took:?}");
        assert!(timeout_message(1).contains("still running after 3s"), "{}", timeout_message(1));
        let pid: i32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(unsafe { libc::kill(pid, 0) } != 0, "the grandchild ignoring SIGTERM was killed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// the output kept is its head and tail, with what's left out between them counted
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
        // one write bigger than the whole tail
        let big: Vec<u8> = (0..TAIL_BYTES + 7).map(|k| (k % 13) as u8).collect();
        c.push(&big);
        let out = c.finish();
        let marker = format!("[... {} bytes of output not kept ...]\n", 12_345 + TAIL_BYTES + 7);
        assert_eq!(out.len(), HEAD_BYTES + 1 + marker.len() + TAIL_BYTES);
        assert!((0..HEAD_BYTES).all(|k| out[k] == (k % 251) as u8));
        assert_eq!(&out[HEAD_BYTES + 1..HEAD_BYTES + 1 + marker.len()], marker.as_bytes());
        assert_eq!(&out[out.len() - TAIL_BYTES..], &big[7..]);
        // a step that printed little is kept whole
        let mut c = Capture::default();
        c.push(b"hello\n");
        assert_eq!(c.finish(), b"hello\n");
    }

    /// a step's output is in build.log as it arrives, not when its pipe closes, and
    /// what a process it left running prints after it's done goes in too
    #[test]
    fn output_streams_into_the_log() {
        let dir = std::env::temp_dir().join(format!("bead-runner-stream-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("build.log");
        let log = Logger::new(&path, true, false, crate::event::Ui::Compat).unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        // while it runs
        let spec = Spec { argv: Argv::Shell("echo early; sleep 2; echo done".into()), cwd: dir.clone(), env: vec![], env_remove: vec![], interactive: false, stdin: false };
        std::thread::scope(|sc| {
            let h = sc.spawn(|| run(&log, &spec, None));
            std::thread::sleep(Duration::from_millis(1000));
            assert_eq!(read(), "early\n", "in the log before the step ends");
            assert!(matches!(h.join().unwrap(), Outcome::Ok));
        });
        assert_eq!(read(), "early\ndone\n");
        // a child holds the pipe open past the 2s wait, then says why (a Makefile.PL's
        // background probe): the diagnostic is in the log, not lost
        let _ = std::fs::write(&path, "");
        let log = Logger::new(&path, true, false, crate::event::Ui::Compat).unwrap();
        let spec = Spec { argv: Argv::Shell("echo configuring; (sleep 3; echo 'OS unsupported') & exit 1".into()), cwd: dir.clone(), env: vec![], env_remove: vec![], interactive: false, stdin: false };
        assert!(matches!(run(&log, &spec, None), Outcome::Failed));
        assert!(take_last_failure().unwrap().ends_with("configuring"));
        std::thread::sleep(Duration::from_millis(2000));
        assert_eq!(read(), "configuring\nOS unsupported\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// a partial line waits for its end (another build's line doesn't land inside it); the
    /// rest goes in when the step is done
    #[test]
    fn capture_streams_whole_lines() {
        let dir = std::env::temp_dir().join(format!("bead-runner-lines-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("build.log");
        let log = Logger::new(&path, true, false, crate::event::Ui::Compat).unwrap();
        let mut c = Capture::streaming(log.stream());
        c.push(b"one\ntw");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        c.push(b"o\nthr");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        assert_eq!(c.finish(), b"one\ntwo\nthr");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthr");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
