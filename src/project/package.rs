//! `caravan package` and vendor/cache: the archives of the resolved set (build tools too) with
//! an 02packages index, where a dist's archive is found again, and `--cached`'s check.

use super::*;

/// package => (version, pathname), from the resolved artifacts
pub(super) fn index_packages(g: &ResolvedGraph) -> BTreeMap<String, (Option<String>, String)> {
    let mut pkgs = BTreeMap::new();
    for (a, _) in g.artifacts() {
        for (pkg, v) in a.provides() {
            pkgs.insert(pkg.clone(), (v.clone(), a.pathname().to_string()));
        }
    }
    pkgs
}

pub(super) fn sorted_ci(m: &BTreeMap<String, (Option<String>, String)>) -> Vec<(&String, &(Option<String>, String))> {
    let mut v: Vec<_> = m.iter().collect();
    v.sort_by_key(|(k, _)| k.to_lowercase());
    v
}

/// A 02packages.details.txt as Carton::Index writes it.
pub(super) fn packages_index(pkgs: &BTreeMap<String, (Option<String>, String)>, generator: &str) -> String {
    let mut out = format!(
        "File:         02packages.details.txt\nURL:          http://www.perl.com/CPAN/modules/02packages.details.txt\nDescription:  Package names found in cpanfile.snapshot\nColumns:      package name, version, path\nIntended-For: Automated fetch routines, namespace documentation.\nWritten-By:   {}\nLine-Count:   {}\nLast-Updated: {}\n\n",
        generator,
        pkgs.len(),
        crate::http::httpdate(std::time::SystemTime::now())
    );
    for (name, (v, path)) in sorted_ci(pkgs) {
        let v = v.clone().unwrap_or_else(|| "undef".into());
        let (mut one, mut two) = (30usize, 8usize);
        if name.len() > one {
            one = (one + 8).saturating_sub(v.len());
            two = v.len();
        }
        out.push_str(&format!("{name:<one$} {v:>two$}  {path}\n"));
    }
    out
}

impl App {
    /// The project's vendor/cache, where package writes and `install --cached` reads: next
    /// to the cpanfile, wherever the command runs
    pub(super) fn vendor_cache(&self) -> PathBuf {
        std::path::absolute(self.cpanfile_path()).ok().and_then(|p| p.parent().map(|d| d.join("vendor/cache"))).unwrap_or_else(|| cwd().join("vendor/cache"))
    }

    /// The download cache's copies of a dist's archive, from the mirrors a build would have
    /// fetched it from, in that order: the `mirror` of a cpanfile `dist` pin to it, else the
    /// project's. Only those mirrors' namespaces: another mirror's archive at the same PAUSE
    /// path (another team's DarkPAN, say) isn't this dist's
    pub(super) fn cached_archives(&self, pathname: &str) -> Vec<PathBuf> {
        self.archive_mirrors(pathname).iter().filter_map(|m| crate::engine::mirror_archive(&cache_dir(), m, pathname)).filter(|p| p.is_file()).collect()
    }

    /// The mirrors a build fetches a dist's archive from, in order: the `mirror` of a
    /// cpanfile `dist` pin to it, else the project's
    pub(super) fn archive_mirrors(&self, pathname: &str) -> Vec<String> {
        self.archive_mirrors_for(pathname, None)
    }

    /// `archive_mirrors`, for a dist that provides `provides` (`caravan diff`'s side of another
    /// snapshot); None: what the working snapshot says it provides
    pub(super) fn archive_mirrors_for(&self, pathname: &str, provides: Option<&[String]>) -> Vec<String> {
        let pinned = self.cpanfile().ok().and_then(|cf| {
            cf.options.values().find(|o| o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()).as_deref() == Some(pathname)).and_then(|o| o.mirror.clone())
        });
        if let Some(m) = pinned {
            return vec![m];
        }
        let Some(set) = self.index_set() else { return self.plain_mirrors(self.mirror().as_deref()) };

