//! Builds in the artifact repository: which one a dist can reuse, and what's recorded in a new one.

use super::*;

/// The same for a path and a `file:` url naming one archive
pub(super) fn source_key(dist: &Dist) -> Option<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).display().to_string();
    // by the commit checked out: two refs naming one commit are one build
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

/// A hash of what it's built from, so two sources whose archives have the same name are two builds.
/// A release with a PAUSE path and no author (a flat DarkPAN) stays in `_`.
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
    /// Options set on the module the dist is resolved for, on its main module (DBD::mysql for DBD-mysql),
    /// or on a module pinned to this release by `dist`
    pub(super) fn build_options(&self, dist: &Dist) -> Option<&crate::cpanfile::ModuleOptions> {
        let cf = self.picker.cpanfile.get()?;
        let pinned = |o: &crate::cpanfile::ModuleOptions| dist.pathname.is_some() && o.dist.as_deref().and_then(|d| crate::dist::check_pause_path(d).ok()) == dist.pathname;
        // a directory or a checkout has no module or dist name before its META is read, so its source names it
        let from = |o: &crate::cpanfile::ModuleOptions| {
            dist.asked.is_some() && o.url.as_deref().map(source_url) == dist.asked || dist.git.is_some() && o.git.is_some() && o.git == dist.git && o.git_ref == dist.git_ref
        };
        cf.options.iter().find(|(m, o)| o.build_key().is_some() && (dist.module.as_deref() == Some(m.as_str()) || crate::module_name::to_dist(m) == dist.dist || pinned(o) || from(o))).map(|(_, o)| o)
    }

    /// `store_owner` without a URL's variant. `@KEY`: a build made with build options never stands in
    /// for a plain one.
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

    /// The sha256 of a URL's archive that isn't the one the release's build (in `usual`) was made from:
    /// it gets its own build, beside the release's
    pub(super) fn url_variant(&self, dist: &Dist, usual: &str) -> Option<String> {
        let dir = crate::store::artifact_dir(&self.repo, usual, &dist.distvname).ok()?;
        if !dir.join(crate::store::INSTALL_JSON).is_file() {
            return None;
        }
        let got = self.url_sha256(dist)??;
        crate::store::Artifact::load(&dir).is_ok_and(|a| a.sha256() != Some(got.as_str())).then_some(got)
    }

    pub(super) fn named_url<'d>(&self, dist: &'d Dist) -> Option<&'d String> {
        dist.uris.first().filter(|u| dist.from_url && dist.pathname.is_some() && cache_namespace(u) != "cpan")
    }

    /// Another host may serve another archive under a release's name, so a build of that release is used
    /// only when it was made from these bytes. None: not such a dist. Some(None): the archive can't be had.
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

    fn reuses_artifact(&self, dist: &Dist) -> bool {
        !self.opts.rebuild && self.opts.cmd != Cmd::Look && !dist.distvname.is_empty() && dist.source == Source::Cpan
    }

    /// Held while this job fetches, builds and imports the dist, and let go while it waits for anything
    /// else (its dependencies), so two processes never wait on each other. Err with the dist's name when
    /// another process holds it.
    pub(super) fn lock_build(&self, dist: &Dist) -> Result<Option<crate::store::BuildLock>, String> {
        let repo = &self.repo;
        // a look never publishes a build, and a `caravan lib install` from its shell would wait for the shell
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
                // building without the lock is safe: `import` swaps a build in atomically, and the first copy
                // wins unless this one replaces it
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

    fn built_from_url_archive(&self, dir: &Path, dist: &Dist) -> bool {
        match self.url_sha256(dist) {
            None => true,
            Some(None) => false,
            Some(Some(got)) => crate::store::Artifact::load(dir).is_ok_and(|a| a.sha256() == Some(got.as_str())),
        }
    }

    /// Asked before a build that needs this one gets it on PERL5LIB. One that doesn't pass is built again
    /// from a checked download, and that build replaces it (`import`).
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
        self.checks.cached_builds || self.checks.signatures
    }

    fn passes_signature(&self, dir: &Path, dist: &Dist) -> bool {
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        // the lock decides, now: the project's check comes after a build may have loaded this one
        if let Some(want) = self.checks.locked(a.pathname()) {
            return a.sha256().is_none_or(|got| got == want);
        }
        let hash = a.sha256().map(String::from).or_else(|| dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()).and_then(|f| archive_sha256(&f)));
        match crate::pause::check_build(&self.http, &self.cache_dir, &a, hash.as_deref(), self.checks.only_public) {
            Err(e) => {
                self.log.log(&format!("-> not using the build of {}: {}\n", a.distname(), e.why));
                false
            }
            Ok(()) => true,
        }
    }

    fn passes_lock_now(&self, dir: &Path, dist: &Dist) -> bool {
        if self.checks.signatures && !self.passes_signature(dir, dist) {
            return false;
        }
        if !self.checks.cached_builds {
            return true;
        }
        let required = self.checks.require_hashes;
        let Ok(a) = crate::store::Artifact::load(dir) else { return false };
        if a.pathname().is_empty() {
            return true;
        }
        let Some(want) = self.checks.locked(a.pathname()) else { return !required };
        match a.sha256() {
            Some(got) => got == want,
            None => match dist.uris.iter().filter_map(|u| self.cache_entry(dist, u)).find(|f| f.is_file()) {
                Some(f) => crate::hash::sha256_file(&f).is_ok_and(|got| &got == want),
                None => !required,
            },
        }
    }

    pub(super) fn prebuilt_start(&self, mut w: Box<Work>, dir: PathBuf) -> Next {
        w.job.emit(&Event::UsingArtifact { dir: &dir });
        let meta = crate::store::load_meta(&dir).unwrap_or_default();
        let distvname = w.dist.as_ref().map(|d| d.distvname.clone()).unwrap_or_default();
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

    /// Returns the artifact, and whether it's this run's (not another process's, imported first); None
    /// for a dist with no name to store it under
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
        // a dist that's no PAUSE path is named by its MYMETA when it has no META, or when its archive's
        // name isn't the dist's (GitHub's v1.0.tar.gz)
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
            // a cpanfile `url`'s dist by the url, which the resolver's pin looks for
            "target": dist.asked.as_deref().unwrap_or(target),
            "version": version,
            "dist": distvname,
            "pathname": dist.pathname,
            "sha256": dist.sha256,
            // implicit ones too (Module::Build for a Build.PL that declares none): the snapshot pins them
            "configure_requires": configure,
            "provides": prov,
        });
        let mut json = json;
        if dist.cpan_archive {
            json["cpan_archive"] = true.into();
        }
        if dist.pathname.is_none() {
            json["source"] = source_key(dist).into();
            if let Some(d) = dist.dir.as_ref().filter(|_| dist.git.is_none()) {
                json["source_fingerprint"] = crate::store::dir_fingerprint(d).into();
            }
        }
        if let Some(g) = &dist.git {
            json["git"] = g.clone().into();
            json["git_ref"] = dist.git_ref.clone().into();
            if let Some(c) = &dist.git_rev {
                json["git_rev"] = c.clone().into();
            }
        }
        if from_cpan && let Some(h) = self.url_variant(dist, &self.usual_owner(dist)) {
            json["url_archive"] = h.into();
        }
        if let Some(o) = self.build_options(dist) {
            json["build_key"] = o.build_key().into();
            json["build_options"] = o.build_options_json();
        }
        if let Some(a) = self.pref(dist).filter(|a| a.changes_build()) {
            json["build_key"] = crate::distroprefs::build_key(self.build_options(dist), Some(&a)).into();
            json["distroprefs"] = a.info_json();
        }
        let blib_meta = dir.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).with_context(|| format!("creating {}", blib_meta.display()))?;
        std::fs::write(blib_meta.join("install.json"), json.to_string())?;
        save_mymeta(dir, &blib_meta)?;
        let repo = &self.repo;
        // a build in our work dir can be moved into the artifact repository; the user's own directory is copied
        let copy = !dir.starts_with(&self.base);
        let owner = self.store_owner(dist, if from_cpan { &dist.cpanid } else { "" });
        // the first copy wins: another process built it at the same moment, and may be installing from it
        let changed = dist.pathname.is_none() && crate::store::artifact_dir(repo, &owner, &distvname).is_ok_and(|d| crate::store::import_replaces(&d, dist.sha256.as_deref()));
        // a build there that the lock turned down: this one, from a checked download, takes its place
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

    #[test]
    fn yaml_only_mymeta_is_saved_as_json() {
        let d = crate::testutil::TempDir::new("mymeta-yml");
        let blib_meta = d.join("blib/meta");
        std::fs::create_dir_all(&blib_meta).unwrap();
        std::fs::write(d.join("MYMETA.yml"), "---\nname: Foo\nversion: '1'\nrequires:\n  Bar: 0\nbuild_requires:\n  Test::More: 0.88\nmeta-spec:\n  version: '1.4'\n").unwrap();
        let runtime = |m: &Meta| m.prereqs.get("runtime", "requires").and_then(|r| r.get("Bar")).cloned();
        assert_eq!(crate::store::load_meta(&d).as_ref().and_then(runtime).as_deref(), Some("0"));
        save_mymeta(&d, &blib_meta).unwrap();
        let saved = Meta::load(&blib_meta.join("MYMETA.json")).unwrap();
        assert_eq!(runtime(&saved).as_deref(), Some("0"));
        assert_eq!(saved.prereqs.get("build", "requires").and_then(|r| r.get("Test::More")).map(String::as_str), Some("0.88"));
        assert_eq!(saved.name, "Foo");
        std::fs::write(d.join("MYMETA.json"), r#"{"name":"Foo","version":"1","meta-spec":{"version":2},"prereqs":{"runtime":{"requires":{"Baz":"2"}}}}"#).unwrap();
        save_mymeta(&d, &blib_meta).unwrap();
        assert_eq!(std::fs::read(blib_meta.join("MYMETA.json")).unwrap(), std::fs::read(d.join("MYMETA.json")).unwrap());
    }
}
