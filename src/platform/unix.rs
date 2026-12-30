//! Unix: flock(2), process groups and signals, exec, symlinks, mode bits.

use std::ffi::{CString, OsStr, OsString};
use std::fs::{File, Metadata};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicUsize, Ordering};

/// What separates the entries of PATH and PERL5LIB
pub const PATH_SEP: &str = ":";

/// The file that takes anything and holds nothing
pub const NULL_DEVICE: &str = "/dev/null";

/// Whether two names that differ only in case are one file here. (macOS's default
/// filesystem folds case too, and caravan has always let its archives' entries land as they
/// do there.)
pub const FOLDS_CASE: bool = false;

/// First thing in main, before any thread starts: `caravan install | head` ends quietly, as
/// a Unix tool does, instead of panicking on a closed stdout. Sockets are unaffected: std
/// sends with MSG_NOSIGNAL / SO_NOSIGPIPE.
pub fn init() {
    // SAFETY: called first, before any thread starts.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// The user's home directory, as the environment names it
pub fn home() -> Option<String> {
    std::env::var("HOME").ok()
}

/// Whether a program here reads and writes a file as text, changing its line ends, unless
/// it's told not to (`patch --binary`)
pub const TEXT_MODE_FILES: bool = false;

/// Run `main` on a stack as deep as caravan expects: the main thread's, here
pub fn with_main_stack<T: Send>(main: impl FnOnce() -> T + Send) -> T {
    main()
}

// ---- processes

/// Become `cmd`: only returns when it couldn't be started, with why
pub fn exec(cmd: &mut Command) -> std::io::Error {
    cmd.exec()
}

/// The command that runs `script` as a shell would
pub fn shell(script: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(script);
    c
}

/// A started command and what it starts: its process group when it has its own, the
/// command alone when it runs in caravan's
pub struct Group {
    pid: i32,
    own: bool,
}

/// Start `cmd`; with `own`, in a process group of its own, so everything it starts can be
/// stopped with it (and the terminal's Ctrl-C doesn't reach it)
pub fn spawn_grouped(cmd: &mut Command, own: bool) -> std::io::Result<(Child, Group)> {
    if own {
        cmd.process_group(0);
    }
    let child = cmd.spawn()?;
    let pid = child.id() as i32;
    Ok((child, Group { pid, own }))
}

impl Group {
    /// What `stop_group` takes
    pub fn id(&self) -> isize {
        self.pid as isize
    }

    fn signal(&self, sig: libc::c_int) {
        // SAFETY: signalling the child's own process group; the child alone when it runs
        // in caravan's
        unsafe { libc::kill(if self.own { -self.pid } else { self.pid }, sig) };
    }

    /// Ask it to stop
    pub fn terminate(&self) {
        self.signal(libc::SIGTERM);
    }

    /// Stop it: what's left of the group, which may outlive the command or ignore SIGTERM
    pub fn kill(&self) {
        self.signal(libc::SIGKILL);
    }
}

/// From the interrupt handler: ask the group of a `Group::id` to stop
pub fn stop_group(id: isize) {
    // SAFETY: kill(2) is async-signal-safe
    unsafe {
        libc::kill(-(id as i32), libc::SIGTERM);
    }
}

/// `name` as a file in `dir` that can be run: one with an execute bit
pub fn runnable_in(dir: &Path, name: &OsStr) -> Option<PathBuf> {
    let p = dir.join(name);
    if !p.is_file() {
        return None;
    }
    if let Ok(m) = p.metadata()
        && m.permissions().mode() & 0o111 == 0
    {
        return None;
    }
    Some(p)
}

/// Is a process with this pid running (or one we may not signal)?
pub fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the process exists
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// The command that starts another at utility QoS, on a Mac with efficiency cores: macOS then
/// runs it mostly on those, which leaves the performance cores to the work at the default
/// QoS. Returns None on other systems, and on a Mac without efficiency cores, where utility
/// work only runs slower.
pub fn utility_qos_prefix() -> Option<&'static [&'static str]> {
    #[cfg(target_os = "macos")]
    {
        const TASKPOLICY: &str = "/usr/sbin/taskpolicy";
        static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *OK.get_or_init(|| efficiency_cores() && Path::new(TASKPOLICY).is_file()) {
            return Some(&[TASKPOLICY, "-c", "utility"]);
        }
    }
    None
}

