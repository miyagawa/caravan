//! The old snapshot's pins an install keeps: other platforms', other perls', and test-only ones.

use super::*;

/// An OS name (`$^O`), and the (module, requirement) pairs the cpanfile has there
pub(super) type OsRequirements = (String, Vec<(String, String)>);

/// Adds to `snap` the `candidates` that `wants` reach, then what those require in turn, by the
/// old snapshot's recorded edges: this run's graph has no node for them. Returns the kept
/// pathnames.
fn keep_reached(mut candidates: Vec<&SnapshotDist>, mut wants: Vec<(String, String)>, snap: &mut Snapshot) -> Vec<String> {
    let mut kept = vec![];
    loop {
        let before = candidates.len();
        candidates.retain(|d| {
            let wanted = wants.iter().any(|(m, r)| d.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)) && snap.find_module(m).is_none());
            if wanted {
                wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
                snap.add((*d).clone());
                kept.push(d.pathname.clone());
            }
            !wanted
        });
        if candidates.len() == before {
            break;
        }
    }
    kept
}

/// The old snapshot's dists that `snap` has no release of, by distribution name
fn old_candidates<'a>(old: &'a Snapshot, snap: &Snapshot) -> Vec<&'a SnapshotDist> {
    let have: HashSet<String> = snap.dists.iter().map(|n| crate::dist::name_of(&n.name)).collect();
    old.dists.iter().filter(|d| !have.contains(&crate::dist::name_of(&d.name))).collect()
}

pub(super) fn check_kept_one_release_each(snap: &Snapshot) -> Result<()> {
    let mut by_name: HashMap<String, &str> = HashMap::new();
    for d in &snap.dists {
        if let Some(other) = by_name.insert(crate::dist::name_of(&d.name), &d.name) {
            bail!("cpanfile.snapshot isn't written: it would pin two releases of {}, {other} and {}. This is a bug in caravan\n", crate::dist::name_of(&d.name), d.name);
        }
    }
    Ok(())
}

impl App {
    /// The snapshot is for the perls that need the pins left to this perl's core too.
    pub(super) fn keep_core_pins(&self, snap: &mut Snapshot) -> Vec<String> {
        let on_core = self.state.on_core.borrow();
        if on_core.is_empty() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let mut kept = vec![];
        let mut wants = vec![];
        let left: Vec<&SnapshotDist> = old.dists.iter().filter(|d| on_core.contains(&d.name) && !snap.dists.iter().any(|n| n.name == d.name)).collect();
        for d in left {
            wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
            snap.add(d.clone());
            kept.push(d.pathname.clone());
        }
        let candidates = old_candidates(&old, snap);
        kept.extend(keep_reached(candidates, wants, snap));
        kept
    }

    /// Keeps what another OS or perl needs: a dist's prereqs can depend on them (dynamic_config:
    /// File::HomeDir needs Mac::SystemDirectory on macOS only), and writing only what this machine
    /// resolved would drop them.
    /// At the same release, a dist keeps the union of both machines' requirements, so the edges
    /// outlast the next run. At another, it keeps the old release's requirements on modules the new
    /// build doesn't require (IO-Socket-SSL-2.100 keeps 2.099's on Mozilla::CA), never one on perl.
    /// An edge this machine has too keeps nothing: this run resolved it.
    pub(super) fn keep_other_platform_pins(&self, snap: &mut Snapshot) -> Vec<String> {
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let mut wants: Vec<(String, String)> = vec![];
        if !self.state.prune.get() {
            // what this machine's builds require, before the union below
            let here: HashMap<String, BTreeMap<String, String>> = snap.dists.iter().map(|n| (n.name.clone(), n.requirements.clone())).collect();
            // a module this machine requires and doesn't pin is left to core: a carried edge doesn't
            // bring its pin back
            let test_asked = self.state.test_asked.borrow();
            let required: HashSet<&String> = here.values().flat_map(|r| r.keys()).chain(test_asked.keys()).collect();
            let cpanfile: std::cell::OnceCell<HashSet<String>> = std::cell::OnceCell::new();
            let on_core = |m: &String| {
                snap.find_module(m).is_none()
                    && (required.contains(m)
                        || cpanfile
                            .get_or_init(|| {
                                let osname = self.perl().cfg("osname");
                                self.current_by_os().iter().filter(|(o, _)| o == osname).flat_map(|(_, r)| r).map(|(m, _)| m.clone()).collect()
                            })
                            .contains(m))
            };
            let fits = |m: &String, r: &str| snap.find_module(m).is_none_or(|p| p.provides.get(m).is_some_and(|v| crate::engine::satisfy_version(v.as_deref().unwrap_or("0"), r)));
            let old_by_name: HashMap<String, &SnapshotDist> = old.dists.iter().map(|d| (crate::dist::name_of(&d.name), d)).collect();
            let mut carried: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
            for n in snap.dists.iter() {
                let Some(d) = old_by_name.get(&crate::dist::name_of(&n.name)).filter(|d| d.name != n.name) else { continue };
                let edges: Vec<(String, String)> = d.requirements.iter().filter(|(m, r)| *m != "perl" && !n.requirements.contains_key(*m) && fits(m, r) && !on_core(m)).map(|(m, r)| (m.clone(), r.clone())).collect();
                if !edges.is_empty() {
                    carried.insert(n.name.clone(), edges);
                }
            }
            for n in snap.dists.iter_mut() {
                if let Some(edges) = carried.remove(&n.name) {
                    wants.extend(edges.iter().cloned());
                    n.requirements.extend(edges);
                } else if let Some(d) = old.dists.iter().find(|d| d.name == n.name) {
                    for (m, r) in &d.requirements {
                        let merged = match n.requirements.get(m) {
                            Some(cur) => crate::requirements::merge_strings(cur, r),
                            None => r.clone(),
                        };
                        n.requirements.insert(m.clone(), merged);
                    }
                }
            }
            wants.extend(old.dists.iter().filter_map(|d| Some((d, here.get(&d.name)?))).flat_map(|(d, own)| d.requirements.iter().filter(|(m, r)| own.get(*m) != Some(*r)).map(|(m, r)| (m.clone(), r.clone()))));
        }
        let candidates = old_candidates(&old, snap);
        if candidates.is_empty() {
            return vec![];
        }
        wants.extend(self.other_os_requirements());
        keep_reached(candidates, wants, snap)
    }

