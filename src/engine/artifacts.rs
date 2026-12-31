//! Builds in the artifact repository: which one a dist can reuse, and what's recorded in a new one.

use super::*;

/// What a dist without a CPAN name is built from, the same for a path and a `file:` url
/// naming one archive: its git repository and ref, its directory or file (real path), else
/// its url
pub(super) fn source_key(dist: &Dist) -> Option<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
    // by the commit checked out: a branch's new commits are a new build, and two
    // refs naming one commit one build
    if let Some(g) = &dist.git {
        return Some(match &dist.git_rev {
            Some(c) => format!("git:{g}@{c}"),
            None => format!("git:{g}#{}", dist.git_ref.as_deref().unwrap_or("")),
        });
    }
    if let Some(d) = &dist.dir {
        return Some(format!("dir:{}", real(d)));
    }
    let uri = dist.uris.first()?;
    match crate::http::file_url_path(uri) {
        Some(Ok(p)) => Some(format!("file:{}", real(&p))),
        Some(Err(_)) => None,
        None => Some(format!("url:{uri}")),
    }
}

/// The artifact repository's owner directory for a build that's no PAUSE release, and its
/// archive's directory in the work directory: `_` and a hash of what it's built from
/// (`source_key`), so two sources whose archives or dists have the same name (GitHub's
/// One/archive/v1.0.tar.gz and Two/archive/v1.0.tar.gz, two checkouts of a Foo-0.01) are two
/// builds. A release with a PAUSE path and no author (a flat DarkPAN) stays in
/// `_`, where an older caravan put all of these: what's there is still read.
pub(super) fn source_owner(dist: &Dist) -> String {
    match source_key(dist).filter(|_| dist.pathname.is_none()) {
        Some(k) => format!("_{}", crate::index::short_hash(&k)),
        None => "_".to_string(),
    }
}

fn save_mymeta(dir: &Path, blib_meta: &Path) -> Result<()> {
    if dir.join("MYMETA.json").exists() {
        std::fs::copy(dir.join("MYMETA.json"), blib_meta.join("MYMETA.json"))?;
    } else if dir.join("MYMETA.yml").is_file() {
        let bytes = std::fs::read(dir.join("MYMETA.yml"))?;
        let value = crate::meta::yaml_to_json(&String::from_utf8_lossy(&bytes)).with_context(|| format!("reading {}", dir.join("MYMETA.yml").display()))?;
        std::fs::write(blib_meta.join("MYMETA.json"), serde_json::to_string_pretty(&value)?)?;
    }
    Ok(())
}

