//! Resolving a project's requirements to builds, and building what's missing.

use super::*;

const DEFAULT_MIRROR: &str = "https://cpan.metacpan.org/";

/// The engine a project's resolve builds with, and its staging lib: made when a walk first
/// finds something to build, and asked again for what later walks find
pub(super) struct Builder {
    engine: crate::engine::Engine,
    tmp: PathBuf,
    /// how many of its builds `BUILT` has counted
    counted: usize,
}

impl Drop for Builder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

/// The logs of a build that failed: the run's build.log, and the failed dists' own
pub(super) struct BuildFailure {
    run: PathBuf,
    dists: Vec<(String, PathBuf)>,
}

impl BuildFailure {
    /// The log to point at for one of `names` (a dist, `Foo-1.0`): its own, else the run's
    /// (it failed before it had one). For no name (what failed is the run's to say), the
    /// one dist's that failed, if one did.
    pub(super) fn log(&self, names: &[&str]) -> &Path {
        let found = match names {
            [] => if let [one] = &self.dists[..] { Some(one) } else { None },
            _ => names.iter().find_map(|n| self.dists.iter().find(|(d, _)| d == n)),
        };
        found.map_or(&self.run, |(_, p)| p)
    }
}

/// package -> (version, pathname). The last dist with a package wins, as Carton::Index
/// (Carton's and Carmel's --mirror-index) has it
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
    /// The Picker a project asks what's latest, and what the newest release that fits
    /// is (`caravan update`'s floor, `caravan outdated`, why a module is missing): the project's
    /// mirrors, no snapshot. A resolve's own Picker (`picker`) shares
    /// its indexes.
    pub(super) fn lookups(&self) -> &crate::resolve::Picker {
        self.state.lookups.get_or_init(|| self.picker(None, self.mirror().as_deref(), false, true))
    }

    /// What the run may contact: `caravan install --cached` is offline; the main
    /// CLI's default index, when it isn't public CPAN, replaces public CPAN's services.
    /// Made the process-wide mode,
    /// which the cooldown's lookups go by.
    pub(super) fn sources(&self) -> crate::sources::Sources {
        use crate::sources::{Mode, Sources};
        let s = if self.ctx.cached || self.ctx.package_cached {
            crate::engine::set_vendor_archives(self.vendor_cache());
            Sources::new(Mode::Offline, None)
        } else if let Some(set) = self.index_set() {
            Sources::for_indexes(set)
        } else if self.mirror_only() {
            // the mirrors say whether it keeps to public CPAN or a DarkPAN
            let mirrors = self.plain_mirrors(self.mirror().as_deref());
            Sources::for_mirrors(Mode::MirrorOnly, &mirrors.iter().map(String::as_str).collect::<Vec<_>>())
        } else {
            Sources::new(Mode::Normal, None)
        };
        crate::sources::restrict(&s);
        s
    }

    /// The main CLI's package indexes (`crate::indexes`): the command line's, the
    /// environment's, then the project's (its cpanfile's `mirror` lines, its caravan.toml's
    /// `[[index]]`, and the modules pinned to one). None with no index configured, or with
    /// --cached (vendor/cache, offline): those take the mirrors' path. One that's
    /// wrong (a module pinned to two indexes) ends the command, as a bad cooldown does.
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

    /// The mirror alone: --cached's vendor/cache
    pub(super) fn mirror_only(&self) -> bool {
        self.ctx.cached
    }

    /// The mirrors a build fetches from without the indexes (`index_set`): --cached's
    /// vendor/cache alone; else `mirror`, then CPAN; else CPAN. With indexes, they're the
    /// indexes' (`IndexSet::download_mirrors`).
    pub(super) fn plain_mirrors(&self, mirror: Option<&str>) -> Vec<String> {
        match mirror {
            Some(m) if self.mirror_only() => vec![m.to_string()],
            Some(m) => vec![m.to_string(), DEFAULT_MIRROR.to_string()],
            None => vec![DEFAULT_MIRROR.to_string()],
        }
    }

    /// The options of the engine that builds for this project, its home, and the directory
    /// its staging lib goes in (a lib of its own, which a build never installs into:
    /// dependencies come from the artifact repository). `has_snapshot`: the snapshot's pins are searched first.
    pub(super) fn engine_options(&self, has_snapshot: bool, mirror: Option<&str>, rebuild: bool) -> (crate::options::Options, PathBuf, PathBuf) {
        let home = caravan_home();
        let tmp = home.join("tmp").join(format!("carmel-{}", std::process::id()));

        let po = &self.ctx.opts;
        // the indexes, or the mirrors without them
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
            // a project's builder: a requirement core already satisfies isn't built (the
            // lib is self-contained, so only core counts) and isn't announced; configure
            // requirements are pinned; the command's error explains what failed
            // (`App::explain_missing`)
            project: true,
            mirror_only,
            mirrors,
            indexes,
            // a project install runs no dependency tests: caravan test-deps runs their suites
            notest: true,
            self_contained: true,
            // the snapshot's pins are searched first (handed over in memory by `builder`);
            // past them, the mirrors, unless frozen
            mirror_index: has_snapshot.then(|| "cpanfile.snapshot".to_string()),
            offline: self.ctx.cached || self.ctx.package_cached,
            // a mirror's release that doesn't fit lets CPAN's be asked, outside --frozen
            cascade_search: has_snapshot && !self.state.frozen.get(),
            artifact_repo: Some(self.builds_dir()),
            // with the artifact repository it goes with (the engine doesn't read the shell's
            // PUREPERL_ONLY over it)
            pure_perl: self.ctx.pure_perl().on,
            rebuild,
            // the main CLI: its output levels; -vv streams the builds' output
            // a project command's error says why (`App::explain_missing`)
            verbose: crate::event::verbosity() == Some(crate::event::Verbosity::Raw),
            mirror_first,
            // the project's own recipes (vendor/prefs); a script's or a tool's environment
            // has none
            prefs_project: self.prefs_root(),
            prefs_dirs: Some(self.ctx.distroprefs().to_vec()),
            settings: self.ctx.settings.clone(),
            ..defaults
        };
        (opts, home, tmp)
    }

    /// The Picker of a resolve: the walk asks it for builds, and the engine that builds
    /// what's missing, for releases (`builder`). `perl_ceiling`: a release whose META needs a
    /// newer perl than the cpanfile's `requires 'perl'` fails before it's configured. Not
    /// with --cached (offline, vendor/cache has what it has) or --frozen (the snapshot
    /// decides): the check before the snapshot is written still stands
    pub(super) fn picker(&self, snapshot: Option<&Snapshot>, mirror: Option<&str>, rebuild: bool, perl_ceiling: bool) -> std::sync::Arc<crate::resolve::Picker> {
        // the source policy holds before any lookup the Picker makes, the first walk's too
        let _ = self.sources();
        let (opts, _, _) = self.engine_options(snapshot.is_some(), mirror, rebuild);
        let mut picker = crate::resolve::Picker::from_options(&opts, cache_dir());
        picker.share_indexes(&self.state.indexes);
        picker.share_git_revs(&self.state.git.revs);
        if perl_ceiling && let Some(v) = self.perl_ceiling() {
            // the cpanfile's `requires 'perl'`, not the perl in use
            picker.set_perl_ceiling(v);
        }
        std::sync::Arc::new(picker)
    }

    /// The engine that builds what a resolve finds missing into the artifact repository
    /// (Carmel::Builder), asking `picker` for the releases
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
        // the engine counts core as the resolver does, so it builds what the snapshot pins
        if let Some(c) = self.core_floor() {
            engine.set_core_floor(c);
        } else if !self.state.update.repin.borrow().is_empty() {
            // caravan update's re-picks with no floor: core doesn't count for them, so the
            // release the walk took is built though this perl's core satisfies it
            let mut c = crate::perl::CoreList::load(self.perl());
            for m in self.state.update.repin.borrow().iter() {
                c.versions.remove(m);
            }
            engine.set_core_floor(c);
        }
        // a dependency on a pin this perl's core is used in place of isn't built
        if let Some(s) = snapshot {
            engine.set_core_substitutes(self.core_substitutes(s).into_values().flatten().collect());
        }
        if integrity_enabled() {
            let mut checks = crate::engine::ArchiveChecks::default();
            // --frozen from more than one index: an archive is checked before its
            // Makefile.PL runs, so one without its hash never gets that far
            if self.state.frozen.get() && self.index_set().is_some_and(|s| s.has_others()) {
                if !self.integrity_path().exists() {
                    bail!(
                        "There's no {}, and with --frozen an install from more than one package index needs it: an archive could come from either index, and its hash says which. Run `caravan install` without --frozen to write it, and commit it\n",
                        self.integrity_path().display()
                    );
                }
                checks.require_hashes = true;
                // and a cached build is checked before a build uses it, so its code doesn't
                // run unless it's from the locked archive. Otherwise the project's check
                // after the resolve compares the builds with the lock.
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

    /// What to build for `reqs`, the requirements a walk found no build for: each by its
    /// module's name. The engine takes a cpanfile `url` (Carmel #72, #96), `dist` or `git`
    /// from the module's options, with the `mirror` and build options, and the
    /// release of a module the snapshot pins from the Picker (`Picker::pin_releases`).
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

    /// Have `b` build `targets`; what it built or reused so far. A failure is reported
    /// here and remembered (`failures`, `build_failure`), not returned: the
    /// walk that follows says what's still missing, and why.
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
        // remembered so that a resulting "Can't find an artifact" points at the real failure
        if !ok {
            *self.state.build_failure.borrow_mut() = Some(BuildFailure { run: b.engine.log_path(), dists: b.engine.failed_logs() });
        }
        b.engine.artifacts()
    }

    /// The perl releases that need a newer one are passed over for, as they're picked:
    /// the main CLI, the cpanfile's `requires 'perl'`; `caravan carmel` and
    /// `caravan carton`, the perl in use, where Carmel and Carton would build the
    /// newest and fail. Not with --frozen (the snapshot decides) or --cached (offline:
    /// vendor/cache has what it has)
    fn perl_ceiling(&self) -> Option<Version> {
        self.min_perl().filter(|_| !self.state.frozen.get() && !self.ctx.cached)
    }

    pub(super) fn install(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        let graph = self.resolve_and_build(root, snapshot, None)?;
        {
            // before anything is written (MySetup, snapshot, local/)
            let arts: Vec<&Artifact> = graph.artifacts().map(|(a, _)| a).collect();
            self.locked_hashes(&arts)?;
            self.check_signatures(&arts)?;
        }
        Ok(graph)
    }

    /// Resolve `root` to a graph of builds: one run of the resolver, which walks the
    /// requirements over its sources (the engine's picks so far, the snapshot, the cpanfile's
    /// pins, the artifact repository) and hands what no build satisfies to the engine, which
    /// picks releases from the rest (the snapshot's pins, the mirrors, MetaDB, MetaCPAN) and
    /// builds them, seeing every requirement and pick of the walk. The walk then goes on
    /// through the new builds, and asks again for what they need that isn't built, until
    /// nothing is missing or the engine couldn't build what it was asked for.
    /// `test_deps`: `root` is the extra requirements `caravan test-deps` puts on @INC, with
    /// whose tests ask for each module (no "latest" floor, no Using lines).
    pub(super) fn resolve_and_build(&self, root: Requirements, snapshot: Option<&Snapshot>, test_deps: Option<&HashMap<String, String>>) -> Result<ResolvedGraph> {
        let root_why = test_deps;
        let test_deps = test_deps.is_some();
        self.resolve_git_pins()?;
        if !test_deps {
            self.check_vendor_cache(snapshot, &root)?;
        }
        let mirror = self.mirror();
        // `caravan run --with` in a project, and caravan test-deps: the project's versions, which
        // they keep
        let constraints: Vec<Constraint> = self.locked().map(|l| l.constraints()).unwrap_or_default();
        let mut builder: Option<Builder> = None;
        // what the engine built or reused so far: its picks
        let mut picked: Option<HashSet<PathBuf>> = None;
        // what the engine was already asked for: (module, requirement)
        let mut asked: HashSet<(String, String)> = HashSet::new();
        if let Some(s) = snapshot {
            self.repo().preload(&s.dists.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        }
        // one list of sources for the run: the walk asks it for builds, the engine's tasks
        // for the releases of what's missing
        let picker = self.picker(snapshot, mirror.as_deref(), false, !test_deps);
        loop {
            let (artifacts, missing, graph, merged, pins) = {
                let mut merged = root.clone();
                let mut missing = Requirements::default();
                let mut artifacts = vec![];
                let repo = self.repo();
                // new requirements (all of them, without a snapshot) resolve to the latest (Carmel #65)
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
            // a build the walk took that needs a newer perl than the cpanfile's: listed with
            // the engine's, should the run stop; else the snapshot check says so
            if let Some(min) = self.perl_ceiling().filter(|_| !test_deps) {
                let repo = self.repo();
                let arts: Vec<&Artifact> = artifacts.iter().filter_map(|p| repo.by_path(p)).collect();
                *self.state.walk_too_new.borrow_mut() = too_new_for_perl(&arts, &min).into_iter().map(|(a, want)| (a.distname(), self.artifact_too_new(a, want))).collect();
            }
            if missing.map.is_empty() {
                return Ok(graph);
            }
            let keys: Vec<String> = missing.map.keys().cloned().collect();
            // what the engine hasn't been asked for yet; when there's none, it couldn't build
            // what's missing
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
                // the causes first: a module nothing can satisfy, before the dists that didn't
                // build (one waiting on it shows up as "failed to build" too)
                let mut lines: Vec<String> = missing
                    .map
                    .iter()
                    .map(|(m, v)| {
                        // and why it wants an older release than the latest
                        let why: String = constraints.iter().filter(|c| &c.module == m).map(|c| format!("  {}: {}\n", show_req(&c.req), c.why)).collect();
                        // lock-test-deps: whose tests it's for
                        let tests: String = self.state.test_asked.borrow().get(m).map(|dists| format!("  {m} is needed by the tests of {} (lock-test-deps = true pins what the dependencies' tests need)\n", dists.join(", "))).unwrap_or_default();
                        let said = self.explain_missing(m, v, mirror.as_deref());
                        if said.is_empty() { said } else { said + &why + &tests }
                    })
                    .collect();
                // caravan run --with: a module the project's versions narrow, which says what to do
                let hint = self.locked().map(|l| &l.held).filter(|h| constraints.iter().any(|c| missing.map.contains_key(&c.module) && h.is_snapshot(&c.why))).map(|h| format!("{}\n", h.hint));
                // the releases that need a newer perl than the cpanfile's, all at once: what
                // a dependency of them is for shows as "wasn't built" below
                lines.retain(|l| !l.is_empty());
                lines.extend(self.explain_perl_too_new_releases());
                // a dependency the engine found whose archive didn't download (the walk's
                // missing modules say only that what they need failed): its cause, once
                lines.extend(self.unexplained_fetch_failures(&missing));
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
                // --frozen and a dist that asks, when it's configured, for a module the
                // snapshot doesn't pin (Carton #252), where no error above says so
                for (dist, deps) in self.state.failures.borrow().bailed.iter() {
                    let deps: Vec<&str> = deps.iter().map(|d| d.strip_suffix(" failed").unwrap_or(d)).collect();
                    if let Some(e) = self.explain_frozen_unpinned(dist, &deps).filter(|e| !lines.contains(e)) {
                        lines.push(e);
                    }
                }
                let said = lines.concat();
                bail!("{said}{}", crate::pause::install_note(&said));
            }
            asked.extend(new.map.iter().map(|(m, v)| (m.clone(), v.clone())));
            let b = match &mut builder {
                Some(b) => b,
                None => builder.insert(self.builder(snapshot, mirror.clone(), false, picker.clone())?),
            };
            // the snapshot's release for each module the walk found pinned and unbuilt
            picker.pin_releases(pins);
            // the engine sees what the walk merged and picked: one version of a module for
            // every requirer, and the walk's builds reused as they are
            b.engine.seed(&merged, graph.picks());
            picked = Some(self.run_builder(b, self.targets(&new)).into_iter().collect());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a named dist's failure points at its own log, else the run's; only an error that
    /// names none takes the one dist log there is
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
