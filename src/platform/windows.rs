//! Windows: LockFileEx (through std), job objects and console control handlers, spawn and
//! wait in place of exec, links that need no privilege, renames retried while a scanner
//! holds the file.

use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::Write;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, SetHandleInformation};
use windows_sys::Win32::Storage::FileSystem as wfs;
use windows_sys::Win32::System::{Console as con, JobObjects as job, Threading as thr};

/// What separates the entries of PATH and PERL5LIB
pub const PATH_SEP: &str = ";";

/// The file that takes anything and holds nothing
pub const NULL_DEVICE: &str = "NUL";

/// Whether two names that differ only in case are one file here
pub const FOLDS_CASE: bool = true;

/// First thing in main, before any thread starts: the console takes the escape sequences
/// the status line is drawn with, and HOME, which Windows doesn't set, is the user's
/// profile directory for everything that asks for it.
pub fn init() {
    for which in [con::STD_OUTPUT_HANDLE, con::STD_ERROR_HANDLE] {
        // SAFETY: a console mode is read into, and set from, a local
        unsafe {
            let h = con::GetStdHandle(which);
            let mut mode = 0;
            if con::GetConsoleMode(h, &mut mode) != 0 {
                con::SetConsoleMode(h, mode | con::ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
    if std::env::var_os("HOME").is_none_or(|h| h.is_empty())
        && let Some(profile) = std::env::var_os("USERPROFILE").filter(|p| !p.is_empty())
    {
        // SAFETY: called first in main, before any thread starts
        unsafe { std::env::set_var("HOME", profile) };
    }
}

/// Run `main` on a stack as deep as bead expects: the main thread has 1 MB here, against
/// Unix's 8, so it runs on a thread that has as much
pub fn with_main_stack<T: Send>(main: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| match std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, main) {
        Ok(h) => h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)),
        Err(e) => panic!("can't start the main thread: {e}"),
    })
}

// ---- processes

/// A job object: the processes in it end when it's closed (when bead ends, however it does)
struct Job(HANDLE);

// SAFETY: a job handle may be used from any thread
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> Option<Job> {
        // SAFETY: the limits are a zeroed struct with one flag set, read during the call
        unsafe {
            let h = job::CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if h.is_null() {
                return None;
            }
            let mut info: job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            job::SetInformationJobObject(h, job::JobObjectExtendedLimitInformation, (&raw const info).cast(), std::mem::size_of_val(&info) as u32);
            Some(Job(h))
        }
    }

    /// Put `child` (and what it starts from now on) in the job. What it started before
    /// this call isn't in it: there's no way to start a std `Command` suspended.
    fn assign(&self, child: &Child) {
        // SAFETY: both handles are open
        unsafe { job::AssignProcessToJobObject(self.0, child.as_raw_handle()) };
    }

    fn terminate(&self) {
        // SAFETY: the handle is open
        unsafe { job::TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: closed once
        unsafe { CloseHandle(self.0) };
    }
}

/// Set while `exec` waits for its command: Ctrl-C is the command's to handle
static EXEC_WAITING: AtomicBool = AtomicBool::new(false);
static ON_INTERRUPT: AtomicUsize = AtomicUsize::new(0);
static HANDLER_SET: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ctrl_handler(_kind: u32) -> windows_sys::core::BOOL {
    if EXEC_WAITING.load(Ordering::SeqCst) {
        // handled: the console sent the same event to the command, whose exit ends bead
        return 1;
    }
    let f = ON_INTERRUPT.load(Ordering::SeqCst);
    if f != 0 {
        // SAFETY: only ever stored from a `fn()` in `on_interrupt`
        let f: fn() = unsafe { std::mem::transmute(f) };
        f();
    }
    // not handled: the default handler ends the process (STATUS_CONTROL_C_EXIT)
    0
}