impl Engine {
    /// The cpanfile's build options (configure_args, env) for this dist, when it has any:
    /// set on the module the dist is resolved for, on its main module (DBD::mysql for
    /// DBD-mysql), wherever it appears in the tree, or on a module pinned to this
    /// release by `dist`
    pub(super) fn build_options(&self, dist: &Dist) -> Option<&crate::cpanfile::ModuleOptions> {
        let cf = self.picker.cpanfile.get()?;
        let pinned = |o: &crate::cpanfile::ModuleOptions| dist.pathname.is_some() && o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()) == dist.pathname;
        // a `url` or `git` dist: a directory or a checkout has no module or dist name to go by
        // before its META is read, so the source the cpanfile gives it names it
        let from = |o: &crate::cpanfile::ModuleOptions| {
            dist.asked.is_some() && o.url.as_deref().map(local_url) == dist.asked || dist.git.is_some() && o.git.is_some() && o.git == dist.git && o.git_ref == dist.git_ref
        };
        cf.options.iter().find(|(m, o)| o.build_key().is_some() && (dist.module.as_deref() == Some(m.as_str()) || crate::module_name::to_dist(m) == dist.dist || pinned(o) || from(o))).map(|(_, o)| o)
    }

    /// The artifact repository's owner directory for a build: the PAUSE id, or for a build
    /// that's no PAUSE release (a URL, a file, a directory, a git repository) `source_owner`'s
    /// name for where it's from; with `@KEY` when it was made with build options, so it
    /// never stands in for a plain one
    /// The owner directory of a PAUSE release's build (`store_owner` without a URL's
    /// variant)
    fn usual_owner(&self, dist: &Dist) -> String {
        match crate::distroprefs::build_key(self.build_options(dist), self.pref(dist).as_deref()) {
            Some(k) => format!("{}@{k}", dist.cpanid),
            None => dist.cpanid.clone(),
        }
    }

    fn store_owner(&self, dist: &Dist, cpanid: &str) -> String {
        let owner = if cpanid.is_empty() { source_owner(dist) } else { cpanid.to_string() };
        let keyed = |owner: &str| match crate::distroprefs::build_key(self.build_options(dist), self.pref(dist).as_deref()) {
            Some(k) => format!("{owner}@{k}"),
            None => owner.to_string(),
        };
        let usual = keyed(&owner);
        match self.url_variant(dist, &usual).filter(|_| !cpanid.is_empty()) {
            Some(got) => keyed(&format!("{owner}@url-{}", &got[..got.len().min(12)])),
            None => usual,
        }
    }

    /// A URL's archive that isn't the one the release's build (in `usual`) was made from:
    /// its sha256. It gets its own build, beside the release's, which says so in its
    /// install.json (`url_archive`): only that URL's archive is answered by it.
    pub(super) fn url_variant(&self, dist: &Dist, usual: &str) -> Option<String> {
        let dir = crate::store::artifact_dir(&self.repo, usual, &dist.distvname).ok()?;
        if !dir.join(crate::store::INSTALL_JSON).is_file() {
            return None;
        }
        let got = self.url_sha256(dist)??;
        crate::store::Artifact::load(&dir).is_ok_and(|a| a.sha256() != Some(got.as_str())).then_some(got)
    }

    /// The dist's URL, when it's named by one with a PAUSE path on a host that isn't
    /// public CPAN (`Dist::from_url`)
    pub(super) fn named_url<'d>(&self, dist: &'d Dist) -> Option<&'d String> {
        dist.uris.first().filter(|u| dist.from_url && dist.pathname.is_some() && cache_namespace(u) != "cpan")
    }

    /// For a dist named by a URL with a PAUSE path on a host that isn't public CPAN
    /// (`Dist::from_url`): the sha256 of the archive there, fetched into the download cache
    /// when it isn't in it yet, so it's downloaded once. Another host may serve another
    /// archive under a release's name, so a build of that release is used only when it was
    /// made from these bytes. None: not such a dist. Some(None): the archive can't be had
    /// (the fetch step says why; a URL that failed isn't asked again here). Asked only
    /// where there's a build to compare with, so a dist that's built anyway is fetched by
    /// its fetch step alone. Once the dist is fetched, the hash is that archive's
    /// (`Dist::sha256`). Offline (`--cached`) nothing is downloaded: the archive in
    /// vendor/cache or the download cache is the one.
    fn url_sha256(&self, dist: &Dist) -> Option<Option<String>> {
        let uri = self.named_url(dist)?;
        if let Some(h) = &dist.sha256 {
            return Some(Some(h.clone()));
        }
        if let Some(Ok(file)) = crate::http::file_url_path(uri) {
            return Some(archive_sha256(&file));
        }
        if offline() {
            return Some(offline_archive(uri, dist.pathname.as_deref().unwrap_or_default()).and_then(|f| archive_sha256(&f)));
        }
        let Some(c) = self.cache_entry(dist, uri) else { return Some(None) };
        if !std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.len() > 0) {
            static FAILED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
            let failed = FAILED.get_or_init(Default::default);
            if failed.lock().unwrap().contains(uri.as_str()) {
                return Some(None);
            }
            if let Some(parent) = c.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = crate::atomic::temp_path(&c);
            let got = {
                let _g = self.fetch_sem.acquire();
                self.http.download(uri, &tmp)
            };
            if matches!(got, Ok(true)) {
                let _ = crate::platform::rename(&tmp, &c);
            } else {
                failed.lock().unwrap().insert(uri.clone());
            }
            let _ = std::fs::remove_file(&tmp);
        }
        Some(archive_sha256(&c))
    }

    /// The distroprefs document for this dist (CPAN.pm's, for a CPAN release): the first
    /// that matches its PAUSE path and main module, on this perl
    pub(super) fn pref(&self, dist: &Dist) -> Option<std::sync::Arc<crate::distroprefs::Applied>> {
        if dist.dir.is_some() {
            return None;
        }
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref(), self.opts.prefs_dirs.as_deref(), &self.opts.settings);
        for w in prefs.take_load_warnings() {
            self.log.diag(&format!("! {w}\n"), true);
        }
        prefs.for_pathname(dist.pathname.as_deref(), &self.perl)
    }

    /// Say that a build follows a distroprefs document (it depends on the user's own
    /// files), with its notes, and once per document what caravan ignores in it
    pub(super) fn announce_pref(&self, job: &mut Job, dist: &Dist, a: &crate::distroprefs::Applied) {
        let prefs = crate::distroprefs::for_project(self.opts.prefs_project.as_deref(), self.opts.prefs_dirs.as_deref(), &self.opts.settings);
        job.diag(&format!("Applying distroprefs {} to {}\n", a.label, dist.distvname), true);
        for n in &a.notes {
            job.diag(&format!("  {}\n", n.trim_end().replace('\n', "\n  ")), true);
        }
        if !a.unsupported.is_empty() && prefs.once(&a.label) {
            job.diag(&format!("! distroprefs {}: caravan ignores {}\n", a.label, a.unsupported.join(", ")), true);
        }
    }

    /// A build of this dist may be an artifact already in the artifact repository: a CPAN
    /// release, not a forced rebuild, nor a look (a fresh unpack)
    fn reuses_artifact(&self, dist: &Dist) -> bool {
        !self.opts.rebuild && self.opts.cmd != Cmd::Look && !dist.distvname.is_empty() && dist.source == Source::Cpan
    }

    /// The dist's build lock, for a CPAN release built into the artifact
    /// repository. Held while this job fetches, configures, builds and imports the dist,
    /// and let go while it waits for anything else (its dependencies), so two processes
    /// never wait on each other. Err with the dist's name when another process holds it:
    /// the task looks again in a while, holding no thread meanwhile.
    pub(super) fn lock_build(&self, dist: &Dist) -> Result<Option<crate::store::BuildLock>, String> {
        let repo = &self.repo;
        // a look unpacks the release for its shell and never publishes a build: no lock,
        // or a `caravan lib install` of it (from that shell, too) would wait for the shell
        if dist.distvname.is_empty() || dist.source != Source::Cpan || self.opts.cmd == Cmd::Look {
            return Ok(None);
        }
        let Ok(path) = crate::store::BuildLock::path(repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname).map_err(|e| self.log.log(&format!("-> no build lock: {e}\n"))) else {
            return Ok(None);
        };
        self.take_build_lock(&path, &dist.distvname)
    }

    pub(super) fn take_build_lock(&self, path: &Path, name: &str) -> Result<Option<crate::store::BuildLock>, String> {
        match crate::store::BuildLock::take(path, name, false) {
            Ok(Some(l)) => Ok(Some(l)),
            Ok(None) => Err(name.to_string()),
            Err(e) => {
                // building without the lock is safe: `import` swaps a build in atomically,
                // and the first copy wins unless this one replaces it (a forced rebuild, a
                // changed archive, a build the lock turned down)
                self.log.log(&format!("-> can't lock {}: {e}\n", path.display()));
                Ok(None)
            }
        }
    }

    pub(super) fn prebuilt(&self, dist: &Dist) -> Option<PathBuf> {
        if let Some(dir) = &dist.prebuilt {
            return Some(dir.clone()).filter(|d| self.passes_lock(d, dist));
        }
        if !self.reuses_artifact(dist) {
            return None;
        }
        let dir = crate::store::artifact_dir(&self.repo, &self.store_owner(dist, &dist.cpanid), &dist.distvname).ok()?;
        dir.join(crate::store::INSTALL_JSON).is_file().then_some(dir).filter(|d| self.passes_lock(d, dist) && self.built_from_url_archive(d, dist))
    }

    /// A dist named by a URL off public CPAN: whether the build at `dir` was made from the
    /// archive at that URL (`url_sha256`). True for any other dist.
    fn built_from_url_archive(&self, dir: &Path, dist: &Dist) -> bool {
        match self.url_sha256(dist) {
            None => true,
            Some(None) => false,
            Some(Some(got)) => crate::store::Artifact::load(dir).is_ok_and(|a| a.sha256() == Some(got.as_str())),
        }
    }

    /// The main CLI with package indexes: whether a build in the artifact
    /// repository may be used as it is, against cpanfile.snapshot.sha256, before a build that
    /// needs it gets it on PERL5LIB. Built from the archive the lock hashes (one built before
    /// caravan recorded hashes: by the archive in the download cache, as the project's check
    /// after the install has it), or, with the hashes required (--frozen, more than one
    /// index), from one it has a hash for. One that doesn't pass is built again from a
    /// download, which is checked, and that build replaces it (`import`). A build from no
    /// PAUSE release (git, a directory) isn't locked by hash. Without indexes, the lock isn't
    /// looked at here: the project's check after the install does it. With `require_signatures`,
    /// a build whose archive the lock doesn't have must be of one PAUSE signed.
    pub(super) fn passes_lock(&self, dir: &Path, dist: &Dist) -> bool {
        if !self.vets_builds() {
            return true;
        }
        // turned down once: still, until another build replaces it (a new stamp). The
        // archive its rebuild downloads says nothing about the bytes it was built from
        let stamp = crate::store::artifact_stamp(dir);
        if self.rejected.lock().unwrap().get(dir).is_some_and(|s| *s == stamp) {
            return false;
        }
        let ok = self.passes_lock_now(dir, dist);
        if !ok {
            self.rejected.lock().unwrap().insert(dir.to_path_buf(), stamp);
        }
        ok
    }

    fn vets_builds(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        self.check_cached.load(Relaxed) || self.require_signatures.load(Relaxed)
    }

    fn passes_signature(&self, dir: &Path, dist: &Dist) -> bool {
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        // the lock decides, now: the project's check comes after a build may have loaded this one
        if let Some(want) = self.integrity.get().and_then(|l| l.get(&crate::dist::expand_pause_path(a.pathname()))) {
            return a.sha256().is_none_or(|got| got == want);
        }
        let hash = a.sha256().map(String::from).or_else(|| dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()).and_then(|f| archive_sha256(&f)));
        match crate::pause::check_build(&self.http, &self.cache_dir, &a, hash.as_deref(), self.only_public.load(std::sync::atomic::Ordering::Relaxed)) {
            Err(e) => {
                self.log.log(&format!("-> not using the build of {}: {}\n", a.distname(), e.why));
                false
            }
            Ok(()) => true,
        }
    }

    fn passes_lock_now(&self, dir: &Path, dist: &Dist) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if self.require_signatures.load(Relaxed) && !self.passes_signature(dir, dist) {
            return false;
        }
        if !self.check_cached.load(Relaxed) {
            return true;
        }
        let Some(lock) = self.integrity.get() else { return true };
        let required = self.require_hashes.load(std::sync::atomic::Ordering::Relaxed);
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        let Some(want) = lock.get(&crate::dist::expand_pause_path(a.pathname())) else { return !required };
        match a.sha256() {
            Some(got) => got == want,
            // an older build: the archive it was made from, if the download cache has it
            None => match dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()) {
                Some(f) => crate::perls::sha256_file(&f).is_ok_and(|got| &got == want),
                None => !required,
            },
        }
    }

    /// The dist is built already (`dir`, in the artifact repository): install what it needs
    /// at run time, then use it
    pub(super) fn prebuilt_start(&self, mut w: Box<Work>, dir: PathBuf) -> Next {
        w.job.emit(&Event::UsingArtifact { dir: &dir });
        let meta = crate::store::load_meta(&dir).unwrap_or_default();
        let distvname = w.dist.as_ref().map(|d| d.distvname.clone()).unwrap_or_default();
        // it's built: what its users need is its runtime dependencies, not its build ones
        // (a target's with the features asked for, as when it's built here)
        let deps = match meta.effective_prereqs(&self.features_for(&meta, w.depth)).and_then(|p| deps_from_prereqs(&p, &["runtime"], &self.opts.install_types)) {
            Ok(d) => d,
            Err(e) => {
                w.job.fail(&format!("{distvname}: {e}"), true);
                return Next::Done(w, DepOutcome::Failed);
            }
        };
        w.prebuilt = Some(dir);
        self.deps_await(w, &distvname, deps, false, Engine::prebuilt_done)
    }

    fn prebuilt_done(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(distvname)) = (w.prebuilt.take(), w.dist.as_ref().map(|d| d.distvname.clone())) else { return Next::Done(w, DepOutcome::Failed) };
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let job = &mut w.job;
        job.emit(&Event::Finished { dist: &distvname, how: Done::Prebuilt });
        self.artifacts.lock().unwrap().push(dir.clone());
        self.record_closure(&dir, job);
        Next::Done(w, DepOutcome::Artifact(dir))
    }

    pub(super) fn record_closure(&self, artifact: &Path, job: &Job) {
        let mut c = vec![artifact.to_path_buf()];
        c.extend(job.closure.iter().filter(|p| p.as_path() != artifact).cloned());
        self.closures.lock().unwrap().insert(artifact.to_path_buf(), c);
        let e = job.providers.iter().filter(|r| r.to.as_deref() != Some(artifact)).cloned().collect();
        self.edges.lock().unwrap().insert(artifact.to_path_buf(), e);
    }

    pub(super) fn provides_for(&self, dir: &Path, meta: &Meta) -> std::collections::BTreeMap<String, crate::pmfile::Provided> {
        if !meta.provides.is_empty() {
            meta.provides
                .iter()
                .map(|(k, (f, v))| (k.clone(), crate::pmfile::Provided { file: f.clone(), version: v.clone() }))
                .collect()
        } else {
            crate::pmfile::extract_packages(dir, meta, &self.perl.path)
        }
    }

    /// Record the build (blib/meta/install.json and its MYMETA) and publish it as an
    /// artifact. Returns the artifact, and whether it's this run's (not another process's,
    /// imported first); None for a dist with no name to store it under.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_meta(
        &self,
        target: &str,
        dist: &Dist,
        dir: &Path,
        provides: std::collections::BTreeMap<String, crate::pmfile::Provided>,
        module_name: &str,
        meta_name: &str,
        meta_version: &str,
        configure: serde_json::Map<String, serde_json::Value>,
    ) -> Result<Option<(PathBuf, bool)>> {
        let from_cpan = !dist.distvname.is_empty() && dist.source == Source::Cpan;
        // a dist that's no PAUSE path (a URL, a file, a directory) and has no META is named
        // by its configure's MYMETA, as its build's lines are, not by a guess from its
        // archive's name (a VERSION_FROM that EUMM can't read is version 0). With
        // a META the archive's name stays (a patched Foo-1.0-patched.tar.gz) when it's the
        // dist's: a tag's archive (GitHub's v1.0.tar.gz) says nothing of what's in it
        let by_meta = dist.pathname.is_none() && !meta_name.is_empty() && (!dist.distvname.starts_with(meta_name) || !["META.json", "META.yml"].iter().any(|f| dir.join(f).is_file()));
        let distvname = if !by_meta && !dist.distvname.is_empty() {
            dist.distvname.clone()
        } else if !meta_name.is_empty() {
            format!("{meta_name}-{meta_version}")
        } else {
            return Ok(None);
        };
        let mut prov = serde_json::Map::new();
        for (pkg, p) in &provides {
            let mut o = serde_json::Map::new();
            o.insert("file".into(), p.file.clone().into());
            if let Some(v) = &p.version {
                o.insert("version".into(), v.clone().into());
            }
            prov.insert(pkg.clone(), serde_json::Value::Object(o));
        }
        let version = provides.get(module_name).and_then(|p| p.version.clone()).unwrap_or_else(|| if by_meta || dist.version.is_empty() { meta_version.to_string() } else { dist.version.clone() });
        let json = serde_json::json!({
            "name": module_name,
            // what was asked to be built: a cpanfile `url`'s dist by the url, which the
            // resolver's pin looks for
            "target": dist.asked.as_deref().unwrap_or(target),
            "version": version,
            "dist": distvname,
            "pathname": dist.pathname,
            "sha256": dist.sha256,
            // the configure deps this build used, implicit ones too (Module::Build for a
            // Build.PL that declares none): the snapshot pins them for offline installs
            "configure_requires": configure,
            "provides": prov,
        });
        let mut json = json;
        // from public CPAN: its CHECKSUMS has the archive's hash (`pause`)
        if dist.cpan_archive {
            json["cpan_archive"] = true.into();
        }
        // what a build that's no PAUSE release was made from (its owner directory is named
        // by it), and for a directory what was in it (`dir_fingerprint`): the build is
        // made again once that changes
        if dist.pathname.is_none() {
            json["source"] = source_key(dist).into();
            if let Some(d) = dist.dir.as_ref().filter(|_| dist.git.is_none()) {
                json["source_fingerprint"] = crate::store::dir_fingerprint(d).into();
            }
        }
        // where a git build came from: a cpanfile's git/ref picks builds by it
        if let Some(g) = &dist.git {
            json["git"] = g.clone().into();
            json["git_ref"] = dist.git_ref.clone().into();
            if let Some(c) = &dist.git_rev {
                json["git_rev"] = c.clone().into();
            }
        }
        // another host's archive under a PAUSE release's name: only for that archive's url
        if from_cpan && let Some(h) = self.url_variant(dist, &self.usual_owner(dist)) {
            json["url_archive"] = h.into();
        }
        // made with the cpanfile's build options: only a project asking for them uses it
        if let Some(o) = self.build_options(dist) {
            json["build_key"] = o.build_key().into();
            json["build_options"] = o.build_options_json();
        }
        // made with a distroprefs document: only where it applies (as the artifact repository's key says)
        if let Some(a) = self.pref(dist).filter(|a| a.changes_build()) {
            json["build_key"] = crate::distroprefs::build_key(self.build_options(dist), Some(&a)).into();
            json["distroprefs"] = a.info_json();
        }
        // blib/meta: what makes the build dir an artifact, and what cpanm installs as .meta
        let blib_meta = dir.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).with_context(|| format!("creating {}", blib_meta.display()))?;
        std::fs::write(blib_meta.join("install.json"), json.to_string())?;
        save_mymeta(dir, &blib_meta)?;
        let repo = &self.repo;
        // a build in our work dir can be moved into the artifact repository; the user's own directory is copied
        let copy = !dir.starts_with(&self.base);
        let owner = self.store_owner(dist, if from_cpan { &dist.cpanid } else { "" });
        // a forced rebuild replaces what's there; else the first copy wins (another process's,
        // built at the same moment, which it may be installing from)
        // and so does a build from an archive at a URL or a path whose bytes have changed
        let changed = dist.pathname.is_none() && crate::store::artifact_dir(repo, &owner, &distvname).is_ok_and(|d| crate::store::import_replaces(&d, dist.sha256.as_deref()));
        // a build there that the lock turned down (`passes_lock`): this one, from a checked
        // download, takes its place
        let rejected = dist.pathname.is_some() && self.vets_builds() && crate::store::artifact_dir(repo, &owner, &distvname).is_ok_and(|d| d.join(crate::store::INSTALL_JSON).is_file() && !self.passes_lock(&d, dist));
        let (artifact, ours) = crate::store::import(dir, repo, &owner, &distvname, copy, changed || rejected || !self.reuses_artifact(dist))?;
        if !ours {
            self.log.log(&format!("-> using the artifact {} another process imported first\n", artifact.display()));
        }
        self.artifacts.lock().unwrap().push(artifact.clone());
        Ok(Some((artifact, ours)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// two sources with one archive name are two owners; a PAUSE path without an author
    /// stays in `_`
    #[test]
    fn owners_by_source() {
        let url = |u: &str| {
            let mut d = Dist::empty(Source::Cpan);
            d.uris = vec![u.to_string()];
            d
        };
        let (one, two) = (url("https://example.com/One/archive/v1.0.tar.gz"), url("https://example.com/Two/archive/v1.0.tar.gz"));
        assert_ne!(source_owner(&one), source_owner(&two));
        assert_eq!(source_owner(&one), source_owner(&one.clone()));
        assert!(source_owner(&one).starts_with('_') && source_owner(&one).len() == 13);
        assert_ne!(work_name(&one, "v1.0.tar.gz"), work_name(&two, "v1.0.tar.gz"));
        let mut git = Dist::empty(Source::Local);
        git.dir = Some(PathBuf::from("/tmp/work/.git-x"));
        git.git = Some("https://example.com/x.git".into());
        let mut other = git.clone();
        other.dir = Some(PathBuf::from("/tmp/work2/.git-x"));
        assert_eq!(source_owner(&git), source_owner(&other), "a git build by its repository, not its clone");
        other.git_ref = Some("v2".into());
        assert_ne!(source_owner(&git), source_owner(&other));
        // by the commit checked out, whichever ref named it
        let c = "3f2a9c1e0b5d4a6f7e8c9d0a1b2c3d4e5f6a7b8c";
        git.git_rev = Some(c.into());
        other.git_rev = Some(c.into());
        assert_eq!(source_owner(&git), source_owner(&other), "one commit, one build");
        other.git_rev = Some(c.replace('3', "4"));
        assert_ne!(source_owner(&git), source_owner(&other), "a branch's new commit is a new build");
        let mut flat = url("https://darkpan.example/authors/id/Foo-1.0.tar.gz");
        flat.pathname = Some("Foo-1.0.tar.gz".into());
        assert_eq!(source_owner(&flat), "_");
        assert_eq!(work_name(&flat, "Foo-1.0.tar.gz"), "Foo-1.0.tar.gz");
    }

    /// A configure that writes only MYMETA.yml: blib/meta gets it as MYMETA.json, and an
    /// artifact without that copy is read from the YAML.
    #[test]
    fn yaml_only_mymeta_is_saved_as_json() {
        let d = crate::testutil::TempDir::new("mymeta-yml");
        let blib_meta = d.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).unwrap();
        std::fs::write(d.join("MYMETA.yml"), "---\nname: Foo\nversion: '1'\nrequires:\n  Bar: 0\nbuild_requires:\n  Test::More: 0.88\nmeta-spec:\n  version: '1.4'\n").unwrap();
        let runtime = |m: &Meta| m.prereqs.get("runtime", "requires").and_then(|r| r.get("Bar")).cloned();
        // an artifact saved before the conversion: the YAML itself
        assert_eq!(crate::store::load_meta(&d).as_ref().and_then(runtime).as_deref(), Some("0"));
        save_mymeta(&d, &blib_meta).unwrap();
        let saved = Meta::load(&blib_meta.join("MYMETA.json")).unwrap();
        assert_eq!(runtime(&saved).as_deref(), Some("0"));
        assert_eq!(saved.prereqs.get("build", "requires").and_then(|r| r.get("Test::More")).map(String::as_str), Some("0.88"));
        assert_eq!(saved.name, "Foo");
        // MYMETA.json, when the configure wrote one, is copied as it is
        std::fs::write(d.join("MYMETA.json"), r#"{"name":"Foo","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Baz":"2"}}}}"#).unwrap();
        save_mymeta(&d, &blib_meta).unwrap();
        assert_eq!(std::fs::read(blib_meta.join("MYMETA.json")).unwrap(), std::fs::read(d.join("MYMETA.json")).unwrap());
    }
}