/// Whether this Mac's second kind of core is efficiency cores (an M4's 6 are; an M5 Max's
/// second kind is performance cores, after its super cores)
#[cfg(target_os = "macos")]
fn efficiency_cores() -> bool {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: a NUL-terminated name, and a buffer whose length len says
    let r = unsafe { libc::sysctlbyname(c"hw.perflevel1.name".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    r == 0 && buf[..len.min(buf.len())].starts_with(b"Efficiency")
}

/// Why `what` can't be done on this system, if it can't
pub fn unsupported(_what: &str) -> Option<String> {
    None
}

/// The user's shell, for the commands that start one: $SHELL
pub fn user_shell() -> Option<String> {
    std::env::var("SHELL").ok().filter(|s| !s.is_empty())
}

/// Whether caravan runs as root
pub fn is_root() -> bool {
    // SAFETY: no arguments, no failure
    unsafe { libc::geteuid() == 0 }
}

/// Whether root owns the file
pub fn owned_by_root(m: &Metadata) -> bool {
    m.uid() == 0
}

// ---- the interrupt handler

static ON_INTERRUPT: AtomicUsize = AtomicUsize::new(0);

extern "C" fn handle_signal(sig: libc::c_int) {
    let f = ON_INTERRUPT.load(Ordering::SeqCst);
    if f != 0 {
        // SAFETY: only ever stored from a `fn()` in `on_interrupt`
        let f: fn() = unsafe { std::mem::transmute(f) };
        f();
    }
    // die of the same signal
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
        libc::raise(sig);
    }
}

/// Call `f` when SIGINT, SIGTERM or SIGHUP arrives, in the signal handler (so `f` may only
/// do what's async-signal-safe: the functions below); caravan then dies of that signal
pub fn on_interrupt(f: fn()) {
    ON_INTERRUPT.store(f as usize, Ordering::SeqCst);
    unsafe {
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, handle_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        }
    }
}

