//! cpanfile.snapshot.sha256: the archives' hashes, written next to the snapshot and checked by `caravan install --frozen`.

use super::*;

impl App {
    pub(super) fn integrity_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sha256", self.snapshot_path().display()))
    }

    /// The hashes cpanfile.snapshot.sha256 locks for these artifacts, so that the same bytes
    /// get installed everywhere: the archive hash of each one with a pathname, as the
    /// artifact records it, else of the archive in the download cache, else the file's
    /// entry for it (one with none of these is left out); an error if an artifact was built
    /// from other bytes than the lock says. The file is kept beside the snapshot, as
    /// Carton's parser rejects unknown keys in it.
    pub(super) fn locked_hashes(&self, artifacts: &[&Artifact]) -> Result<BTreeMap<String, String>> {
        let path = self.integrity_path();
        if !integrity_enabled() {
            return Ok(BTreeMap::new());
        }
        let old = read_integrity(&path)?;
        let mut new = BTreeMap::new();
        for a in artifacts {
            let p = a.pathname();
            if p.is_empty() {
                continue;
            }
            // an artifact built before caravan recorded hashes: the archive in the download cache
            let got = a.sha256().map(String::from).or_else(|| self.cached_archives(p).first().and_then(|f| crate::perls::sha256_file(f).ok()));
            match (got, old.get(&crate::dist::expand_pause_path(p)).cloned()) {
                (Some(got), Some(want)) if got != want => bail!(
                    "the artifact {} was built from an archive with sha256 {got}, but {} says {want}. Check where the archive came from; {}\n",
                    a.distname(),
                    path.display(),
                    self.reinstall_hint(&path)
                ),
                (Some(h), _) | (None, Some(h)) => {
                    new.insert(p.to_string(), h);
                }
                (None, None) => {}
            }
        }
        Ok(new)
    }

    /// --frozen: the artifacts must match the lock's hashes; nothing is written. `snapshot`
    /// is the one the install resolved, cpanfile.snapshot as it is (--frozen doesn't change it).
    pub(super) fn check_integrity_only(&self, artifacts: &[&Artifact], snapshot: Option<&Snapshot>) -> Result<()> {
        if integrity_enabled() {
            // more than one index: an archive could come from either, and only its
            // hash says it's the one the snapshot was made with
            let indexes = self.index_set().is_some_and(|s| s.has_others());
            // nothing to check the archives against: say so, a CI run counts on it
            if !self.integrity_path().exists() {
                if indexes {
                    bail!(
                        "There's no {}, and with --frozen an install from more than one package index needs it: an archive could come from either index, and its hash says which. Run `caravan install` without --frozen to write it, and commit it\n",
                        self.integrity_path().display()
                    );
                }
                // once a run: caravan test-deps --frozen checks after the install it starts with
                static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    eprintln!("! There's no cpanfile.snapshot.sha256, so the archives aren't checked. Run `caravan install` without --frozen to write it, and commit it.");
                }
            }
            self.check_locked_paths(artifacts, snapshot)?;
            if indexes {
                let lock = read_integrity(&self.integrity_path())?;
                if let Some(a) = artifacts.iter().find(|a| !a.pathname().is_empty() && !lock.keys().any(|k| same_pause_path(k, a.pathname()))) {
                    bail!(
                        "{} has no hash for {} ({}), and with --frozen an install from more than one package index needs every archive's: run `caravan install` without --frozen to write it, and commit it.\n",
                        self.integrity_path().display(),
                        a.pathname(),
                        a.distname()
                    );
                }
            }
            self.locked_hashes(artifacts)?;
        }
        Ok(())
    }

    /// --frozen: an artifact of a dist the snapshot locks must be built from the snapshot's
    /// archive. Its hash is locked by that pathname, so a build of another author's dist of
    /// the same name and version would have nothing to be checked against: refused when the
    /// lock has a hash for the snapshot's archive.
    pub(super) fn check_locked_paths(&self, artifacts: &[&Artifact], snapshot: Option<&Snapshot>) -> Result<()> {
        let Some(snapshot) = snapshot else { return Ok(()) };
        let lock = read_integrity(&self.integrity_path())?;
        let locked: HashMap<&str, String> = snapshot.dists.iter().filter(|d| !d.pathname.is_empty()).map(|d| (d.name.as_str(), crate::dist::expand_pause_path(&d.pathname))).collect();
        // an install publishes the .sha256 before the snapshot (Publication): cut short
        // between the two renames, the .sha256 hashes archives the snapshot doesn't have
        let in_snapshot: HashSet<String> = snapshot.dists.iter().map(|d| crate::dist::expand_pause_path(&d.pathname)).collect();
        let mut extra: Vec<&str> = lock.keys().map(String::as_str).filter(|p| !in_snapshot.contains(&crate::dist::expand_pause_path(p))).collect();
        if !extra.is_empty() {
            extra.sort();
            let more = if extra.len() > 1 { format!(" and {} more", extra.len() - 1) } else { String::new() };
            bail!(
                "{} lists {}{more}, which {} doesn't have: the two don't belong together. An install cut short between writing them leaves the .sha256 new and the snapshot old. Run `caravan install` without --frozen to write both again, or restore both from version control\n",
                self.integrity_path().display(),
                extra[0],
                self.snapshot_path().display(),
            );
        }
        for a in artifacts {
            let Some(want) = locked.get(a.distname().as_str()) else { continue };
            if !same_pause_path(a.pathname(), want) && lock.contains_key(want) {
                let got = if a.pathname().is_empty() { "another source".to_string() } else { a.pathname().to_string() };
                bail!(
                    "the artifact {} was built from {got}, but cpanfile.snapshot locks {want} and {} has its hash. {}\n",
                    a.distname(),
                    self.integrity_path().display(),
                    capitalize(&self.reinstall_hint(&self.integrity_path()))
                );
            }
        }
        Ok(())
    }

    /// cpanfile.snapshot.sha256 for `artifacts` and the `kept` pins' old hashes, staged;
    /// an error if an artifact was built from other bytes than the lock says
    pub(super) fn stage_integrity(&self, artifacts: &[&Artifact], kept: &[String], publication: &mut Publication) -> Result<()> {
        if !integrity_enabled() {
            return Ok(());
        }
        let path = self.integrity_path();
        let old = read_integrity(&path)?;
        let mut new = self.locked_hashes(artifacts)?;
        for p in kept {
            if let Some(h) = old.get(&crate::dist::expand_pause_path(p)) {
                new.insert(p.clone(), h.clone());
            }
        }
        if new.is_empty() && !path.exists() {
            return Ok(());
        }
        let text: String = new.iter().map(|(p, h)| format!("{h}  {p}\n")).collect();
        publication.add(path, text);
        Ok(())
    }
}