fn set_ctrl_handler() {
    if !HANDLER_SET.swap(true, Ordering::SeqCst) {
        // SAFETY: the handler is a static function
        unsafe { con::SetConsoleCtrlHandler(Some(ctrl_handler), 1) };
    }
}

/// `name` as a file in `dir` that can be run: as it's spelled, or with one of PATHEXT's
/// extensions (prove is prove.bat in Strawberry Perl)
pub fn runnable_in(dir: &Path, name: &OsStr) -> Option<PathBuf> {
    let p = dir.join(name);
    if p.extension().is_some() && p.is_file() {
        return Some(p);
    }
    let exts = std::env::var("PATHEXT").ok().filter(|e| !e.is_empty()).unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    for ext in exts.split(';').filter(|e| !e.is_empty()) {
        let mut with = p.clone().into_os_string();
        with.push(ext);
        let with = PathBuf::from(with);
        if with.is_file() {
            return Some(with);
        }
    }
    None
}

/// `cmd` with its program found as cmd.exe would find it: std's `Command` only adds
/// `.exe`, and most of what a perl installs is a `.bat`. Searched in the PATH `cmd` sets
/// for the program, else bead's.
fn resolved(cmd: &Command) -> Option<Command> {
    let prog = Path::new(cmd.get_program());
    if prog.components().count() != 1 {
        return None;
    }
    let path = cmd.get_envs().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).and_then(|(_, v)| v.map(OsString::from)).or_else(|| std::env::var_os("PATH"))?;
    let found = std::env::split_paths(&path).find_map(|d| runnable_in(&d, prog.as_os_str()))?;
    let mut c = Command::new(found);
    c.args(cmd.get_args());
    for (k, v) in cmd.get_envs() {
        match v {
            Some(v) => c.env(k, v),
            None => c.env_remove(k),
        };
    }
    if let Some(d) = cmd.get_current_dir() {
        c.current_dir(d);
    }
    Some(c)
}

/// Run `cmd` in bead's place: there's no exec here, so it's started and waited for, and
/// bead ends with its exit code. Ctrl-C goes to the command (the console sends it to both;
/// bead ignores its own), and the command ends with bead if bead is killed. Only returns
/// when the command couldn't be started, with why.
pub fn exec(cmd: &mut Command) -> std::io::Error {
    let mut found = resolved(cmd);
    let mut child = match found.as_mut().unwrap_or(cmd).spawn() {
        Ok(c) => c,
        Err(e) => return e,
    };
    let job = Job::new();
    if let Some(j) = &job {
        j.assign(&child);
    }
    EXEC_WAITING.store(true, Ordering::SeqCst);
    set_ctrl_handler();
    match child.wait() {
        // the whole code, not its low byte: an NTSTATUS (0xC0000005) says how it died
        Ok(st) => std::process::exit(st.code().unwrap_or(1)),
        Err(e) => {
            EXEC_WAITING.store(false, Ordering::SeqCst);
            e
        }
    }
}

/// The command that runs `script` as a shell would: cmd.exe, which takes the line as it's
/// written (no argv quoting on the way)
pub fn shell(script: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(std::env::var_os("COMSPEC").filter(|c| !c.is_empty()).unwrap_or_else(|| "cmd.exe".into()));
    let mut line = OsString::from("\"");
    line.push(script.as_ref());
    line.push("\"");
    c.args(["/D", "/S", "/C"]).raw_arg(line);
    c
}

/// Nothing to set before the start: the command stays in bead's console, so Ctrl-C
/// reaches it, and `Group::of` puts it in a job
pub fn own_group(_cmd: &mut Command) {}

/// A started command and what it starts: a job object
pub struct Group(Option<Job>);

impl Group {
    pub fn of(child: &Child, _own: bool) -> Group {
        let job = Job::new();
        if let Some(j) = &job {
            j.assign(child);
        }
        Group(job)
    }

    /// What `stop_group` takes
    pub fn id(&self) -> isize {
        self.0.as_ref().map_or(0, |j| j.0 as isize)
    }

