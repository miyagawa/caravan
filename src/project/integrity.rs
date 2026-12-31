//! cpanfile.snapshot.sha256: the archives' hashes, written next to the snapshot and checked by `caravan install --frozen`.

use super::*;

impl App {
    pub(super) fn integrity_path(&self) -> PathBuf {
        PathBuf::from(format!("{}.sha256", self.snapshot_path().display()))
    }

    /// The hash of the archive `a` was built from. One built before caravan recorded hashes: of
    /// the archive its own mirrors have in the download cache.
    fn archive_hash(&self, a: &Artifact) -> Option<String> {
        a.sha256().map(String::from).or_else(|| self.cached_archives(a.pathname()).first().and_then(|f| crate::perls::sha256_file(f).ok()))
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
            match (self.archive_hash(a), old.get(&crate::dist::expand_pause_path(p)).cloned()) {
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

    /// `verify-pause-signatures = true`: PAUSE's signature must say an archive is right before its hash is recorded
    pub(super) fn requires_signatures(&self) -> bool {
        integrity_enabled() && crate::pause::required(self.ctx.toml())
    }

    /// With the signatures required, the hashes about to be recorded for the first time. The
    /// engine has checked what it downloaded; a build made before, by another project or
    /// `caravan lib install`, is checked here.
    pub(super) fn check_signatures(&self, artifacts: &[&Artifact]) -> Result<()> {
        if self.state.frozen.get() || !self.requires_signatures() {
            return Ok(());
        }
        let old = read_integrity(&self.integrity_path())?;
        // the build's archive hash, where locked_hashes finds it
        let new: Vec<(&&Artifact, Option<String>)> = artifacts
            .iter()
            .filter(|a| !a.pathname().is_empty() && !old.contains_key(&crate::dist::expand_pause_path(a.pathname())))
            .map(|a| (a, self.archive_hash(a)))
            .collect();
        let (http, only_public) = (&self.http, self.only_public());
        let answers = std::sync::Mutex::new(vec![]);
        crate::sync::par_for(&new, |(a, h)| {
            let bad = crate::pause::check_build(http, &cache_dir(), a, h.as_deref(), only_public).err();
            answers.lock().unwrap().push(bad.map(|e| format!("{}\n  built before in {}\n", e.why, a.path.display())));
        });
        let answers = answers.into_inner().unwrap();
        // a check that panicked gave no answer
        if answers.len() != new.len() {
            bail!("The archives' signatures couldn't be checked\n");
        }
        let mut bad: Vec<String> = answers.into_iter().flatten().collect();
        bad.sort();
        if !bad.is_empty() {
            let bad = bad.concat();
            bail!("{bad}Nothing is installed or recorded. Check where these archives came from. To build one again from a new download, remove its directory\n{}", crate::pause::install_note(&bad));
        }
        Ok(())
    }

    /// Whether everything the project installs comes from public CPAN: no private index, `mirror`
    /// or `url` elsewhere. A cpanfile that can't be read names none, so `caravan audit` without
    /// one fails a wrong hash.
    pub(super) fn only_public(&self) -> bool {
        let public = |u: &Option<String>| u.as_deref().is_none_or(crate::indexes::public_cpan);
        !self.index_set().is_some_and(|s| s.has_private()) && self.cpanfile().ok().is_none_or(|cf| cf.options.values().all(|o| public(&o.mirror) && public(&o.url)))
    }

    /// `caravan audit` with the signatures required: the hashes in cpanfile.snapshot.sha256, against
    /// PAUSE's signed CHECKSUMS. None when they aren't, there are none, or another index replaces
    /// public CPAN. An archive CPAN doesn't list may be a private index's, if the project has one:
    /// not checked, rather than failed.
    pub(super) fn audit_archives(&self, offline: bool) -> Result<Option<crate::audit::Archives>> {
        use crate::pause::Kind;
        if !self.requires_signatures() {
            return Ok(None);
        }
        let lock = read_integrity(&self.integrity_path())?;
        // the default index is never the cpanfile's to set
        if lock.is_empty() || crate::indexes::for_run(None, self.ctx.toml()).map_err(|e| anyhow!("{e}\n"))?.replaces_cpan() {
            return Ok(None);
        }
        let mut paths: Vec<&String> = lock.keys().collect();
        paths.sort();
        let http = &self.http;
        let answers = std::sync::Mutex::new(HashMap::new());
        crate::sync::par_for(&paths, |p| {
            let r = crate::pause::check(http, &cache_dir(), p, &lock[*p], true, offline);
            answers.lock().unwrap().insert(p.to_string(), r);
        });
        let mut answers = answers.into_inner().unwrap();
        // the cpanfile is read (perl runs it) only when an archive's index matters
        let only_public = std::cell::OnceCell::new();
        let mut out = crate::audit::Archives::default();
        for p in paths {
            match answers.remove(p) {
                Some(Ok(())) => out.signed += 1,
                Some(Err(e)) if e.kind == Kind::Unavailable => out.unchecked.push((p.clone(), e.why)),
                Some(Err(e)) if !*only_public.get_or_init(|| self.only_public()) => out.unchecked.push((p.clone(), format!("it may come from another index: {}", e.why))),
                Some(Err(e)) => out.failed.push((p.clone(), e.why)),
                None => out.unchecked.push((p.clone(), "the check failed".into())),
            }
        }
        Ok(Some(out))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrity_lines() {
        let h = "a".repeat(64);
        let ok = parse_integrity(&format!("{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n\n{h}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(ok.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        assert!(parse_integrity("not a hash line\n").unwrap_err().contains("line 1"));
        assert!(parse_integrity(&format!("{}  X/Foo-1.tar.gz\n", "z".repeat(64))).is_err());
        let two = format!("{h}  X/Foo-1.tar.gz\n{}  X/Foo-1.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&two).unwrap_err().contains("listed twice"));
        // a short PAUSE path is the same archive: keyed by the full one, and a second
        // spelling with another hash is a conflict
        let short = parse_integrity(&format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n")).unwrap();
        assert_eq!(short.get("E/ET/ETHER/Try-Tiny-0.32.tar.gz"), Some(&h));
        let both = format!("{h}  ETHER/Try-Tiny-0.32.tar.gz\n{}  E/ET/ETHER/Try-Tiny-0.32.tar.gz\n", "b".repeat(64));
        assert!(parse_integrity(&both).unwrap_err().contains("listed twice"));
    }
}
