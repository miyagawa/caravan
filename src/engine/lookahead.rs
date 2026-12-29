//! Lookahead: when a dist is unpacked, the requirements its META declares are looked up in
//! the index, downloaded and unpacked on a small pool of I/O threads, and so are theirs,
//! while the builds run. Nothing is configured or built here: a dist is built only when a
//! dependency step asks for it (building guesses costs more than it saves), and that step's
//! fetch then finds the archive unpacked, or waits for the unpack in progress. Only
//! `requires` count, and only what resolves from an index already loaded (the snapshot's or
//! the mirror's 02packages); anything else is left to the dist's own lookup.
//! `CARAVAN_DISABLE=lookahead` turns it off.

use super::*;

/// I/O threads (each downloads and unpacks one archive at a time)
const WORKERS: usize = 8;

/// The archive's unpacked directory once a lookahead fetch finished: `None` if it failed
/// (the dist's own fetch then tries again, with its messages and retries)
pub(super) type AheadCell = Arc<OnceLock<Option<PathBuf>>>;

pub(super) type AheadQueue = Mutex<Option<std::sync::mpsc::Sender<(String, String)>>>;

impl Engine {
    pub(super) fn lookahead_on(&self) -> bool {
        self.opts.jobs > 1 && self.opts.cmd == Cmd::Install && !self.opts.scandeps && !self.opts.settings.disabled("lookahead")
    }

    /// Run the lookahead workers in `s` until `run` returns
    pub(super) fn with_lookahead<'s, 'e, T>(&'s self, s: &'s std::thread::Scope<'s, 'e>, run: impl FnOnce() -> T) -> T {
        if !self.lookahead_on() {
            return run();
        }
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        *self.ahead.lock().unwrap() = Some(tx);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..WORKERS {
            let rx = rx.clone();
            s.spawn(move || {
                loop {
                    let next = rx.lock().unwrap().recv();
                    let Ok((module, version)) = next else { break };
                    // once the install is done the rest of the queue is dropped.
                    // A panic only costs this guess (the dist's own fetch reports it): the
                    // worker goes on, and the scope doesn't panic again when it ends
                    if self.ahead.lock().unwrap().is_some() {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.look_ahead(&module, &version)));
                    }
                }
            });
        }
        let out = run();
        // closes the queue: each worker ends after the archive it's on
        *self.ahead.lock().unwrap() = None;
        out
    }

    /// Queue the requirements `dir`'s META declares (configure, build and runtime, and test
    /// when tests run)
    pub(super) fn queue_requirements(&self, dir: &Path) {
        let Some(tx) = self.ahead.lock().unwrap().clone() else { return };
        let Some((_, meta)) = Meta::load_first(dir, &["META.json", "META.yml"]) else { return };
        let phases: &[&str] = if self.opts.notest { &["configure", "build", "runtime"] } else { &["configure", "build", "runtime", "test"] };
        // one that can't be merged fails when it's built
        for dep in deps_from_prereqs(&meta.prereqs, phases, &["requires".to_string()]).unwrap_or_default() {
            if dep.module != "perl" {
                let _ = tx.send((dep.module, dep.version));
            }
        }
    }

    /// Fetch and unpack the dist `module` resolves to, if nothing has yet, then queue its
    /// requirements
    fn look_ahead(&self, module: &str, version: &str) {
        if !self.ahead_seen.lock().unwrap().insert(module.to_string()) || self.state.lock().unwrap().modules.contains_key(module) {
            return;
        }
        if self.picker.cpanfile.get().is_some_and(|cf| cf.options_for(module).is_some()) || self.opts.settings.cooldown().applies(module, None) {
            return;
        }
        if self.check_module(module, version).0 {
            return;
        }
        let Some(dist) = self.picker.peek(module, version) else { return };
        if dist.dist == "perl" || self.prebuilt(&dist).is_some() || self.state.lock().unwrap().dists.contains_key(&dist.distvname) {
            return;
        }
        let Some(uri) = with_cpan_fallback(&dist.uris).into_iter().next() else { return };
        let filename = dist.filename.rsplit('/').next().unwrap_or(&dist.filename);
        let name = work_name(&dist, filename);
        let cell = {
            let mut cells = self.ahead_cells.lock().unwrap();
            if cells.contains_key(&name) {
                return;
            }
            cells.entry(name.clone()).or_default().clone()
        };
        crate::trace::mark(|| format!("ahead {name} for {module}"));
        if let Some(dir) = cell.get_or_init(|| self.fetch_ahead(&dist, &uri, &name, 0)) {
            self.queue_requirements(dir);
        }
    }

    /// The unpacked archive a lookahead fetched or is fetching for `name` (`work_name`): waits
    /// for one in progress. None when there's none, or it failed.
    pub(super) fn fetched_ahead(&self, dist: &Dist, uri: &str, name: &str, level: usize) -> Option<PathBuf> {
        let cell = self.ahead_cells.lock().unwrap().get(name)?.clone();
        cell.get_or_init(|| self.fetch_ahead(dist, uri, name, level)).clone()
    }

    /// Download (once) and unpack `uri`, quietly: a failure is reported by the dist's own fetch
    fn fetch_ahead(&self, dist: &Dist, uri: &str, name: &str, level: usize) -> Option<PathBuf> {
        let dest = self.work_path(name).ok()?;
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !self.download_cached(dist, uri, &dest).ok()? {
            return None;
        }
        crate::trace::mark(|| format!("fetched {name} (ahead)"));
        // nothing of a forged archive is unpacked, where a good one goes next. The dist's own
        // fetch gets the same answer, and reports it
        if dist.pathname.as_ref().is_some_and(|p| self.checks_signature(p, uri)) {
            let got = crate::perls::sha256_file(&dest).ok()?;
            self.check_signature(dist, uri, &got)?.ok()?;
        }
        let udir = self.unpack_dir(name);
        let _ = std::fs::create_dir_all(&udir);
        let dir = {
            let _g = self.unpack_sem.acquire_at(level);
            crate::unpack::unpack(&dest, &udir, &self.opts.settings).inspect_err(|_| _ = std::fs::remove_dir_all(&udir)).ok()?
        };
        crate::trace::mark(|| format!("unpacked {name} (ahead)"));
        Some(dir)
    }
}