    /// Stop it: there's no asking here
    pub fn terminate(&self) {
        if let Some(j) = &self.0 {
            j.terminate();
        }
    }

    pub fn kill(&self) {
        self.terminate();
    }
}

/// From the interrupt handler: stop the job of a `Group::id`
pub fn stop_group(id: isize) {
    // SAFETY: a job handle `Group` holds open while its id is registered
    unsafe { job::TerminateJobObject(id as HANDLE, 1) };
}

/// Is a process with this pid running (or one we may not ask about)?
pub fn pid_alive(pid: u32) -> bool {
    // SAFETY: the handle is checked, and closed once
    unsafe {
        let h = thr::OpenProcess(thr::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return std::io::Error::last_os_error().raw_os_error() == Some(5);
        }
        let mut code = 0u32;
        let ok = thr::GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        // STILL_ACTIVE
        ok && code == 259
    }
}

/// Why `what` can't be done on this system, if it can't
pub fn unsupported(what: &str) -> Option<String> {
    Some(format!("{what} isn't supported on Windows yet"))
}

/// The user's shell, for the commands that start one: $SHELL where a Unix-like shell set
/// it (Git Bash, MSYS2), else cmd.exe
pub fn user_shell() -> Option<String> {
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).or_else(|| std::env::var("COMSPEC").ok()).or_else(|| Some("cmd.exe".into()))
}

/// There's no root here; an elevated shell installs as the same user
pub fn is_root() -> bool {
    false
}

pub fn owned_by_root(_m: &Metadata) -> bool {
    false
}

/// Call `f` when the console sends Ctrl-C or Ctrl-Break, or is closed, on the thread
/// Windows starts for that; bead then ends
pub fn on_interrupt(f: fn()) {
    ON_INTERRUPT.store(f as usize, Ordering::SeqCst);
    set_ctrl_handler();
}

/// In the handler (its own thread here, so plain writes will do)
pub fn stderr_raw(b: &[u8]) {
    let _ = std::io::stderr().write_all(b);
}

pub fn sleep_1ms_raw() {
    std::thread::sleep(std::time::Duration::from_millis(1));
}

/// An open file, as the handler writes to it: its handle
pub type RawFile = isize;

pub fn raw_file(f: &File) -> RawFile {
    f.as_raw_handle() as isize
}

pub fn write_raw(f: RawFile, b: &[u8]) {
    let mut done = 0u32;
    // SAFETY: a handle open for the run, a live buffer
    unsafe { wfs::WriteFile(f as HANDLE, b.as_ptr(), b.len() as u32, &mut done, std::ptr::null_mut()) };
}

/// A path made ready for the handler
pub struct RawPath(PathBuf);

impl RawPath {
    pub fn new(p: &Path) -> Option<RawPath> {
        Some(RawPath(p.to_path_buf()))
    }

    /// Replace the file's content with `bytes` (`create`: make it if it's gone). False
    /// when it couldn't be opened.
    pub fn overwrite(&self, bytes: &[u8], create: bool) -> bool {
        match std::fs::OpenOptions::new().write(true).truncate(true).create(create).open(&self.0) {
            Ok(mut f) => {
                let _ = f.write_all(bytes);
                true
            }
            Err(_) => false,
        }
    }

    pub fn unlink(&self) -> bool {
        std::fs::remove_file(&self.0).is_ok()
    }

    /// Whether there was a directory tree and it's gone
    pub fn remove_tree(&self) -> bool {
        if std::fs::symlink_metadata(&self.0).is_err() {
            return false;
        }
        let _ = std::fs::remove_dir_all(&self.0);
        std::fs::symlink_metadata(&self.0).is_err()
    }
}

// ---- locks