    /// Not what the cpanfile requires here as well: this machine resolved those.
    fn other_os_requirements(&self) -> Vec<(String, String)> {
        let here = self.perl().cfg("osname");
        let evals = self.current_by_os();
        let own: HashSet<&(String, String)> = evals.iter().filter(|(o, _)| o == here).flat_map(|(_, r)| r).collect();
        evals.iter().filter(|(o, _)| o != here).flat_map(|(_, r)| r).filter(|w| !own.contains(w)).cloned().collect()
    }

    fn current_by_os(&self) -> &[OsRequirements] {
        self.state.by_os.get_or_init(|| self.requirements_by_os(&self.cpanfile_path()))
    }

    /// This OS first. One perl evaluates them all; an OS whose evaluation fails is left out.
    pub(super) fn requirements_by_os(&self, path: &Path) -> Vec<OsRequirements> {
        let perl = self.perl();
        let here = perl.cfg("osname");
        let os: Vec<&str> = std::iter::once(here).chain(["darwin", "linux", "MSWin32"].into_iter().filter(|o| *o != here)).collect();
        let Ok(evals) = CpanFile::load_for_os(path, &perl.path, &os) else { return vec![] };
        let requires = |cf: &CpanFile| -> Vec<(String, String)> {
            let feats: Vec<String> = cf.features.iter().map(|f| f.name.clone()).collect();
            // a conflict here is this OS's too, and reported where it's resolved
            let Ok(prereqs) = cf.prereqs_with(&feats) else { return vec![] };
            ["runtime", "test", "develop"].into_iter().filter_map(|phase| prereqs.get(phase, "requires")).flat_map(|m| m.iter().map(|(m, r)| (m.clone(), r.clone()))).collect()
        };
        evals.iter().map(|(o, cf)| (o.clone(), requires(cf))).collect()
    }

    /// A dist's test requirements can depend on the OS, and no entry records a test edge, so nothing
    /// else keeps another OS's test-only entries. They can't be told apart from ones nothing needs
    /// any more, so every orphan of the old snapshot stays until `caravan prune`.
    /// A requirement `caravan add` or `caravan remove` just took out still counts as reaching what it
    /// reached, so the dists it leaves behind go; after a cpanfile edited by hand they stay.
    pub(super) fn keep_test_orphans(&self, snap: &mut Snapshot) -> Vec<String> {
        if !self.ctx.lock_test_deps() || self.state.prune.get() {
            return vec![];
        }
        let Some(old) = self.snapshot().ok().flatten() else { return vec![] };
        let candidates = old_candidates(&old, snap);
        if candidates.is_empty() {
            return vec![];
        }
        let mut todo: Vec<String> = self.current_by_os().iter().flat_map(|(_, r)| r).map(|(m, _)| m.clone()).collect();
        todo.extend(self.state.cpanfile_before.borrow().iter().cloned());
        let mut reached: HashSet<&str> = HashSet::new();
        while let Some(m) = todo.pop() {
            if let Some(d) = old.find_module(&m)
                && reached.insert(d.name.as_str())
            {
                todo.extend(d.requirements.keys().cloned());
            }
        }
        let mut kept = vec![];
        let mut wants = vec![];
        let mut rest = vec![];
        for d in candidates {
            if reached.contains(d.name.as_str()) || d.provides.keys().any(|p| snap.find_module(p).is_some()) {
                rest.push(d);
                continue;
            }
            wants.extend(d.requirements.iter().map(|(m, r)| (m.clone(), r.clone())));
            snap.add(d.clone());
            kept.push(d.pathname.clone());
        }
        kept.extend(keep_reached(rest, wants, snap));
        kept
    }
}
