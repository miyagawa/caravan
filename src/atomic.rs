//! Writing files so that a reader sees the old content or the new, never part of either:
//! each file is written to a temp name beside it and renamed over it. The temp names are
//! unique per process, thread and call, so concurrent writers (threads share the pid)
//! never write into each other's temp file.

use std::io::Write;
use std::path::{Path, PathBuf};

/// A name beside `path` that no other process, thread or call uses:
/// `.<name>.tmp.<pid>.<thread>.<n>`
pub fn temp_path(path: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // ThreadId's number isn't public (stable): its Debug form is `ThreadId(N)`
    let thread: String = format!("{:?}", std::thread::current().id()).chars().filter(char::is_ascii_digit).collect();
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.tmp.{}.{thread}.{n}", std::process::id()))
}

/// Write `bytes` to a temp file beside `path` (flushed to disk with `sync`); the caller
/// renames it. The temp file is removed on an error.
fn write_temp(path: &Path, bytes: &[u8], sync: bool) -> std::io::Result<PathBuf> {
    let tmp = temp_path(path);
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        if sync {
            f.sync_all()?;
        }
        Ok(())
    });
    match written {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// fsync `dir`, so the renames into it reach the disk
fn sync_dir(dir: &Path) {
    if let Ok(d) = std::fs::File::open(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) {
        let _ = d.sync_all();
    }
}

/// The file a write through `path` replaces: the one a symbolic link names (a snapshot
/// kept in a shared directory), so the link stays and its target is what changes. A link
/// to a file that isn't there yet names where it's made; a relative target is the link's
/// directory's.
fn link_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut at = path.to_path_buf();
    // as the kernel: so many links, then it's a loop
    for _ in 0..40 {
        match std::fs::read_link(&at) {
            Ok(to) => at = at.parent().unwrap_or(Path::new("")).join(to),
            Err(_) => return Ok(at),
        }
    }
    Err(std::io::Error::other(format!("{}: too many levels of symbolic links", path.display())))
}

/// The temp file for `path` with `bytes`, with the permissions of the file it replaces
fn write_replacement(path: &Path, bytes: &[u8], sync: bool) -> std::io::Result<PathBuf> {
    let tmp = write_temp(path, bytes, sync)?;
    if let Ok(m) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    Ok(tmp)
}

/// Replace `path` with `bytes` atomically: a temp file beside it, renamed over it. With
/// `sync`, the data is on disk before the rename, and the rename after it. `path` itself is
/// replaced, a symbolic link too (`publish` writes through one where asked), and a replaced
/// file's permissions are kept.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>, sync: bool) -> std::io::Result<()> {
    let tmp = write_replacement(path, bytes.as_ref(), sync)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if sync && let Some(d) = path.parent() {
        sync_dir(d);
    }
    Ok(())
}

/// Publish files that belong together (a snapshot, its checksums, the env that records its
/// hash): every new content is written to its temp file first, and only once all are
/// written are they renamed into place, in the order given. A write error leaves every
/// file as it was; a file whose content is already `bytes` is left alone (and its mtime).
/// Put the file that makes the others count last: a crash between renames leaves the
/// earlier ones new and the later ones old.
///
/// A path in `through_links` that's a symbolic link is written through: the file it names
/// is replaced (or made), and the link stays. Any other path is replaced itself.
pub fn publish(files: &[(&Path, &[u8])], through_links: &[&Path], sync: bool) -> std::io::Result<()> {
    let changed: Vec<&(&Path, &[u8])> = files.iter().filter(|(p, b)| std::fs::read(p).ok().as_deref() != Some(*b)).collect();
    let mut temps: Vec<(PathBuf, PathBuf)> = vec![];
    let cleanup = |temps: &[(PathBuf, PathBuf)]| {
        for (t, _) in temps {
            let _ = std::fs::remove_file(t);
        }
    };
    for (path, bytes) in &changed {
        let target = if through_links.contains(path) { link_target(path) } else { Ok(path.to_path_buf()) };
        let path = target.as_deref().unwrap_or(path);
        match target.as_ref().map_err(|e| std::io::Error::new(e.kind(), e.to_string())).and_then(|p| write_replacement(p, bytes, sync)) {
            Ok(t) => temps.push((t, path.to_path_buf())),
            Err(e) => {
                cleanup(&temps);
                return Err(std::io::Error::new(e.kind(), format!("{}: {e}", path.display())));
            }
        }
    }
    for (i, (tmp, path)) in temps.iter().enumerate() {
        if let Err(e) = std::fs::rename(tmp, path) {
            cleanup(&temps[i..]);
            return Err(std::io::Error::new(e.kind(), format!("{}: {e}", path.display())));
        }
    }
    if sync {
        let mut dirs: Vec<&Path> = temps.iter().filter_map(|(_, p)| p.parent()).collect();
        dirs.dedup();
        for d in dirs {
            sync_dir(d);
        }
    }
    Ok(())
}