/// An exclusive lock on `f` (LockFileEx): `wait` for it, or fail with WouldBlock when
/// another process holds it
pub fn flock(f: &File, wait: bool) -> std::io::Result<()> {
    if wait {
        return f.lock();
    }
    f.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => std::io::ErrorKind::WouldBlock.into(),
        std::fs::TryLockError::Error(e) => e,
    })
}

pub fn funlock(f: &File) {
    let _ = f.unlock();
}

/// The file to lock for the directory `dir`. A directory can't be locked here, and
/// nothing is to be made in it, so it's a file named for the directory's path, under the
/// temp directory.
pub fn open_dir_lock(dir: &Path) -> std::io::Result<File> {
    use sha2::{Digest, Sha256};
    let real = std::fs::canonicalize(dir)?;
    let key: String = Sha256::digest(real.to_string_lossy().to_lowercase().as_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    let locks = std::env::temp_dir().join("bead-locks");
    std::fs::create_dir_all(&locks)?;
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(locks.join(format!("{key}.lock")))
}

/// Let the processes bead starts inherit `f`. The lock itself stays this process's: it
/// ends with bead, even if one of them is still running.
pub fn inherit(f: &File) {
    // SAFETY: a handle this File owns
    unsafe { SetHandleInformation(f.as_raw_handle(), 1, 1) };
}

/// A lock file stays: an open file can't be removed for the next process to make anew
pub fn remove_locked(_path: &Path) {}

// ---- files

fn handle_id(f: &File) -> Option<(u64, u64)> {
    // SAFETY: the information is read into a zeroed local
    unsafe {
        let mut info: wfs::BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if wfs::GetFileInformationByHandle(f.as_raw_handle(), &mut info) == 0 {
            return None;
        }
        Some((u64::from(info.dwVolumeSerialNumber), (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)))
    }
}

/// Whether the open file `f` is still the one at `path`
pub fn same_file(f: &File, path: &Path) -> bool {
    match (handle_id(f), file_id(path)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

/// What tells the file at `path` from every other (following links): volume and file index
pub fn file_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_FLAG_BACKUP_SEMANTICS: a directory opens too; no access asked for
    let f = std::fs::OpenOptions::new().access_mode(0).custom_flags(wfs::FILE_FLAG_BACKUP_SEMANTICS).open(path).ok()?;
    handle_id(&f)
}

/// Modification time: seconds since the epoch, and nanoseconds
pub fn mtime(m: &Metadata) -> (i64, i64) {
    match m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(d) => (d.as_secs() as i64, i64::from(d.subsec_nanos())),
        None => (0, 0),
    }
}

/// When the file last changed or was made (seconds since the epoch)
pub fn changed(m: &Metadata) -> i64 {
    let secs = |t: std::io::Result<std::time::SystemTime>| t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    secs(m.modified()).max(secs(m.created()))
}

/// The permission bits Unix would show: all there is here is read-only or not
pub fn mode(m: &Metadata) -> u32 {
    match (m.is_dir(), m.permissions().readonly()) {
        (true, _) => 0o40755,
        (false, true) => 0o100444,
        (false, false) => 0o100644,
    }
}

/// Read-only, when `mode` has no owner write bit; the rest of it means nothing here
pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    let mut p = std::fs::metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    p.set_readonly(mode & 0o200 == 0);
    std::fs::set_permissions(path, p)
}

/// Whether bead can write to the file, or make files in the directory (by making one:
/// the read-only attribute says nothing about a directory, and ACLs decide)
pub fn writable(p: &Path) -> bool {
    if p.is_dir() {
        let probe = p.join(format!(".bead-probe.{}", std::process::id()));
        let ok = std::fs::OpenOptions::new().write(true).create_new(true).open(&probe).is_ok();
        let _ = std::fs::remove_file(&probe);
        return ok;
    }
    std::fs::OpenOptions::new().append(true).open(p).is_ok()
}

