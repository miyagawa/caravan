//! What a project leaves to the perl's core modules.

use super::*;

impl App {
    /// Read as CPAN::Meta and the perl selection (perls::for_cpanfile) read it: 5.036 or v5.36.0;
    /// 5.36 is 5.360.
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

    /// Core modules and their versions ("" for undef) the snapshot can leave out. Not a deprecated
    /// one: it leaves core in a later perl, so the snapshot pins it.
    pub(super) fn core(&self) -> &HashMap<String, String> {
        self.state.core.get_or_init(|| self.core_floor().unwrap_or_else(|| crate::perl::CoreList::load(self.perl())).satisfying())
    }

    pub(super) fn running_core(&self) -> &HashMap<String, String> {
        self.state.running_core.get_or_init(|| crate::perl::CoreList::load(self.perl()).satisfying())
    }

    /// The module names whose files keep a vendor directory on a project's @INC (`Perl::hidden_inc`)
    pub(super) fn core_names(&self) -> Vec<&String> {
        let mut names: Vec<&String> = self.core().keys().chain(self.running_core().keys()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// The snapshot's dists this perl's core is used in place of, each package with core's version.
    /// Its files must be on @INC too: a minimal OS perl can lack a module its Module::CoreList names.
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
        for m in self.state.update.repick.borrow().iter() {
            if let Some(d) = snap.find_module(m) {
                subst.remove(&d.name);
            }
        }
        subst
    }

    pub(super) fn core_in_place(&self, d: &SnapshotDist) -> (String, String) {
        let main = crate::module_name::from_dist(&crate::dist::name_of(&d.name));
        let module = if d.provides.contains_key(&main) { main } else { d.provides.keys().next().cloned().unwrap_or_default() };
        let core_v = self.running_core().get(&module).cloned().unwrap_or_default();
        (module, core_v)
    }

    /// The walk again over `snap`, leaving to core the pins this run added. None when there's none.
    pub(super) fn core_regraph(&self, graph: &ResolvedGraph, snap: &Snapshot, mut root: Requirements) -> Result<Option<ResolvedGraph>> {
        self.state.update.repick.borrow_mut().clear();
        self.state.update.repin.borrow_mut().clear();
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
        *self.state.on_core.borrow_mut() = resolver.on_core.take();
        let rec = resolver.graph.into_inner();
        Ok(Some(ResolvedGraph { repo: repo.clone(), rec }))
    }
}