/// Replace `path`, an existing file, with `bytes`, keeping its permissions: as
/// `write_atomic`, for a file rewritten in place (a script's #! line, a relinked binary)
pub fn rewrite(path: &Path, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let tmp = write_replacement(path, bytes.as_ref(), false)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// An flock(2) on a file (made if needed), released when dropped
pub struct FileLock(std::fs::File);

impl FileLock {
    /// Wait for the lock on `path`
    pub fn take(path: &Path) -> std::io::Result<FileLock> {
        Self::take_or(path, || {})
    }

    /// Wait for the lock on `path`, calling `waiting` first when another process holds it
    pub fn take_or(path: &Path, waiting: impl FnOnce()) -> std::io::Result<FileLock> {
        use std::os::fd::AsRawFd;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
        // SAFETY: flock on an fd this File owns
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            waiting();
            if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(FileLock(f))
    }

    /// Wait for the lock on the directory `dir` itself: nothing is made in it. The processes
    /// started while it's held inherit it, so one that outlives a killed bead still holds
    /// the lock while it works.
    pub fn take_dir(dir: &Path) -> std::io::Result<FileLock> {
        use std::os::fd::AsRawFd;
        let lock = FileLock::lock_dir(dir)?;
        let f = &lock.0;
        // SAFETY: fcntl on an fd this File owns
        unsafe {
            let flags = libc::fcntl(f.as_raw_fd(), libc::F_GETFD);
            libc::fcntl(f.as_raw_fd(), libc::F_SETFD, flags & !libc::FD_CLOEXEC);
        }
        Ok(lock)
    }

    /// Wait for the lock on the directory `dir` itself, for this process alone: the
    /// processes it starts don't inherit it
    pub fn lock_dir(dir: &Path) -> std::io::Result<FileLock> {
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open(dir)?;
        // SAFETY: flock on an fd this File owns
        unsafe {
            while libc::flock(f.as_raw_fd(), libc::LOCK_EX) != 0 {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
        Ok(FileLock(f))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: as above
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bead-atomic-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn temp_paths_are_unique_across_threads() {
        let p = Path::new("/x/cpanfile.snapshot");
        let all: Vec<PathBuf> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8).map(|_| s.spawn(|| (0..100).map(|_| temp_path(p)).collect::<Vec<_>>())).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        let set: std::collections::HashSet<&PathBuf> = all.iter().collect();
        assert_eq!(set.len(), all.len());
        assert!(all.iter().all(|t| t.parent() == p.parent() && t.file_name().unwrap().to_string_lossy().starts_with(".cpanfile.snapshot.tmp.")), "{:?}", all[0]);
    }

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp() {
        let d = dir("write");
        let f = d.join("a.json");
        write_atomic(&f, "one", false).unwrap();
        write_atomic(&f, b"two".as_slice(), true).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
        assert_eq!(names(&d), ["a.json"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn write_atomic_error_keeps_the_old_file() {
        let d = dir("werr");
        // a directory where the file goes: the rename fails, the temp is removed
        let f = d.join("taken");
        std::fs::create_dir(&f).unwrap();
        std::fs::write(f.join("x"), "").unwrap();
        assert!(write_atomic(&f, "new", false).is_err());
        assert_eq!(names(&d), ["taken"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn concurrent_writers_each_leave_a_whole_file() {
        let d = dir("conc");
        let f = d.join("index");
        std::thread::scope(|s| {
            for i in 0..8 {
                let f = &f;
                s.spawn(move || {
                    for _ in 0..50 {
                        write_atomic(f, format!("{i}").repeat(4096), false).unwrap();
                    }
                });
            }
        });
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text.len(), 4096);
        assert!(text.chars().all(|c| c == text.chars().next().unwrap()));
        assert_eq!(names(&d), ["index"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn publish_writes_all_or_none() {
        let d = dir("publish");
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "old a").unwrap();
        std::fs::write(&b, "old b").unwrap();
        publish(&[(&a, b"new a"), (&b, b"new b")], &[], true).unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new b");

        // the second file's temp can't be written (its directory is gone): neither changes
        let c = d.join("gone").join("c");
        assert!(publish(&[(&a, b"newer a"), (&c, b"c")], &[], false).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new a");
        assert_eq!(names(&d), ["a", "b"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// only a path `publish` is told to write through is written through its link, one
    /// whose file isn't there yet included; any other write replaces the link itself
    #[test]
    fn links_are_followed_only_where_asked() {
        let d = dir("links");
        std::fs::create_dir_all(d.join("shared")).unwrap();
        let (kept, snap, state) = (d.join("shared/kept"), d.join("snapshot"), d.join("state"));
        std::fs::write(&kept, "theirs").unwrap();
        std::os::unix::fs::symlink("shared/kept", &state).unwrap();
        // a relative link to a file that doesn't exist yet
        std::os::unix::fs::symlink("shared/snapshot", &snap).unwrap();
        publish(&[(&snap, b"pins"), (&state, b"state")], &[&snap], false).unwrap();
        assert!(std::fs::symlink_metadata(&snap).unwrap().file_type().is_symlink(), "the snapshot's link stays");
        assert_eq!(std::fs::read_to_string(d.join("shared/snapshot")).unwrap(), "pins");
        assert!(std::fs::symlink_metadata(&state).unwrap().file_type().is_file(), "a file not written through replaces its link");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "theirs", "and what the link named is untouched");

        let cache = d.join("cache");
        std::os::unix::fs::symlink("shared/kept", &cache).unwrap();
        write_atomic(&cache, "mine", false).unwrap();
        assert!(std::fs::symlink_metadata(&cache).unwrap().file_type().is_file());
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "theirs");

        let (a, b) = (d.join("a"), d.join("b"));
        std::os::unix::fs::symlink("b", &a).unwrap();
        std::os::unix::fs::symlink("a", &b).unwrap();
        assert!(publish(&[(&a, b"x")], &[&a], false).is_err(), "a loop of links is an error");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn publish_leaves_unchanged_files_alone() {
        let d = dir("same");
        let a = d.join("a");
        std::fs::write(&a, "same").unwrap();
        let before = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        publish(&[(&a, b"same")], &[], false).unwrap();
        assert_eq!(std::fs::metadata(&a).unwrap().modified().unwrap(), before);
        let _ = std::fs::remove_dir_all(&d);
    }
}
