//! Resolving a project's requirements to builds, and building what's missing.

use super::*;

const DEFAULT_MIRROR: &str = "https://cpan.metacpan.org/";

pub(super) struct Builder {
    engine: crate::engine::Engine,
    tmp: PathBuf,
    counted: usize,
}

impl Drop for Builder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

pub(super) struct BuildFailure {
    run: PathBuf,
    dists: Vec<(String, PathBuf)>,
}

impl BuildFailure {
    /// The log of one of `names` (a dist, `Foo-1.0`), else the run's. For no name, the one dist's
    /// that failed, if one did.
    pub(super) fn log(&self, names: &[&str]) -> &Path {
        let found = match names {
            [] => if let [one] = &self.dists[..] { Some(one) } else { None },
            _ => names.iter().find_map(|n| self.dists.iter().find(|(d, _)| d == n)),
        };
        found.map_or(&self.run, |(_, p)| p)
    }
}

/// package -> (version, pathname). The last dist with a package wins, as Carton::Index has it
fn snapshot_packages(s: &Snapshot) -> BTreeMap<String, (Option<String>, String)> {
    let mut m = BTreeMap::new();
    for d in &s.dists {
        for (p, v) in &d.provides {
            m.insert(p.clone(), (v.clone(), d.pathname.clone()));
        }
    }
    m
}

impl App {
    /// The project's mirrors, no snapshot. A resolve's own Picker (`picker`) shares its indexes.
    pub(super) fn lookups(&self) -> &crate::resolve::Picker {
        self.state.lookups.get_or_init(|| self.picker(None, self.mirror().as_deref(), false, true))
    }

    /// Also makes it the process-wide mode, which the cooldown's lookups go by.
    pub(super) fn sources(&self) -> crate::sources::Sources {
        use crate::sources::{Mode, Sources};
        let s = if self.ctx.cached || self.ctx.package_cached {
            crate::engine::set_vendor_archives(self.vendor_cache());
            Sources::new(Mode::Offline, None)
        } else if let Some(set) = self.index_set() {
            Sources::for_indexes(set)
        } else if self.mirror_only() {
            let mirrors = self.plain_mirrors(self.mirror().as_deref());
            Sources::for_mirrors(Mode::MirrorOnly, &mirrors.iter().map(String::as_str).collect::<Vec<_>>())
        } else {
            Sources::new(Mode::Normal, None)
        };
        crate::sources::restrict(&s);
        s
    }

    /// None with no index configured, or with --cached: those take the mirrors' path. One that's
    /// wrong ends the command, as a bad cooldown does.
    pub(super) fn index_set(&self) -> Option<&crate::indexes::IndexSet> {
        let r = self.state.index_set.get_or_init(|| {
            let set = crate::indexes::for_run(self.cpanfile().ok().as_ref(), self.ctx.toml())?;
            if self.ctx.cached || !set.is_custom() {
                return Ok(None);
            }
            set.trace();
            Ok(Some(set))
        });
        match r {
            Ok(set) => set.as_ref(),
            Err(e) => {
                crate::errors::print_error(e);
                std::process::exit(2)
            }
        }
    }

    pub(super) fn mirror(&self) -> Option<String> {
        if self.ctx.cached {
            return Some(crate::http::file_url(&self.vendor_cache()));
        }
        // made absolute when the cpanfile is read: see App::cpanfile
        self.cpanfile().ok().and_then(|c| c.mirrors.first().cloned())
    }

    pub(super) fn mirror_only(&self) -> bool {
        self.ctx.cached
    }

    pub(super) fn plain_mirrors(&self, mirror: Option<&str>) -> Vec<String> {
        match mirror {
            Some(m) if self.mirror_only() => vec![m.to_string()],
            Some(m) => vec![m.to_string(), DEFAULT_MIRROR.to_string()],
            None => vec![DEFAULT_MIRROR.to_string()],
        }
    }