        // a module the dist provides pinned to an index: that index's archive alone
        let pin = match provides {
            _ if set.pins.is_empty() => None,
            Some(p) => p.iter().find_map(|p| set.pin(p).map(|i| i.url.clone())),
            None => self
                .state
                .archive_pins
                .get_or_init(|| {
                    let s = self.snapshot().ok().flatten();
                    s.iter().flat_map(|s| &s.dists).filter_map(|d| Some((crate::dist::expand_pause_path(&d.pathname), d.provides.keys().find_map(|p| set.pin(p).map(|i| i.url.clone()))?))).collect()
                })
                .get(&crate::dist::expand_pause_path(pathname))
                .cloned(),
        };
        match pin {
            Some(url) if !self.ctx.cached => vec![url],
            _ => set.download_mirrors(),
        }
    }

    /// Download a dist's archive into the download cache, from its mirrors in the order a
    /// build would (`archive_mirrors`), into that mirror's namespace; checked against the
    /// lock's hash, when it has one, before it goes in. For `caravan package` when the cache
    /// has no copy: None when no mirror has it.
    pub(super) fn fetch_archive(&self, pathname: &str, want: Option<&String>) -> Result<Option<PathBuf>> {
        let mut failed = None;
        for m in self.archive_mirrors(pathname) {
            // a file: mirror isn't cached: its own file was looked for already
            if crate::http::file_url_path(&m).is_some() {
                continue;
            }
            let Some(dest) = crate::engine::mirror_archive(&cache_dir(), &m, pathname) else { continue };
            let url = format!("{}/authors/id/{pathname}", m.trim_end_matches('/'));
            std::fs::create_dir_all(dest.parent().unwrap_or(Path::new(".")))?;
            let tmp = crate::atomic::temp_path(&dest);
            match self.http.download(&url, &tmp) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    failed = Some(anyhow!("{}", crate::log::redact_uri(&format!("{url}: {e:#}"))));
                    continue;
                }
            }
            if let Some(want) = want {
                let got = crate::perls::sha256_file(&tmp);
                if !got.as_ref().is_ok_and(|h| h == want) {
                    let _ = std::fs::remove_file(&tmp);
                    bail!(
                        "{} has sha256 {}, but {} says {want}. Check where the archive came from\n",
                        crate::log::redact_uri(&url),
                        got.map_err(|e| e.to_string()).unwrap_or_else(|e| e),
                        self.integrity_path().display()
                    );
                }
            }
            if let Err(e) = crate::platform::rename(&tmp, &dest) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            return Ok(Some(dest));
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }

    /// The main CLI's --cached: every CPAN release the snapshot pins for this install's
    /// requirements (`root`, and what those pins require in turn; core's own left out, as the
    /// resolver leaves them) that has no build the resolver would take must be in
    /// vendor/cache, or nothing is built, and the error lists each one missing, rather than a
    /// failed fetch and a cascade of dists that couldn't be built for it. An entry nothing
    /// requires any more isn't needed.
    pub(super) fn check_vendor_cache(&self, snapshot: Option<&Snapshot>, root: &Requirements) -> Result<()> {
        let (true, Some(s)) = (self.ctx.cached, snapshot) else { return Ok(()) };
        let base = self.vendor_cache().join("authors/id");
        let repo = self.repo();
        let r = self.resolver(&repo, Some(s));
        // the pins reachable from the requirements
        let mut todo: Vec<(String, String)> = root.map.iter().map(|(m, v)| (m.clone(), v.clone())).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut needed: Vec<&SnapshotDist> = vec![];
        while let Some((m, v)) = todo.pop() {
            let Some(d) = s.find_module(&m) else { continue };
            if m == "perl" || !r.should_handle(&m, &v, Some(d)) || !seen.insert(d.name.as_str()) {
                continue;
            }
            needed.push(d);
            todo.extend(d.requirements.iter().map(|(m, v)| (m.clone(), v.clone())));
        }
        // a build the Snapshot source would take: of this release, with the project's build
        // options and distroprefs, from the cpanfile's source for it
        let built = |d: &SnapshotDist| {
            let pin = d.provides.keys().find_map(|m| r.pins.get(m));
            repo.by_distname(&d.name).any(|a| r.usable(a, pin) && same_pause_path(a.pathname(), &d.pathname))
        };
        let mut gone: Vec<&str> = needed
            .into_iter()
            .filter(|d| d.git.is_none() && crate::dist::check_pause_path(&d.pathname).is_ok())
            .filter(|d| !built(d) && !base.join(crate::dist::expand_pause_path(&d.pathname)).is_file())
            .map(|d| d.name.as_str())
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        gone.sort();
        let them = if gone.len() == 1 { "it" } else { "them" };
        bail!("vendor/cache has no {}, which cpanfile.snapshot pins. Run `caravan package` again where the project installs, to add {them}\n", gone.join(", "));

    }

    pub(super) fn cmd_package(&self) -> Result<()> {
        // every dist the snapshot pins, as `install --cached` may need any of them: those
        // another OS or perl needs and test pins included, which today's graph doesn't reach;
        // without a snapshot, the resolved artifacts
        let mut unpackaged: Vec<String> = vec![];
        let mut pkgs = match self.snapshot()? {
            Some(snap) => {
                let mut pkgs = BTreeMap::new();
                for d in &snap.dists {
                    if crate::dist::check_pause_path(&d.pathname).is_err() {
                        unpackaged.push(d.name.clone());
                        continue;
                    }
                    for (pkg, v) in &d.provides {
                        pkgs.entry(pkg.clone()).or_insert_with(|| (v.clone(), d.pathname.clone()));
                    }
                }
                pkgs
            }
            None => {
                let g = self.graph()?;
                // a dist from a url or git has no PAUSE path to copy or index: it's left
                // out, and still needs its source
                for (a, _) in g.artifacts() {
                    if a.pathname().is_empty() && !unpackaged.contains(&a.distname()) {
                        unpackaged.push(a.distname());
                    }
                }
                index_packages(&g)
            }
        };
        pkgs.retain(|_, (_, p)| !p.is_empty());
        let cache = cache_dir().join("dists");
        // where install --cached reads it (`mirror`); named as vendor/cache when it's the
        // working directory's
        let target = self.vendor_cache();
        let target = if target == cwd().join("vendor/cache") { PathBuf::from("vendor/cache") } else { target };
        let locked = if integrity_enabled() { read_integrity(&self.integrity_path())? } else { HashMap::new() };
        // each mirror caches into its own directory: the dist's mirrors' are looked through
        // in order, and when the lock has the archive's hash, the copy that matches it
        let mut done = HashSet::new();
        let mut copies = vec![];
        for (_, (_, pathname)) in sorted_ci(&pkgs) {
            if !done.insert(pathname.clone()) {
                continue;
            }
            let found = self.cached_archives(pathname);
            let source = match locked.get(&crate::dist::expand_pause_path(pathname)) {
                Some(want) if !found.is_empty() => Some(found.iter().find(|p| crate::perls::sha256_file(p).is_ok_and(|h| h == *want)).cloned().ok_or_else(|| {
                    anyhow!("No cached copy of {pathname} matches its hash in {} ({want})\n", self.integrity_path().display())
                })?),
                _ => found.into_iter().next(),
            };
            // not cached (a cache cleaned, or one from before each mirror had its own
            // namespace): from the dist's mirror, unless the run is offline
            let offline = self.sources().mode == crate::sources::Mode::Offline;
            let source = match source {
                Some(s) => Some(s),
                None if offline => None,
                None => {
                    self.fetch_archive(pathname, locked.get(&crate::dist::expand_pause_path(pathname)))?
                }
            };
            let source = source
                .ok_or_else(|| {
                    // caravan install wouldn't bring it back (its build is reused): say where
                    // it was looked for
                    if offline {
                        return anyhow!("{pathname} not found in {} (with --cached, nothing is downloaded: run without it to fetch it from its mirror)\n", cache.display());
                    }
                    let mirrors: Vec<String> = self.archive_mirrors(pathname).iter().map(|m| crate::log::redact_uri(m)).collect();
                    anyhow!(
                        "{pathname} not found in {}, nor on its mirror{} ({})\nThe snapshot pins a release its mirror no longer has: put the archive back there, or run `caravan update` to pin one it has.\n",
                        cache.display(),
                        if mirrors.len() == 1 { "" } else { "s" },
                        mirrors.join(", ")
                    )
                })?;
            copies.push((pathname.clone(), source));
        }
        for (pathname, source) in &copies {
            let dest = target.join("authors/id").join(pathname);
            std::fs::create_dir_all(dest.parent().unwrap())?;
            // a file: mirror's archive can be vendor/cache's own (with --cached, or a
            // cpanfile `mirror 'file:vendor/cache'`): copying it onto itself would empty it
            if std::fs::canonicalize(source).ok().is_some_and(|s| std::fs::canonicalize(&dest).ok() == Some(s)) {
                continue;
            }
            std::fs::copy(source, &dest)?;
        }
        let index_file = target.join("modules/02packages.details.txt.gz");
        std::fs::create_dir_all(index_file.parent().unwrap())?;
        // Carton::Index's generator names the tool that wrote it
        let text = packages_index(&pkgs, &format!("caravan v{}", env!("CARGO_PKG_VERSION")));
        let f = std::fs::File::create(&index_file)?;
        let mut gz = flate2::write::GzEncoder::new(f, flate2::Compression::default());
        std::io::Write::write_all(&mut gz, text.as_bytes())?;
        gz.finish()?;
        for d in &unpackaged {
            eprintln!("! {d} comes from a url or git, not CPAN: it isn't in vendor/cache, and `install --cached` needs its source");
        }
        println!("Packaged {} dists and their index into vendor/cache", copies.len());
        println!("Ship vendor/cache with the project (commit it, or copy it at deploy time); then `caravan install --frozen --cached` installs from it, without CPAN");
        Ok(())
    }
}
