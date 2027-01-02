//! The develop requirements' own perl floor: `on develop => sub { requires 'perl', V }`.
//!
//! A CPAN dist's top-level `requires 'perl'` is the perl it promises its users, and its
//! author tools (Minilla, Test::MinimumVersion::Fast) may need a newer one. When the develop
//! phase names a higher floor, the install resolves in two stages: first what runtime, test
//! and the features need, against `requires 'perl'` and its core list, as before; then the
//! whole cpanfile, where the releases only develop reaches are checked against the develop
//! floor and the modules the first stage didn't reach count as core by that floor's perls.
//! A release both reach stays under `requires 'perl'`. On a perl below the develop floor the
//! develop requirements are left out, and a snapshot there is only read (as `--frozen` reads
//! it): the commands that would write it refuse.

use super::*;

#[derive(Default)]
pub(super) struct DevelopState {
    /// the second stage is resolving: the develop floor is the ceiling
    pub(super) stage: std::cell::Cell<bool>,
    /// the second stage's core list: `requires 'perl'`'s, with what every perl from the
    /// develop floor up has in core for the modules the first stage didn't reach. Made anew
    /// for each two-stage resolve (an update installs first, then resolves again), and kept
    /// after it for the walks over its result; leaked, as `core()` lends it out for the run
    pub(super) core_list: std::cell::Cell<Option<&'static crate::perl::CoreList>>,
    pub(super) core: std::cell::Cell<Option<&'static HashMap<String, String>>>,
    /// the dists (Foo-1.0) the last two-stage install reached from develop alone
    pub(super) only: std::cell::RefCell<HashSet<String>>,
    /// below the develop floor, the snapshot is read as `--frozen` reads it
    pub(super) read_only: std::cell::Cell<bool>,
}

/// The lowest perl a `requires 'perl'` value allows, read as `App::min_perl` reads it
fn perl_minimum(want: &str) -> Option<Version> {
    Requirement::parse(&crate::store::decimal_perl_version(want)).ok()?.minimum.filter(|v| !v.is_zero())
}

impl App {
    /// The cpanfile's `on develop => sub { requires 'perl', V }`, when it's higher than the
    /// top-level `requires 'perl'` (or there's none): one no higher changes nothing
    pub(super) fn develop_floor(&self) -> Option<Version> {
        let v = perl_minimum(&self.cpanfile().ok()?.develop_requires_perl()?)?;
        match self.min_perl() {
            Some(m) if v <= m => None,
            _ => Some(v),
        }
    }

    /// The perl in use is below the develop floor: the develop requirements are left out
    pub(super) fn develop_skipped(&self) -> bool {
        self.develop_floor().is_some_and(|f| Version::parse(&self.perl().version).is_some_and(|v| v < f))
    }

    /// "perl 5.24.0": the develop floor, as messages say it
    fn develop_floor_shown(&self) -> String {
        self.develop_floor().map(|f| format!("perl {}", crate::perl::dotted(&f.canonical()))).unwrap_or_default()
    }

    /// "perl 5.16.3": the perl in use
    fn running_perl_shown(&self) -> String {
        format!("perl {}", crate::perl::dotted(&self.perl().version))
    }