    /// The engine's options, its home, and the directory its staging lib goes in.
    pub(super) fn engine_options(&self, has_snapshot: bool, mirror: Option<&str>, rebuild: bool) -> (crate::options::Options, PathBuf, PathBuf) {
        let home = caravan_home();
        let tmp = home.join("tmp").join(format!("carmel-{}", std::process::id()));

        let po = &self.ctx.opts;
        let indexes = self.index_set().cloned().map(|mut set| {
            for (m, i) in self.state.update.index_pins.borrow().iter() {
                set.pins.entry(m.clone()).or_insert_with(|| i.clone());
            }
            set
        });
        let (mirrors, mirror_only, mirror_first) = match &indexes {
            Some(set) => (set.download_mirrors(), false, false),
            None => (self.plain_mirrors(mirror), mirror.is_some() && self.mirror_only(), mirror.is_some() && !self.mirror_only()),
        };
        let defaults = crate::options::Options::default();
        let opts = crate::options::Options {
            jobs: po.jobs.map(|j| j.max(1)).unwrap_or(defaults.jobs),
            skip_installed: true,
            project: true,
            mirror_only,
            mirrors,
            indexes,
            // caravan test-deps runs the dependencies' suites
            notest: true,
            self_contained: true,
            // a name, not a path: `builder` hands the pins over in memory
            mirror_index: has_snapshot.then(|| "cpanfile.snapshot".to_string()),
            offline: self.ctx.cached || self.ctx.package_cached,
            // a mirror's release that doesn't fit lets CPAN's be asked, outside --frozen
            cascade_search: has_snapshot && !self.state.frozen.get(),
            artifact_repo: Some(self.builds_dir()),
            pure_perl: self.ctx.pure_perl().on,
            rebuild,
            verbose: crate::event::verbosity() == Some(crate::event::Verbosity::Raw),
            mirror_first,
            prefs_project: self.prefs_root(),
            prefs_dirs: Some(self.ctx.distroprefs().to_vec()),
            settings: self.ctx.settings.clone(),
            ..defaults
        };
        (opts, home, tmp)
    }

    /// `perl_ceiling`: a release whose META needs a newer perl than the cpanfile's `requires 'perl'`
    /// fails before it's configured.
    pub(super) fn picker(&self, snapshot: Option<&Snapshot>, mirror: Option<&str>, rebuild: bool, perl_ceiling: bool) -> std::sync::Arc<crate::resolve::Picker> {
        // the source policy holds before any lookup the Picker makes, the first walk's too
        let _ = self.sources();
        let (opts, _, _) = self.engine_options(snapshot.is_some(), mirror, rebuild);
        let mut picker = crate::resolve::Picker::from_options(&opts, cache_dir());
        picker.share_indexes(&self.state.indexes);
        picker.share_git_revs(&self.state.git.revs);
        if perl_ceiling && let Some(v) = self.perl_ceiling() {
            picker.set_perl_ceiling(v);
        }
        std::sync::Arc::new(picker)
    }