/// A link at `link` to `target`. A symbolic link when Windows lets this user make one
/// (Developer Mode, or an elevated shell); else what needs no privilege: a junction to a
/// directory, a hard link to a file or, across volumes, a copy.
pub fn symlink(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    let (target, link) = (target.as_ref(), link.as_ref());
    let full = link.parent().unwrap_or(Path::new("")).join(target);
    if full.is_dir() {
        std::os::windows::fs::symlink_dir(target, link).or_else(|_| junction::create(std::path::absolute(&full)?, link))
    } else {
        std::os::windows::fs::symlink_file(target, link).or_else(|e| {
            if !full.is_file() {
                return Err(e);
            }
            std::fs::hard_link(&full, link).or_else(|_| std::fs::copy(&full, link).map(|_| ()))
        })
    }
}

/// Rename, trying again while something else has the file open (a virus scanner, the
/// search indexer): 10 times, 10ms apart at first and twice as long each time, about 10s
/// in all, as uv does
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    // a directory is never replaced here, whoever holds what: that one isn't worth the wait
    let (from, to) = (from.as_ref(), to.as_ref());
    super::retry(|| std::fs::rename(from, to), |e| super::held_open(e.kind(), e.raw_os_error()) && !to.is_dir(), std::thread::sleep)
}

/// There's no atomic exchange of two paths here: the caller moves one aside
pub fn swap(_a: &Path, _b: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Copy a file (no copy-on-write clones here)
pub fn clone_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to).map(|_| ())
}

/// A whole file's bytes, read: a mapped file can't be renamed over here, and the files
/// mapped are replaced that way
pub struct Mmap(Vec<u8>);

impl Mmap {
    pub fn open(path: &Path) -> std::io::Result<Mmap> {
        std::fs::read(path).map(Mmap)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

/// Whether `symlink` can fail for want of a privilege
pub const LINKS_MAY_FAIL: bool = true;

/// Nothing to set on a file being written: every mode asked for has the owner's write bit
pub fn set_file_mode(_f: &File, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

// ---- the terminal

/// stderr's width, if it's a console
pub fn terminal_width() -> Option<usize> {
    // SAFETY: the information is read into a zeroed local
    unsafe {
        let mut info: con::CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
        if con::GetConsoleScreenBufferInfo(con::GetStdHandle(con::STD_ERROR_HANDLE), &mut info) == 0 {
            return None;
        }
        let w = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
        (w > 0).then_some(w as usize)
    }
}

/// Whether stdout goes to a file or a device (the console, NUL), not a pipe
pub fn stdout_is_file_or_device() -> bool {
    // SAFETY: asks about a handle the process has
    let t = unsafe { wfs::GetFileType(con::GetStdHandle(con::STD_OUTPUT_HANDLE)) };
    t == wfs::FILE_TYPE_DISK || t == wfs::FILE_TYPE_CHAR
}

/// While this lives, what's written to stdout goes to stderr (std asks for the standard
/// handle at each write)
pub struct StdoutToStderr(HANDLE);

impl StdoutToStderr {
    pub fn start() -> StdoutToStderr {
        // SAFETY: the process's own standard handles
        unsafe {
            let saved = con::GetStdHandle(con::STD_OUTPUT_HANDLE);
            con::SetStdHandle(con::STD_OUTPUT_HANDLE, con::GetStdHandle(con::STD_ERROR_HANDLE));
            StdoutToStderr(saved)
        }
    }
}

impl Drop for StdoutToStderr {
    fn drop(&mut self) {
        // SAFETY: the handle `start` saved
        unsafe { con::SetStdHandle(con::STD_OUTPUT_HANDLE, self.0) };
    }
}

// ---- strings

/// An argument's or a path's bytes: UTF-8, but for an unpaired surrogate
pub fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_encoded_bytes()
}

pub fn os_from_bytes(b: Vec<u8>) -> OsString {
    match String::from_utf8(b) {
        Ok(s) => s.into(),
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned().into(),
    }
}