    /// The modules the cpanfile's develop requirements name and no runtime or test
    /// requirement does (every feature's)
    pub(super) fn develop_only_modules(&self) -> Result<BTreeSet<String>> {
        let cf = self.cpanfile()?;
        let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).collect();
        let prereqs = cf.prereqs_with(&feats)?;
        let strict: HashSet<&String> = ["runtime", "test"].into_iter().filter_map(|p| prereqs.get(p, "requires")).flat_map(|m| m.keys()).collect();
        Ok(prereqs.get("develop", "requires").map(|m| m.keys().filter(|m| *m != "perl" && !strict.contains(m)).cloned().collect()).unwrap_or_default())
    }

    /// The first stage's requirements, when the install resolves in two stages: those of
    /// `root` on the modules the cpanfile's runtime and test requirements name (every
    /// feature's). `root` can have more: an update's minimums for the dependencies, which
    /// the second stage takes. None for one stage: no `requires 'perl'`, no develop floor
    /// above it, a perl below it (develop is left out), or nothing only develop asks for.
    pub(super) fn develop_stages(&self, root: &Requirements) -> Result<Option<Requirements>> {
        if self.min_perl().is_none() || self.develop_floor().is_none() || self.develop_skipped() {
            return Ok(None);
        }
        if self.develop_only_modules()?.is_empty() {
            return Ok(None);
        }
        let strict = self.requirements_without(&["develop"], &[])?;
        Ok(Some(Requirements { map: root.map.iter().filter(|(m, _)| strict.map.contains_key(*m)).map(|(m, v)| (m.clone(), v.clone())).collect() }))
    }

    /// Resolve and build `strict` (what runtime, test and the features need) against
    /// `requires 'perl'`, then all of `root` with the develop floor as the ceiling and its
    /// perls' core for what the first stage didn't reach. What `strict` reaches in the end
    /// is checked against `requires 'perl'` again: develop may have asked for a newer
    /// release of a module they share.
    pub(super) fn install_in_stages(&self, root: Requirements, strict: Requirements, snapshot: Option<&Snapshot>) -> Result<ResolvedGraph> {
        // the first stage counts core by requires 'perl' alone
        self.develop.core_list.set(None);
        self.develop.core.set(None);
        let first = self.resolve_and_build(strict.clone(), snapshot, None)?;
        self.set_develop_core(&first);
        drop(first);
        self.develop.stage.set(true);
        let graph = self.resolve_and_build(root, snapshot, None);
        self.develop.stage.set(false);
        let graph = graph?;
        let strict_paths: HashSet<PathBuf> = graph.full_closure(|m| strict.map.contains_key(m)).into_iter().collect();
        if let Some(min) = self.perl_ceiling() {
            let repo = self.repo();
            let arts: Vec<&Artifact> = graph.paths().iter().filter(|p| strict_paths.contains(*p)).filter_map(|p| repo.by_path(p)).collect();
            let too_new: Vec<TooNew> = too_new_for_perl(&arts, &min).into_iter().map(|(a, want)| self.artifact_too_new(a, want)).collect();
            if !too_new.is_empty() {
                bail!("error: {}The runtime or test requirements need these too, so requires 'perl' holds for them, whichever requirement asks for the release.\n", perl_too_new_error(&min, &too_new, false));
            }
        }
        *self.develop.only.borrow_mut() = graph.artifacts().filter(|(a, _)| !strict_paths.contains(&a.path)).map(|(a, _)| a.distname()).collect();
        Ok(graph)
    }

    /// The second stage's core list, from the modules `first` (the first stage's graph)
    /// reached: those keep `requires 'perl'`'s core, the rest count as core by every perl
    /// from the develop floor up
    fn set_develop_core(&self, first: &ResolvedGraph) {
        let rec = &first.rec;
        let mut reached: HashSet<String> = rec.roots.iter().chain(rec.edges.iter().flatten()).map(|e| e.module.clone()).collect();
        reached.extend(first.artifacts().flat_map(|(a, _)| a.provides().keys().cloned().collect::<Vec<_>>()));
        let Some(floor) = self.develop_floor() else { return };
        let mut list = self.core_floor().unwrap_or_else(|| crate::perl::CoreList::load(self.perl()));
        let dev = crate::perl::CoreList::load_for(self.perl(), Some(&format!("{}+", floor.canonical())));
        if dev.known {
            let v = |s: &Option<String>| Version::parse(s.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")).unwrap_or_else(Version::zero);
            for (m, dv) in dev.versions {
                if reached.contains(&m) || dev.deprecated.contains(&m) || list.deprecated.contains(&m) {
                    continue;
                }
                if list.versions.get(&m).is_none_or(|lv| v(&dv) > v(lv)) {
                    list.versions.insert(m, dv);
                }
            }
        }
        let list: &'static crate::perl::CoreList = Box::leak(Box::new(list));
        self.develop.core.set(Some(Box::leak(Box::new(list.satisfying()))));
        self.develop.core_list.set(Some(list));
    }

    /// For a walk over what an install built (`graph`, the test graph): with a develop
    /// floor, the core its second stage counted, from a first walk over the runtime and test
    /// requirements. Nothing is built; a build the walk lacks is the later walk's to report.
    pub(super) fn walk_develop_core(&self, root: &Requirements, snapshot: Option<&Snapshot>, test_edges: bool) -> Result<()> {
        let Some(strict) = self.develop_stages(root)? else { return Ok(()) };
        self.develop.core_list.set(None);
        self.develop.core.set(None);
        let repo = self.repo();
        let mut resolver = self.resolver(&repo, snapshot);
        if test_edges {
            self.walk_test_edges(&mut resolver)?;
        }
        let mut strict = strict;
        // a pin that can't hold is the later walk's to report
        let _ = resolver.resolve(&mut strict, &mut |_, _| {}, &mut |_, _, _| {});
        let first = ResolvedGraph { repo: repo.clone(), rec: resolver.graph.into_inner() };
        self.set_develop_core(&first);
        Ok(())
    }

    /// The dists of `snap` that only the develop requirements need: those the last install
    /// reached from develop alone, and the pins they require by the snapshot's recorded
    /// requirements (a pin kept for another OS), unless a dist the rest reaches requires it
    /// too. A pin neither reaches stays under `requires 'perl'`.
    pub(super) fn develop_only_in(&self, snap: &Snapshot, artifacts: &[&Artifact]) -> HashSet<String> {
        let only = self.develop.only.borrow();
        if only.is_empty() {
            return HashSet::new();
        }
        let reach = |seeds: Vec<String>| -> HashSet<String> {
            let mut seen: HashSet<String> = HashSet::new();
            let mut todo = seeds;
            while let Some(name) = todo.pop() {
                if !seen.insert(name.clone()) {
                    continue;
                }
                if let Some(d) = snap.dists.iter().find(|d| d.name == name) {
                    todo.extend(d.requirements.keys().filter(|m| *m != "perl").filter_map(|m| snap.find_module(m)).map(|d| d.name.clone()));
                }
            }
            seen
        };
        let strict = reach(artifacts.iter().map(|a| a.distname()).filter(|n| !only.contains(n)).collect());
        reach(only.iter().cloned().collect()).into_iter().filter(|n| !strict.contains(n)).collect()
    }

    /// When the perl in use is below the develop floor, before an install: say that the
    /// develop requirements are left out, refuse `--with-develop`, and read the snapshot as
    /// `--frozen` does, so this perl never writes it without the develop pins
    pub(super) fn below_develop_floor(&self, snapshot: Option<&Snapshot>) -> Result<()> {
        if !self.develop_skipped() {
            return Ok(());
        }
        if self.ctx.rollout_local && self.ctx.opts.with_develop {
            bail!(
                "--with-develop: the develop requirements need {} (the cpanfile's on develop requires 'perl'), and this is {}. Leave out --with-develop, or use perl {} or newer\n",
                self.develop_floor_shown(),
                self.running_perl_shown(),
                self.develop_floor().map(|f| crate::perl::dotted(&f.canonical())).unwrap_or_default()
            );
        }
        crate::event::say(&format!("Skipping the develop requirements: they need {} (the cpanfile's on develop requires 'perl'), and this is {}", self.develop_floor_shown(), self.running_perl_shown()));
        if snapshot.is_some() && !self.frozen.get() {
            self.frozen.set(true);
            self.develop.read_only.set(true);
        }
        Ok(())
    }

    /// What an install that read the snapshot as `--frozen` does, because the perl is below
    /// the develop floor, adds to its error
    pub(super) fn read_only_note(&self) -> String {
        if !self.develop.read_only.get() {
            return String::new();
        }
        format!(
            "cpanfile.snapshot isn't changed on this perl: the develop requirements need {} (the cpanfile's on develop requires 'perl'), and this is {}. To update the snapshot, run caravan install on {} or newer\n",
            self.develop_floor_shown(),
            self.running_perl_shown(),
            self.develop_floor_shown()
        )
    }

    /// `caravan add`, `remove`, `update` and `prune` write the snapshot, which needs the
    /// develop requirements resolved: on a perl below their floor, they refuse
    pub(super) fn refuse_below_develop_floor(&self, command: &str) -> Result<()> {
        if !self.develop_skipped() {
            return Ok(());
        }
        bail!(
            "caravan {command} writes cpanfile.snapshot, which needs the develop requirements resolved: they need {} (the cpanfile's on develop requires 'perl'), and this is {}. Run it on {} or newer\n",
            self.develop_floor_shown(),
            self.running_perl_shown(),
            self.develop_floor_shown()
        )
    }

    /// With no develop floor, when the releases that need a newer perl than `requires 'perl'`
    /// may be the develop requirements': the line that gives those a floor of their own
    pub(super) fn develop_floor_hint(&self, releases: &[TooNew]) -> String {
        if self.develop.stage.get() || self.develop_floor().is_some() || self.develop_only_modules().map_or(true, |m| m.is_empty()) {
            return String::new();
        }
        let Some(want) = releases.iter().filter_map(|t| perl_minimum(&t.want)).max() else { return String::new() };
        format!("If only the develop requirements need them, give those a perl of their own:\n  on develop => sub {{ requires 'perl', '{}' }};\n", want.canonical())
    }
}