    pub(super) fn builder(&self, snapshot: Option<&Snapshot>, mirror: Option<String>, rebuild: bool, picker: std::sync::Arc<crate::resolve::Picker>) -> Result<Builder> {
        let (opts, home, tmp) = self.engine_options(snapshot.is_some(), mirror.as_deref(), rebuild);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        let cf = self.cpanfile().ok();
        let mut engine = crate::engine::Engine::with_picker(opts, crate::engine::Paths { home, cache_dir: cache_dir(), perl: self.perl().clone(), staging: std::path::absolute(tmp.join("perl5")).unwrap_or_else(|_| tmp.join("perl5")) }, Some(picker))?;
        if let Some(s) = snapshot {
            engine.set_local_index("cpanfile.snapshot", crate::index::PackagesIndex::from_entries(snapshot_packages(s).into_iter().map(|(p, (v, path))| (p, v.filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into()), path))));
        }
        if let Some(cf) = cf {
            engine.set_cpanfile_options(cf);
        }
        if let Some(c) = self.core_floor() {
            engine.set_core_floor(c);
        } else if !self.state.update.repin.borrow().is_empty() {
            // caravan update's re-picks: core doesn't count for them, so the release the walk took is
            // built though this perl's core satisfies it
            let mut c = crate::perl::CoreList::load(self.perl());
            for m in self.state.update.repin.borrow().iter() {
                c.versions.remove(m);
            }
            engine.set_core_floor(c);
        }
        if let Some(s) = snapshot {
            engine.set_core_substitutes(self.core_substitutes(s).into_values().flatten().collect());
        }
        if integrity_enabled() {
            let mut checks = crate::engine::ArchiveChecks::default();
            // an archive is checked before its Makefile.PL runs, so one without its hash never
            // gets that far
            if self.state.frozen.get() && self.index_set().is_some_and(|s| s.has_others()) {
                if !self.integrity_path().exists() {
                    bail!(
                        "There's no {}, and with --frozen an install from more than one package index needs it: an archive could come from either index, and its hash says which. Run `caravan install` without --frozen to write it, and commit it\n",
                        self.integrity_path().display()
                    );
                }
                checks.require_hashes = true;
                // a cached build is checked before a build uses it, so its code doesn't run first
                checks.cached_builds = true;
            }
            checks.locked = read_integrity(&self.integrity_path())?;
            if !self.state.frozen.get() {
                checks.sums = true;
                checks.only_public = self.only_public();
                checks.signatures = self.requires_signatures();
            }
            engine.set_checks(checks);
        }
        Ok(Builder { engine, tmp, counted: 0 })
    }

    pub(super) fn targets(&self, reqs: &Requirements) -> Vec<crate::engine::Target> {
        let mut targets = vec![];
        for (module, req) in &reqs.map {
            if module == "perl" {
                continue;
            }
            targets.push(crate::engine::Target { spec: module.clone(), version: Some(req.clone()).filter(|r| r != "0" && !r.is_empty()), source: None });
        }
        targets
    }

    /// A failure is reported here and remembered, not returned: the walk that follows says what's
    /// still missing, and why.
    fn run_builder(&self, b: &mut Builder, targets: Vec<crate::engine::Target>) -> Vec<PathBuf> {
        let ok = b.engine.build_targets(targets).ok();
        let built = b.engine.built_count();
        self.built.set(self.built.get() + built - b.counted);
        b.counted = built;
        if !ok {
            crate::log::print_failures(self.ctx.show_logs(), &self.ctx.settings);
        }
        *self.state.failures.borrow_mut() = b.engine.failures();
        self.reload_repo();
        if !ok {
            *self.state.build_failure.borrow_mut() = Some(BuildFailure { run: b.engine.log_path(), dists: b.engine.failed_logs() });
        }
        b.engine.artifacts()
    }

    /// Not with --frozen (the snapshot decides) or --cached (vendor/cache has what it has)
    fn perl_ceiling(&self) -> Option<Version> {
        self.min_perl().filter(|_| !self.state.frozen.get() && !self.ctx.cached)
    }

    pub(super) fn install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        let graph = self.resolve_and_build(root, snapshot, None)?;
        {
            // before anything is written
            let arts: Vec<&Artifact> = graph.artifacts().map(|(a, _)| a).collect();
            self.locked_hashes(&arts)?;
            self.check_signatures(&arts)?;
        }
        Ok(graph)
    }

    /// Walks the requirements and hands what no build satisfies to the engine, then walks on through
    /// the new builds, until nothing is missing or the engine couldn't build what it was asked for.
    /// `test_deps`: `root` is the extra requirements `caravan test-deps` puts on @INC, with whose
    /// tests ask for each module.
    pub(super) fn resolve_and_build(&self, root: Requirements, snapshot: Option<&Snapshot>, test_deps: Option<&HashMap<String, String>>) -> Result<ResolvedGraph> {
        let root_why = test_deps;
        let test_deps = test_deps.is_some();
        self.resolve_git_pins()?;
        if !test_deps {
            self.check_vendor_cache(snapshot, &root)?;
        }
        let mirror = self.mirror();
        let constraints: Vec<Constraint> = self.locked().map(|l| l.constraints()).unwrap_or_default();
        let mut builder: Option<Builder> = None;
        let mut picked: Option<HashSet<PathBuf>> = None;
        // (module, requirement) pairs the engine was already asked for
        let mut asked: HashSet<(String, String)> = HashSet::new();
        if let Some(s) = snapshot {
            self.repo().preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        let picker = self.picker(snapshot, mirror.as_deref(), false, !test_deps);
        loop {
            let (artifacts, missing, graph, merged, pins) = {
                let mut merged = root.clone();
                let mut missing = Requirements::default();
                let mut artifacts = vec![];
                let repo = self.repo();
                let mut resolver = self.resolver(&repo, snapshot);
                resolver.picked = picked.as_ref();
                resolver.constraints = constraints.clone();
                if let Some(why) = root_why {
                    resolver.root_why = why.clone();
                } else if self.test_edges() {
                    self.walk_test_edges(&mut resolver)?;
                }
                resolver.picker = &picker;
                resolver.latest = self.state.prefer_latest.get() && !self.state.frozen.get() && !test_deps;
                resolver.resolve(
                    &mut merged,
                    &mut |a, _| artifacts.push(a.path.clone()),
                    &mut |m, v, _| missing.add(m, v),
                )?;
                let pins = resolver.unbuilt_pins.take();
                *self.state.test_asked.borrow_mut() = resolver.test_asked.take();
                *self.state.on_core.borrow_mut() = resolver.on_core.take();
                let rec = resolver.graph.into_inner();
                (artifacts, missing, ResolvedGraph { repo: repo.clone(), rec }, merged, pins)
            };
            if let Some(min) = self.perl_ceiling().filter(|_| !test_deps) {
                let repo = self.repo();
                let arts: Vec<&Artifact> = artifacts.iter().filter_map(|p| repo.by_path(p)).collect();
                *self.state.walk_too_new.borrow_mut() = too_new_for_perl(&arts, &min).into_iter().map(|(a, want)| (a.distname(), self.artifact_too_new(a, want))).collect();
            }
            if missing.map.is_empty() {
                return Ok(graph);
            }
            let keys: Vec<String> = missing.map.keys().cloned().collect();
            // when there's nothing new to ask for, the engine couldn't build what's missing
            let new: Requirements = Requirements { map: missing.map.iter().filter(|(m, v)| !asked.contains(&((*m).clone(), (*v).clone()))).map(|(m, v)| (m.clone(), v.clone())).collect() };
            let stalled = new.map.is_empty();
            if test_deps {
                if stalled {
                    bail!("! Couldn't build test dependencies: {}\n{}", keys.join(", "), self.unexplained_fetch_failures(&Requirements::default()).concat());
                }
                println!("Building test dependencies: {}", keys.join(", "));
            } else if self.state.frozen.get()
                && let Some(s) = snapshot
            {
                let new: Vec<&str> = keys.iter().map(String::as_str).filter(|m| s.find_module(m).is_none()).collect();
                if !new.is_empty() {
                    bail!("{} not in cpanfile.snapshot, and --frozen installs only what it pins. Run `caravan install` without --frozen to update the snapshot\n", new.join(", "));
                }
            }
            if !test_deps && stalled {
                let said = self.explain_stalled(&missing, &constraints, mirror.as_deref());
                bail!("{said}{}", crate::pause::install_note(&said));
            }
            asked.extend(new.map.iter().map(|(m, v)| (m.clone(), v.clone())));
            let b = match &mut builder {
                Some(b) => b,
                None => builder.insert(self.builder(snapshot, mirror.clone(), false, picker.clone())?),
            };
            picker.pin_releases(pins);
            // one version of a module for every requirer, and the walk's builds reused as they are
            b.engine.seed(&merged, graph.picks());
            picked = Some(self.run_builder(b, self.targets(&new)).into_iter().collect());
        }
    }

    fn explain_stalled(&self, missing: &Requirements, constraints: &[Constraint], mirror: Option<&str>) -> String {
        // the causes first: a dist waiting on a missing module shows up as "failed to build" too
        let mut lines: Vec<String> = missing
            .map
            .iter()
            .map(|(m, v)| {
                let why: String = constraints.iter().filter(|c| &c.module == m).map(|c| format!("  {}: {}\n", show_req(&c.req), c.why)).collect();
                let tests: String = self.state.test_asked.borrow().get(m).map(|dists| format!("  {m} is needed by the tests of {} (lock-test-deps = true pins what the dependencies' tests need)\n", dists.join(", "))).unwrap_or_default();
                let said = self.explain_missing(m, v, mirror);
                if said.is_empty() { said } else { said + &why + &tests }
            })
            .collect();
        let hint = self.locked().map(|l| &l.held).filter(|h| constraints.iter().any(|c| missing.map.contains_key(&c.module) && h.is_snapshot(&c.why))).map(|h| format!("{}\n", h.hint));
        lines.retain(|l| !l.is_empty());
        lines.extend(self.explain_perl_too_new_releases());
        lines.extend(self.unexplained_fetch_failures(missing));
        lines.sort_by_key(|l| {
            if l.contains(" wasn't built: ") {
                2
            } else if l.contains(" failed to build\n") || l.contains(" didn't install\n") || l.contains(": its tests failed") {
                1
            } else {
                0
            }
        });
        lines.extend(hint);
        // a dist that asks, when it's configured, for a module the snapshot doesn't pin (Carton #252)
        for (dist, deps) in self.state.failures.borrow().bailed.iter() {
            let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
            if let Some(e) = self.explain_frozen_unpinned(dist, &deps).filter(|e| !lines.contains(e)) {
                lines.push(e);
            }
        }
        lines.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_failure_names_the_right_log() {
        let f = BuildFailure { run: "/w/build.log".into(), dists: vec![("Bar-1.0".into(), "/w/Bar-1.0.log".into())] };
        assert_eq!(f.log(&["Bar-1.0"]), Path::new("/w/Bar-1.0.log"));
        assert_eq!(f.log(&["Foo-1.0"]), Path::new("/w/build.log"), "Foo failed before it had a log: not Bar's");
        assert_eq!(f.log(&[]), Path::new("/w/Bar-1.0.log"));
        let two = BuildFailure { dists: vec![("A".into(), "/w/A.log".into()), ("B".into(), "/w/B.log".into())], ..f };
        assert_eq!(two.log(&[]), Path::new("/w/build.log"));
    }
}
