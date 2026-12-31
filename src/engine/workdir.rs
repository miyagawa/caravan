//! A run's work directory under `~/.caravan/work`, and its logs.

use super::*;

pub(super) fn dist_log_key(dist: &Dist, name: &str) -> String {
    if let Some(d) = &dist.dir {
        return format!("dir:{}", d.display());
    }
    if let Some(g) = &dist.git {
        return format!("git:{g}#{}", dist.git_rev.as_deref().or(dist.git_ref.as_deref()).unwrap_or(""));
    }
    if let Some(p) = &dist.pathname {
        return format!("pause:{p}");
    }
    match dist.uris.first() {
        Some(u) => format!("url:{u}"),
        None => format!("name:{name}"),
    }
}

/// `taken` is in lower case, so a case-insensitive file system's one file isn't given twice. build.log,
/// the run's, is never a dist's.
pub(super) fn new_log_file(dir: &Path, name: &str, taken: &mut HashSet<String>) -> std::io::Result<PathBuf> {
    let base = sanitize(name);
    for n in 1u32.. {
        let file = if n == 1 { format!("{base}.log") } else { format!("{base}-{n}.log") };
        let lower = file.to_lowercase();
        if lower == "build.log" || taken.contains(&lower) {
            continue;
        }
        let path = dir.join(&file);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                taken.insert(lower);
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                taken.insert(lower);
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// `<epoch>.<pid>`, as cpanm names it
pub(super) fn new_work_dir(work: &Path, now: u64) -> std::io::Result<PathBuf> {
    new_run_dir(work, "", now)
}

/// Made exclusively: two runs never share one
pub(crate) fn new_run_dir(work: &Path, prefix: &str, now: u64) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(work)?;
    let pid = std::process::id();
    for n in 0u32.. {
        let base = if n == 0 { work.join(format!("{prefix}{now}.{pid}")) } else { work.join(format!("{prefix}{now}.{pid}.{n}")) };
        match std::fs::create_dir(&base) {
            Ok(()) => return Ok(base),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

/// cpanm's --auto-cleanup; 0 keeps them all
pub(super) fn prune_work_dirs(work: &Path, days: u64) {
    if days == 0 {
        return;
    }
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(Duration::from_secs(days * 86400)) else { return };
    prune_work_dirs_before(work, cutoff);
}

pub(super) fn prune_work_dirs_before(work: &Path, cutoff: std::time::SystemTime) {
    let Ok(rd) = std::fs::read_dir(work) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let named_like_run = name.to_str().is_some_and(|n| n.contains('.') && n.split('.').all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit())));
        let old = e.metadata().ok().filter(|m| m.is_dir()).and_then(|m| m.modified().ok()).is_some_and(|t| t < cutoff);
        if named_like_run && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl Engine {
    pub fn log_path(&self) -> PathBuf {
        self.log.path.clone()
    }

    pub fn failed_logs(&self) -> Vec<(String, PathBuf)> {
        self.log.failed_dists()
    }

    /// One file for each source (`Foo-2.log` when another source has the name), the same file each time
    /// the run builds that source again
    pub(super) fn open_dist_log(&self, job: &mut Job, dist: &Dist, name: &str) {
        if name.is_empty() {
            return;
        }
        let key = dist_log_key(dist, name);
        if job.dist_log.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        let file = {
            let mut logs = self.dist_logs.lock().unwrap();
            let (by_key, taken) = &mut *logs;
            match by_key.get(&key) {
                Some(f) => Ok(f.clone()),
                None => match new_log_file(&self.log_dir, name, taken) {
                    Ok(path) => {
                        let f = crate::log::DistLogFile { name: name.to_string(), key: key.clone(), path };
                        by_key.insert(key, f.clone());
                        Ok(f)
                    }
                    Err(e) => Err(e),
                },
            }
        };
        let opened = file.and_then(|f| crate::log::set_dist_log(Some(&f)).map(|()| f));
        match opened {
            Ok(f) => {
                self.log.log_run(&format!("{name}'s build log is {}\n", f.path.display()));
                job.dist_log = Some(f);
            }
            Err(e) => {
                let _ = crate::log::set_dist_log(None);
                job.dist_log = None;
                self.log.log_run(&format!("! Couldn't make a build log for {name}: {e}\n"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_dirs_in_the_same_second_differ() {
        let w = crate::testutil::TempDir::new("workdir");
        let a = new_work_dir(&w, 1000).unwrap();
        let b = new_work_dir(&w, 1000).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.file_name().unwrap().to_string_lossy(), format!("1000.{}", std::process::id()));
        assert_eq!(b.file_name().unwrap().to_string_lossy(), format!("1000.{}.1", std::process::id()));
        std::fs::create_dir(w.join("keep")).unwrap();
        prune_work_dirs(&w, 1);
        assert_eq!(std::fs::read_dir(&w).unwrap().count(), 3, "a day hasn't passed");
        // (a directory's date can't be set through std on Windows)
        #[cfg(unix)]
        {
            let old = std::time::SystemTime::now() - Duration::from_secs(3 * 86400);
            for d in [&a, &b] {
                std::fs::File::open(d).unwrap().set_modified(old).unwrap();
            }
            prune_work_dirs(&w, 1);
        }
        prune_work_dirs_before(&w, std::time::SystemTime::now() + Duration::from_secs(3600));
        let left: Vec<String> = std::fs::read_dir(&w).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["keep"]);
    }

    #[test]
    fn dist_log_files_never_clash() {
        let w = crate::testutil::TempDir::new("distlogs");
        std::fs::write(w.join("build.log"), "run").unwrap();
        let mut taken = HashSet::new();
        let mut name = |n: &str| new_log_file(&w, n, &mut taken).unwrap().file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name("Foo"), "Foo.log");
        assert_eq!(name("Foo"), "Foo-2.log");
        assert_eq!(name("foo"), "foo-3.log", "Foo.log and foo.log are one file on a case-insensitive file system");
        assert_eq!(name("Bar Baz"), "Bar_Baz.log");
        assert_eq!(name("Bar/Baz"), "Bar_Baz-2.log");
        assert_eq!(name("Build"), "Build-2.log", "never the run's build.log");
        std::fs::write(w.join("Qux.log"), "x").unwrap();
        assert_eq!(name("Qux"), "Qux-2.log");
        assert_eq!(std::fs::read_to_string(w.join("build.log")).unwrap(), "run");
        let _ = std::fs::remove_dir_all(&w);

        let dir = |d: &str| Dist { dir: Some(PathBuf::from(d)), ..Dist::empty(crate::dist::Source::Cpan) };
        assert_ne!(dist_log_key(&dir("./a/Foo"), "Foo"), dist_log_key(&dir("./b/Foo"), "Foo"));
        let pause = Dist { pathname: Some("A/AU/AUTHOR/Foo-1.0.tar.gz".into()), ..Dist::empty(crate::dist::Source::Cpan) };
        assert_eq!(dist_log_key(&pause, "Foo-1.0"), "pause:A/AU/AUTHOR/Foo-1.0.tar.gz");
    }
}
