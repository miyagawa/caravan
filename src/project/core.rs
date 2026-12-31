//! What a project leaves to the perl's core modules.

use super::*;

impl App {
    /// The lowest perl the cpanfile's `requires 'perl'` allows, read as CPAN::Meta and the
    /// perl selection (perls::for_cpanfile) read it: 5.036 or v5.36.0; 5.36 is 5.360. None
    /// without one.
    pub(super) fn min_perl(&self) -> Option<Version> {
        let cf = self.cpanfile().ok()?;
        let want = cf.prereqs.get("runtime", "requires")?.get("perl")?.clone();
        Requirement::parse(&crate::store::decimal_perl_version(&want)).ok()?.minimum.filter(|v| !v.is_zero())
    }

    /// With `requires 'perl'`, the modules core in every perl from that one up, each at its
    /// lowest version among them; None without one.
    pub(super) fn core_floor(&self) -> Option<crate::perl::CoreList> {
        let m = self.min_perl()?;
        Some(crate::perl::CoreList::load_for(self.perl(), Some(&format!("{}+", m.canonical())))).filter(|c| c.known)
    }

    /// The core modules and their versions ("" for undef) the snapshot can leave out: this
    /// perl's, or when the cpanfile has `requires 'perl'`, those core in every perl from that
    /// version up, each at its lowest version among them, so the snapshot installs on all of
    /// them (the main CLI only). Not a deprecated one: it leaves core in a later
    /// perl, so the snapshot pins it. The engine counts core by the same rule
    /// (`perl::core_count`, with the same list as its floor, or self-contained on this perl's).
    /// Cached per perl.
    pub(super) fn core(&self) -> &HashMap<String, String> {
        self.core.get_or_init(|| self.core_floor().unwrap_or_else(|| crate::perl::CoreList::load(self.perl())).satisfying())
    }

    /// This perl's own core modules and their versions (`core` without the floor), cached
    pub(super) fn running_core(&self) -> &HashMap<String, String> {
        self.running_core.get_or_init(|| crate::perl::CoreList::load(self.perl()).satisfying())
    }

    /// The module names whose files keep a vendor directory on a project's @INC
    /// (`Perl::hidden_inc`): core's by the floor and by this perl, which a pin can be left to
    pub(super) fn core_names(&self) -> Vec<&String> {
        let mut names: Vec<&String> = self.core().keys().chain(self.running_core().keys()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// The main CLI: the snapshot's dists this perl's core is used in place of, each package
    /// with core's version. Every package the dist provides is in this perl's core at its
    /// pinned version or newer, and its file is on the project's @INC (perl's core lib, or a
    /// vendor directory the project keeps): a minimal OS perl can lack a module its
    /// Module::CoreList names. A build from git has no version to compare. Whether core's
    /// versions meet the requirements is the walk's to check (`Resolver::subst`).
    pub(super) fn core_substitutes(&self, snap: &Snapshot) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut out = BTreeMap::new();
        let run = self.running_core();
        let v = |s: Option<&str>| Version::parse(s.filter(|s| !s.is_empty()).unwrap_or("0")).unwrap_or_else(Version::zero);
        let perl = self.perl();
        let mut dirs: Option<Vec<String>> = None;
        for d in snap.dists.iter().filter(|d| d.git.is_none() && !d.provides.is_empty()) {
            let newer = d.provides.iter().all(|(pkg, pv)| run.get(pkg).is_some_and(|c| v(Some(c)) >= v(pv.as_deref())));
            if !newer {
                continue;
            }
            let dirs = dirs.get_or_insert_with(|| {
                let hide = perl.hidden_inc(self.core_names());
                perl.inc.iter().filter(|d| !d.is_empty() && !hide.contains(d)).cloned().collect()
            });
            let loads = |pkg: &str| {
                let rel = crate::module_name::to_file(pkg);
                dirs.iter().any(|d| Path::new(d).join(&rel).is_file())
            };
            if d.provides.keys().all(|pkg| loads(pkg)) {
                out.insert(d.name.clone(), d.provides.keys().map(|pkg| (pkg.clone(), run[pkg].clone())).collect());
            }
        }
        out
    }

    /// `subst` without the dists caravan update re-picks (`repick`)
    pub(super) fn repickable(&self, mut subst: BTreeMap<String, BTreeMap<String, String>>, snap: &Snapshot) -> BTreeMap<String, BTreeMap<String, String>> {
        match self.repick.borrow().as_deref() {
            None => subst,
            Some(names) => {
                for m in names {
                    if let Some(d) = snap.find_module(m) {
                        subst.remove(&d.name);
                    }
                }
                subst
            }
        }
    }

    /// A dist left to core: its module (the one named after it, else its first) and core's
    /// version of it
    pub(super) fn core_in_place(&self, d: &SnapshotDist) -> (String, String) {
        let main = crate::module_name::from_dist(&crate::context::dist_name(&d.name));
        let module = if d.provides.contains_key(&main) { main } else { d.provides.keys().next().cloned().unwrap_or_default() };
        let core_v = self.running_core().get(&module).cloned().unwrap_or_default();
        (module, core_v)
    }

    /// The walk again over `snap` as it's written, when a dist the install's walk built is
    /// one this perl's core is used in place of (a pin this run added): the graph for @INC
    /// and local/, which leaves those to core. None when there's none.
    pub(super) fn core_regraph(&self, graph: &ResolvedGraph, snap: &Snapshot, mut root: Requirements) -> Result<Option<ResolvedGraph>> {
        // the update's picks are made: what goes on @INC leaves them to core like any pin
        *self.repick.borrow_mut() = None;
        self.repin.borrow_mut().clear();
        let subst = self.core_substitutes(snap);
        let repo = self.repo();
        if !graph.paths().iter().filter_map(|p| repo.by_path(p)).any(|a| subst.contains_key(&a.distname())) {
            return Ok(None);
        }
        let resolver = self.resolver(&repo, Some(snap));
        let mut missing = false;
        resolver.resolve(&mut root, &mut |_, _| {}, &mut |_, _, _| missing = true)?;
        if missing {
            return Ok(None);
        }
        *self.on_core.borrow_mut() = resolver.on_core.take();
        let rec = resolver.graph.into_inner();
        Ok(Some(ResolvedGraph { repo: repo.clone(), rec }))
    }
}