/// Run an interactive program on the terminal (a shell) and wait for it. As system(3)
/// does, caravan ignores SIGINT and SIGQUIT meanwhile: a Ctrl-C at the shell's prompt is the
/// shell's, and doesn't end caravan under it. The program gets the default handlers back.
/// They're ignored before the spawn, not after: a program that signals its process group
/// at once (`kill -INT 0`) could otherwise end caravan before it ignores them.
pub fn run_interactive(cmd: &mut std::process::Command) -> std::io::Result<std::process::ExitStatus> {
    use std::os::unix::process::CommandExt;
    // SAFETY: signal(2) is async-signal-safe, as pre_exec requires
    unsafe {
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    // SAFETY: setting and restoring dispositions with signal(2)
    let saved = unsafe { [libc::signal(libc::SIGINT, libc::SIG_IGN), libc::signal(libc::SIGQUIT, libc::SIG_IGN)] };
    let status = cmd.spawn().and_then(|mut child| child.wait());
    unsafe {
        libc::signal(libc::SIGINT, saved[0]);
        libc::signal(libc::SIGQUIT, saved[1]);
    }
    status
}

/// In the handler: write to stderr with write(2)
pub fn stderr_raw(b: &[u8]) {
    // SAFETY: write(2) of a live buffer
    unsafe {
        libc::write(2, b.as_ptr().cast(), b.len());
    }
}

/// In the handler: wait a millisecond with nanosleep(2)
pub fn sleep_1ms_raw() {
    let ts = libc::timespec { tv_sec: 0, tv_nsec: 1_000_000 };
    // SAFETY: nanosleep with a valid timespec and no remainder
    unsafe { libc::nanosleep(&ts, std::ptr::null_mut()) };
}

/// A path made ready for the handler, which may only make system calls: a C string
pub struct RawPath(CString);

impl RawPath {
    pub fn new(p: &Path) -> Option<RawPath> {
        CString::new(p.as_os_str().as_bytes()).ok().map(RawPath)
    }

    /// Replace the file's content with `bytes` (`create`: make it if it's gone). False
    /// when it couldn't be opened.
    pub fn overwrite(&self, bytes: &[u8], create: bool) -> bool {
        // SAFETY: open/write/close with a valid path and a live buffer
        unsafe {
            let fd = if create {
                libc::open(self.0.as_ptr(), libc::O_WRONLY | libc::O_TRUNC | libc::O_CREAT, 0o644 as libc::c_uint)
            } else {
                libc::open(self.0.as_ptr(), libc::O_WRONLY | libc::O_TRUNC)
            };
            if fd < 0 {
                return false;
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
        true
    }

    /// Whether the file was removed
    pub fn unlink(&self) -> bool {
        // SAFETY: a valid NUL-terminated path
        unsafe { libc::unlink(self.0.as_ptr()) == 0 }
    }

    /// Remove a directory tree, by fork and exec of rm, which needs nothing else from this
    /// process. Whether there was one and it's gone.
    pub fn remove_tree(&self) -> bool {
        let p = &self.0;
        // SAFETY: fork, execve and waitpid are async-signal-safe; the argv is static but
        // for the path, which outlives the call
        unsafe {
            if libc::access(p.as_ptr(), libc::F_OK) != 0 {
                return false;
            }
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
    }
}

// ---- locks

/// One flock(2) call for an exclusive lock on `f`: `wait` for it, or fail with WouldBlock
/// when another process holds it. An interrupted wait is `Interrupted`.
pub fn flock(f: &File, wait: bool) -> std::io::Result<()> {
    let op = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
    // SAFETY: flock on an fd this File owns
    if unsafe { libc::flock(f.as_raw_fd(), op) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn funlock(f: &File) {
    // SAFETY: as above
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_UN) };
}

/// The file to lock for the directory `dir`: the directory itself, so nothing is made in it
pub fn open_dir_lock(dir: &Path) -> std::io::Result<File> {
    File::open(dir)
}

/// Let the processes caravan starts inherit `f` (and a lock held on it)
pub fn inherit(f: &File) {
    // SAFETY: fcntl on an fd this File owns
    unsafe {
        let flags = libc::fcntl(f.as_raw_fd(), libc::F_GETFD);
        libc::fcntl(f.as_raw_fd(), libc::F_SETFD, flags & !libc::FD_CLOEXEC);
    }
}

/// Remove a lock file while its lock is held, so whoever opens the path next makes a new
/// one (and `same_file` tells a waiter its file is gone)
pub fn remove_locked(path: &Path) {
    let _ = std::fs::remove_file(path);
}

// ---- files

/// Whether the open file `f` is still the one at `path`
pub fn same_file(f: &File, path: &Path) -> std::io::Result<bool> {
    Ok(match (f.metadata(), std::fs::metadata(path)) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    })
}

/// What tells the file at `path` from every other (following links): device and inode
pub fn file_id(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

/// Modification time: seconds since the epoch, and nanoseconds
pub fn mtime(m: &Metadata) -> (i64, i64) {
    (m.mtime(), m.mtime_nsec())
}

/// When the file or its inode last changed (seconds since the epoch)
pub fn changed(m: &Metadata) -> i64 {
    m.ctime().max(m.mtime())
}

/// The permission bits (and the file type's, as st_mode has them)
pub fn mode(m: &Metadata) -> u32 {
    m.permissions().mode()
}

pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// access(2) with W_OK
pub fn writable(p: &Path) -> bool {
    match CString::new(p.as_os_str().as_bytes()) {
        // SAFETY: a valid NUL-terminated path.
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 },
        Err(_) => false,
    }
}

pub fn symlink(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// `symlink`, for a target that is, or will be, a directory (Windows has to be told)
pub fn symlink_dir(target: impl AsRef<Path>, link: impl AsRef<Path>) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// Remove a symlink, whatever it's to (Windows removes one to a directory as a directory)
pub fn remove_link(link: impl AsRef<Path>) -> std::io::Result<()> {
    std::fs::remove_file(link)
}

pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

/// Exchange two paths atomically (macOS renamex_np RENAME_SWAP, Linux RENAME_EXCHANGE).
pub fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    let ca = CString::new(a.as_os_str().as_bytes())?;
    let cb = CString::new(b.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    // SAFETY: two valid NUL-terminated paths.
    let r = unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) };
    // the raw syscall, not libc's wrapper: musl has no renameat2, so the static musl build
    // wouldn't link
    #[cfg(target_os = "linux")]
    // SAFETY: two valid NUL-terminated paths, relative to the cwd.
    let r = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, cb.as_ptr(), libc::RENAME_EXCHANGE) } as i32;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let r = {
        let _ = (&ca, &cb);
        -1
    };
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Copy a file, as a copy-on-write clone where the filesystem can (APFS; std::fs::copy
/// already uses copy_file_range, which reflinks on Linux filesystems that support it).
pub fn clone_file(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let cf = CString::new(from.as_os_str().as_bytes())?;
        let ct = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: two valid NUL-terminated paths; `to` doesn't exist.
        if unsafe { libc::clonefile(cf.as_ptr(), ct.as_ptr(), 0) } == 0 {
            return Ok(());
        }
        // another dist rolling out in parallel just made it: say so, for the caller to
        // retry, instead of copying over a read-only file (EACCES)
        let e = std::io::Error::last_os_error();
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    std::fs::copy(from, to).map(|_| ())
}

/// A read-only memory map of a whole file.
pub struct Mmap {
    ptr: *const u8,
    len: usize,
}

// SAFETY: the mapping is read-only and never mutated; the file is replaced only by rename.
unsafe impl Send for Mmap {}
unsafe impl Sync for Mmap {}

impl Mmap {
    pub fn open(path: &Path) -> anyhow::Result<Mmap> {
        let f = File::open(path)?;
        let len = f.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Mmap { ptr: std::ptr::null(), len: 0 });
        }
        // SAFETY: a fresh private read-only mapping of an open file of `len` bytes.
        let ptr = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0) };
        if ptr == libc::MAP_FAILED {
            anyhow::bail!("mmap {}: {}", path.display(), std::io::Error::last_os_error());
        }
        Ok(Mmap { ptr: ptr as *const u8, len })
    }

    pub fn as_bytes(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: ptr/len describe a live mapping owned by self.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mmap {
    fn drop(&mut self) {
        if self.len > 0 {
            // SAFETY: unmapping the mapping created in open().
            unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
        }
    }
}

/// Whether `symlink` can fail for want of a privilege
pub const LINKS_MAY_FAIL: bool = false;

pub fn set_file_mode(f: &File, mode: u32) -> std::io::Result<()> {
    f.set_permissions(std::fs::Permissions::from_mode(mode))
}

// ---- the terminal

/// stderr's width, if it's a terminal that says
pub fn terminal_width() -> Option<usize> {
    // SAFETY: TIOCGWINSZ fills a winsize, which is plain data
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    (unsafe { libc::ioctl(2, libc::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0).then_some(ws.ws_col as usize)
}

/// While this lives, what's written to stdout goes to stderr
pub struct StdoutToStderr(libc::c_int);

impl StdoutToStderr {
    pub fn start() -> StdoutToStderr {
        // SAFETY: plain fd calls; fd 1 is restored when this is dropped
        let saved = unsafe { libc::dup(1) };
        if saved >= 0 {
            unsafe { libc::dup2(2, 1) };
        }
        StdoutToStderr(saved)
    }
}

impl Drop for StdoutToStderr {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: the fd `start` saved, closed once
            unsafe {
                libc::dup2(self.0, 1);
                libc::close(self.0);
            }
        }
    }
}

// ---- strings

/// An argument's or a path's bytes, as the system has them
pub fn os_bytes(s: &OsStr) -> &[u8] {
    s.as_bytes()
}

pub fn os_from_bytes(b: Vec<u8>) -> OsString {
    OsString::from_vec(b)
}