/// Integrity hashes (cpanfile.snapshot.sha256) are on unless CARAVAN_NO_INTEGRITY is set.
pub(super) fn integrity_enabled() -> bool {
    std::env::var_os("CARAVAN_NO_INTEGRITY").is_none_or(|v| v.is_empty() || v == "0")
}

/// cpanfile.snapshot.sha256's `<sha256>  <pathname>` lines, as pathname => hash. No file is
/// no lock; any other read error, or a line that isn't one of those (blank lines are
/// skipped), is an error rather than a lock that checks nothing.
pub(super) fn read_integrity(path: &Path) -> Result<HashMap<String, String>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(e) => bail!("Can't read {}: {e}\n", path.display()),
    };
    parse_integrity(&text).map_err(|e| anyhow!("{}: {e}\n", path.display()))
}

pub(super) fn parse_integrity(text: &str) -> Result<HashMap<String, String>, String> {
    let mut m = HashMap::new();
    for (n, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let (h, p) = l.split_once("  ").map(|(h, p)| (h.trim(), p.trim())).ok_or_else(|| format!("line {} isn't `<sha256>  <pathname>`", n + 1))?;
        if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) || p.is_empty() {
            return Err(format!("line {} isn't `<sha256>  <pathname>`", n + 1));
        }
        // keyed by the full PAUSE path: `AUTHOR/Foo-1.tar.gz` and `A/AU/AUTHOR/Foo-1.tar.gz`
        // are one archive, with one hash
        let p = crate::dist::expand_pause_path(p);
        if let Some(old) = m.insert(p.clone(), h.to_ascii_lowercase())
            && old != h.to_ascii_lowercase()
        {
            return Err(format!("{p} is listed twice, with different hashes"));
        }
    }
    Ok(m)
}
