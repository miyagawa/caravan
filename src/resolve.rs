//! The resolver: which build satisfies each requirement of a project, and the graph that
//! comes out of it (docs/RESOLVER.md).

use crate::cache_dir;
use crate::carmel::{native, strip_illegal};
use crate::http::Http;
use crate::perl::Perl;
use crate::requirements::{Requirement, Requirements};
use crate::snapshot::{Snapshot, SnapshotDist};
use crate::store::{Artifact, Repository};
use crate::version::Version;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::OnceLock;

/// What's asked of each module across the whole tree, and what each was picked as: the
/// merge the engine resolves against when one version of a module serves every requirer
/// (installs into the artifact repository, as Carmel and cpm do; cpanm resolves each
/// requirement where it's met and keeps none of this). A requirement that rules out a pick
/// makes it `stale`, and the module is picked again (PER-117). Not SAT: there's no search
/// over alternatives, and requirements that can't all hold are an error with who asked.
#[derive(Default)]
pub(crate) struct Worklist {
    /// module -> every requirement on it seen so far, merged
    wanted: HashMap<String, Requirement>,
    /// module -> the version its pick provides
    chosen: HashMap<String, String>,
}

impl Worklist {
    /// Merge `version` into what's wanted of `module`; true if that narrowed it. A
    /// conflicting requirement isn't merged: the walk reports it, with its source.
    pub(crate) fn want(&mut self, module: &str, version: Option<&str>) -> bool {
        let Some(r) = version.and_then(|v| Requirement::parse(v).ok()) else {
            self.wanted.entry(module.to_string()).or_default();
            return false;
        };
        let cur = self.wanted.entry(module.to_string()).or_default();
        let before = cur.as_string();
        let mut next = cur.clone();
        if next.try_merge(&r).is_err() {
            return false;
        }
        *cur = next;
        cur.as_string() != before
    }

    /// Everything asked of `module` so far, as one requirement; None when nothing narrows it
    pub(crate) fn merged(&self, module: &str) -> Option<String> {
        self.wanted.get(module).map(Requirement::as_string).filter(|m| !m.is_empty() && m != "0")
    }

    /// `module` was picked at `version`
    pub(crate) fn choose(&mut self, module: &str, version: String) {
        self.chosen.insert(module.to_string(), version);
    }

    /// The pick for `module` no longer satisfies what's wanted of it
    pub(crate) fn stale(&self, module: &str) -> bool {
        self.chosen.get(module).is_some_and(|v| self.wanted.get(module).is_some_and(|w| !w.accepts_str(v)))
    }

    /// Forget `module`'s pick: it's picked again
    pub(crate) fn requeue(&mut self, module: &str) {
        self.chosen.remove(module);
    }
}

/// A requirement as a person reads it: `>= 0.07`, `< 5`, `any version`
pub(crate) fn show_req(r: &str) -> String {
    match r.trim() {
        "" | "0" => "any version".into(),
        r if r.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => format!(">= {r}"),
        r => r.to_string(),
    }
}

/// bead's own commands: which requirements on `module` can't all hold, and who asked
pub(crate) fn conflict_message(module: &str, lines: &[(String, String)]) -> String {
    let lines: Vec<&(String, String)> = lines.iter().filter(|(r, _)| !matches!(r.trim(), "" | "0")).collect();
    let w = lines.iter().map(|(r, _)| show_req(r).len()).max().unwrap_or(0);
    let mut out = format!("error: no version of {module} satisfies every requirement on it:\n");
    for (r, who) in lines {
        let who = match who.as_str() {
            "cpanfile" => "the cpanfile".to_string(),
            // a constraint says why itself (Constraint::why)
            w if w.starts_with("the ") || w.starts_with("--") => w.to_string(),
            w => format!("required by {w}"),
        };
        out.push_str(&format!("  {:<w$}  {who}\n", show_req(r)));
    }
    out
}

/// The pick for `module` (`dist`, at `version`) doesn't satisfy every requirement on it, and
/// walking again picks it again (`pinned`: the cpanfile's `dist`, `url` or `git` for it). One
/// release of a dist goes on @INC, so the requirers can't each have their own.
pub(crate) fn not_satisfied_message(module: &str, dist: &str, version: &str, lines: &[(String, String)], pinned: bool) -> String {
    let mut uniq: Vec<(String, String)> = vec![];
    for l in lines {
        if !uniq.contains(l) {
            uniq.push(l.clone());
        }
    }
    let why = if pinned { format!("the cpanfile pins it to {dist}") } else { format!("{dist} is the only release that can be used for it") };
    format!("{}  but {why}, which has {module} {version}\n", conflict_message(module, &uniq))
}

/// `Foo-Bar-1.0` -> (`Foo-Bar`, `1.0`); a name with no version -> (name, None)
pub(crate) fn split_distvname(d: &str) -> (String, Option<String>) {
    match d.rsplit_once('-') {
        Some((n, v)) if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => (n.to_string(), Some(v.to_string())),
        _ => (d.to_string(), None),
    }
}

/// Before a snapshot is written: one release of each dist, and each satisfies what the others
/// require of the packages it provides. Two releases of a dist would both go on @INC, and
/// the one first there would win whatever the requirements say; the resolver's fixpoint
/// (`Resolver::resolve`) should never leave that, so it's an error rather than a snapshot.
/// A stale copy of a package inside a dist counts only when nothing else meets the
/// requirement: another artifact's copy, or `core`'s (module -> version).
pub(crate) fn check_one_release_each(artifacts: &[&Artifact], core: &HashMap<String, String>) -> Result<()> {
    let mut by_name: HashMap<String, &Artifact> = HashMap::new();
    for a in artifacts {
        let (name, _) = split_distvname(&a.distname());
        if let Some(b) = by_name.insert(name.clone(), a)
            && b.path != a.path
        {
            bail!("cpanfile.snapshot isn't written: the resolver picked two releases of {name}, {} and {}. This is a bug in bead.\n", b.distname(), a.distname());
        }
    }
    let mut merged = Requirements::default();
    let mut why: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for a in artifacts {
        for (m, r) in &a.requirements().map {
            let lines = why.entry(m.clone()).or_default();
            lines.push((r.clone(), a.distname()));
            if merged.try_add(m, r).is_err() {
                bail!("{}", conflict_message(m, lines));
            }
        }
    }
    for a in artifacts {
        for (pkg, v) in a.provides() {
            let v = v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0");
            let fits = |v: &str| merged.accepts_module(pkg, if v.is_empty() { "0" } else { v });
            let elsewhere = || {
                core.get(pkg).is_some_and(|c| fits(c))
                    || artifacts.iter().any(|b| b.path != a.path && b.provides().get(pkg).is_some_and(|bv| fits(bv.as_deref().unwrap_or(""))))
            };
            if !merged.accepts_module(pkg, v) && !elsewhere() {
                let lines = conflict_message(pkg, why.get(pkg).map(Vec::as_slice).unwrap_or_default());
                let lines = lines.split_once('\n').map_or("", |(_, l)| l);
                bail!("cpanfile.snapshot isn't written: {} has {pkg} {v}, which doesn't satisfy every requirement on it:\n{lines}This is a bug in bead.\n", a.distname());
            }
        }
    }
    Ok(())
}


/// Where the cpanfile says a module comes from
#[derive(Debug, Clone)]
pub(crate) enum Pin {
    /// `dist => 'AUTHOR/Foo-1.0.tar.gz'`: the build's Dist-Version, and its full PAUSE path
    /// when the pin names the author (another author's Foo-1.0 isn't it)
    Dist(String, Option<String>),
    /// `url => ...`: what the build was made from (a URL, or an absolute path)
    Url(String),
    /// `git => URL, ref => REF`
    Git(String, Option<String>),
}

impl Pin {
    pub(crate) fn dist(path: &str) -> Pin {
        let path = crate::dist::expand_pause_path(path);
        let info = crate::dist::DistnameInfo::new(&path);
        Pin::Dist(info.distvname, (!info.cpanid.is_empty()).then_some(path))
    }

    /// Built from a git repo, a local path or a URL outside CPAN's authors/id, as a cpanfile
    /// `git` or `url` asked: not CPAN's release of that version
    pub(crate) fn from_elsewhere(a: &Artifact) -> bool {
        a.pathname().is_empty() && (a.git().is_some() || a.has_source() || a.target().is_some_and(|t| t.contains('/')))
    }

    pub(crate) fn matches(&self, a: &Artifact) -> bool {
        match self {
            Pin::Dist(d, path) => &a.distname() == d && path.as_ref().is_none_or(|p| same_pause_path(a.pathname(), p)),
            // a directory's build only while the directory is as it was built (PER-150)
            // a url under a mirror's authors/id/ names a PAUSE release: its build from any
            // mirror is the same archive (the snapshot's sha256 lock still checks the bytes)
            Pin::Url(u) => (a.built_from(u) || u.split_once("authors/id/").is_some_and(|(_, path)| !a.pathname().is_empty() && same_pause_path(a.pathname(), path))) && a.source_unchanged(),
            Pin::Git(g, r) => a.git() == Some((g.as_str(), r.as_deref())),
        }
    }
}

pub(crate) struct Resolver<'a> {
    pub(crate) repo: &'a Repository,
    pub(crate) snapshot: Option<&'a Snapshot>,
    pub(crate) core: &'a HashMap<String, String>,
    /// when set, a requirement not in the snapshot is satisfied only by an artifact at the
    /// index's version (CPAN's, or the project mirror's), unless the requirement rules it out
    /// loads that index, only when an unpinned requirement needs it
    pub(crate) latest: Option<Box<dyn Fn() -> Option<std::sync::Arc<crate::index::PackagesIndex>> + 'a>>,
    pub(crate) latest_index: OnceLock<Option<std::sync::Arc<crate::index::PackagesIndex>>>,
    /// module -> where the cpanfile says it comes from (`dist`, `url`, `git`)
    pub(crate) pins: HashMap<String, Pin>,
    /// module -> the cpanfile's build options for it (configure_args, env): a dist
    /// providing it is used only as a build made with those, and a build made with options
    /// only where they're asked for (PER-73)
    pub(crate) build_opts: Vec<(String, crate::cpanfile::ModuleOptions)>,
    /// the perl the builds are for: what distroprefs match on
    pub(crate) perl: &'a Perl,
    /// the project's distroprefs, as its builds were made with (Engine::pref)
    pub(crate) prefs: &'static crate::distroprefs::Prefs,
    /// module -> each requirement merged into it and who asked (a dist, or the cpanfile),
    /// to explain a conflict
    pub(crate) why: std::cell::RefCell<HashMap<String, Vec<(String, String)>>>,
    /// install --frozen: every module comes from the snapshot, never from whatever else is
    /// in the artifact repository (a new requirement already built for another project got in)
    pub(crate) frozen: bool,
    /// the artifacts the engine built or reused so far in this run: its pick for a module is
    /// the answer, before any other source is asked (it looked at the mirrors, the release
    /// dates and the perl each release needs)
    pub(crate) picked: Option<&'a HashSet<PathBuf>>,
    /// modules whose release the engine picks, whatever the artifact repository has: one
    /// narrowed to keep out a release that needs a newer perl (PER-35), so the newest that
    /// fits is looked for on CPAN
    pub(crate) deferred: HashSet<String>,
    /// module -> the snapshot's dist for it, where the walk found that dist isn't built:
    /// the release the engine is told to build
    pub(crate) unbuilt_pins: std::cell::RefCell<HashMap<String, crate::index::Found>>,
    /// requirements that narrow a module without asking for it (PER-35)
    pub(crate) constraints: Vec<Constraint>,
    /// the cpanfile's `requires 'perl'`, when an artifact that needs a newer perl isn't taken
    /// for a module nothing pins (PER-35): the newest release that fits is, by MetaCPAN
    pub(crate) perl_ceiling: Option<Version>,
    /// what the walk chose (PER-83): the commands that show the project read it
    pub(crate) graph: std::cell::RefCell<GraphRec>,
    /// who asks for a cpanfile requirement, where it isn't the cpanfile: `bead run --with`'s
    /// extras, in the cpanfile of the environment it adds to a project
    pub(crate) root_why: HashMap<String, String>,
}

/// A requirement on a module that nothing asked for, which narrows it wherever it's asked
/// for: `< 3.24` when HTML-Tagset-3.24 needs a newer perl than the cpanfile's
/// `requires 'perl'` allows (PER-35). The resolver and the engine both merge it in.
#[derive(Clone, Debug)]
pub(crate) struct Constraint {
    pub(crate) module: String,
    pub(crate) req: String,
    /// why, as a conflict or a missing module explains it
    pub(crate) why: String,
}

/// The releases among `artifacts` that need a newer perl than `min`, and the perl each needs
pub(crate) fn too_new_for_perl<'b>(artifacts: &[&'b Artifact], min: &Version) -> Vec<(&'b Artifact, String)> {
    artifacts.iter().filter_map(|a| Some((*a, artifact_perl_too_new(a, min)?))).collect()
}

/// The perl `a` needs, when it's newer than `min`
pub(crate) fn artifact_perl_too_new(a: &Artifact, min: &Version) -> Option<String> {
    let want = a.requirements().get("perl")?.to_string();
    let need = Requirement::parse(&want).ok()?.minimum?;
    (&need > min).then_some(want)
}


/// One requirement and the artifact (a node of the graph) that satisfied it
pub(crate) struct Edge {
    pub(crate) module: String,
    /// as its requirer declared it ("0" or "" for any version)
    pub(crate) req: String,
    /// the requirer's phases that ask for it (`store::phase` bits); 0 for the cpanfile's
    pub(crate) phases: u8,
    /// None: left to core (the perl's own copy satisfies it)
    pub(crate) to: Option<usize>,
}

/// One requirement and the build it resolved to, as the engine reports what it installed
/// for a dist (`Edge`, before the builds are numbered)
#[derive(Clone, Debug)]
pub struct Resolved {
    pub module: String,
    pub req: String,
    pub phases: u8,
    /// None: satisfied without a build (core, or installed already)
    pub to: Option<PathBuf>,
}

/// The resolved graph: artifacts in the order the walk first reached them, at that depth,
/// and for each, what its requirements resolved to, with the phases that ask for each. The
/// project's resolver records its walk in one; the engine's run makes one (`from_builds`).
/// What's installed where is a closure of it.
#[derive(Default)]
pub(crate) struct GraphRec {
    pub(crate) nodes: Vec<(PathBuf, usize)>,
    pub(crate) index: HashMap<PathBuf, usize>,
    pub(crate) edges: Vec<Vec<Edge>>,
    /// the cpanfile's requirements, or the targets
    pub(crate) roots: Vec<Edge>,
}

impl GraphRec {
    /// The graph of an engine run: `builds` in the order they finished, and what each one's
    /// dependencies resolved to
    pub(crate) fn from_builds(builds: &[PathBuf], resolved: &HashMap<PathBuf, Vec<Resolved>>, roots: impl Iterator<Item = Resolved>) -> GraphRec {
        let mut g = GraphRec::default();
        for p in builds {
            if !g.index.contains_key(p) {
                g.index.insert(p.clone(), g.nodes.len());
                g.nodes.push((p.clone(), 0));
            }
        }
        let edge = |g: &GraphRec, r: &Resolved| Edge { module: r.module.clone(), req: r.req.clone(), phases: r.phases, to: r.to.as_ref().and_then(|p| g.index.get(p).copied()) };
        g.edges = g.nodes.iter().map(|(p, _)| resolved.get(p).map(|v| v.iter().map(|r| edge(&g, r)).collect()).unwrap_or_default()).collect();
        g.roots = roots.map(|r| edge(&g, &r)).collect();
        g
    }

    /// The runtime closure of the roots that `wanted` keeps: the nodes reached from them
    /// through runtime edges only, in walk order. An edge left without a build (core, or
    /// installed already) still reaches the graph's build of the module when `provider`
    /// knows one (another dist needed a newer release than core's).
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool, mut provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        let mut target = |e: &Edge| e.to.or_else(|| provider(&e.module));
        let mut seen = vec![false; self.nodes.len()];
        let mut todo: Vec<usize> = self.roots.iter().filter(|e| wanted(&e.module)).filter_map(&mut target).collect();
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            todo.extend(self.edges[i].iter().filter(|e| e.phases & crate::store::phase::RUNTIME != 0).filter_map(&mut target));
        }
        (0..self.nodes.len()).filter(|&i| seen[i]).collect()
    }

    /// `nodes` in dependency order: each after those of `nodes` it needs at run time, for
    /// installs that run one after another (`make install`); a cycle is cut where it closes
    pub(crate) fn runtime_order(&self, nodes: &[usize], mut provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        let pos: HashMap<usize, usize> = nodes.iter().enumerate().map(|(k, &i)| (i, k)).collect();
        let deps: Vec<Vec<usize>> = nodes
            .iter()
            .map(|&i| self.edges[i].iter().filter(|e| e.phases & crate::store::phase::RUNTIME != 0).filter_map(|e| e.to.or_else(|| provider(&e.module))).filter_map(|d| pos.get(&d).copied()).collect())
            .collect();
        // depth-first, each node after its dependencies
        let mut state = vec![0u8; nodes.len()];
        let mut out = Vec::with_capacity(nodes.len());
        for start in 0..nodes.len() {
            let mut stack = vec![(start, 0usize)];
            while let Some((k, next)) = stack.pop() {
                if next == 0 {
                    if state[k] != 0 {
                        continue;
                    }
                    state[k] = 1;
                }
                match deps[k].get(next) {
                    Some(&d) => {
                        stack.push((k, next + 1));
                        if state[d] == 0 {
                            stack.push((d, 0));
                        }
                    }
                    None => {
                        state[k] = 2;
                        out.push(nodes[k]);
                    }
                }
            }
        }
        out
    }
}

/// The resolved project: what tree, show, list and the rest print (PER-83)
pub(crate) struct ResolvedGraph {
    pub(crate) repo: std::rc::Rc<Repository>,
    pub(crate) rec: GraphRec,
}

impl ResolvedGraph {
    pub(crate) fn artifact(&self, i: usize) -> &Artifact {
        self.repo.by_path(&self.rec.nodes[i].0).expect("the resolver found it in the artifact repository")
    }

    /// (artifact, depth) in the order the walk reached them
    pub(crate) fn artifacts(&self) -> impl Iterator<Item = (&Artifact, usize)> {
        (0..self.rec.nodes.len()).map(|i| (self.artifact(i), self.rec.nodes[i].1))
    }

    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.rec.nodes.iter().map(|(p, _)| p.clone()).collect()
    }

    /// module -> the build the requirements on it resolved to, and the version of the module
    /// it provides: what the engine reuses for the module instead of looking it up again
    pub(crate) fn picks(&self) -> HashMap<String, (PathBuf, String)> {
        let rec = &self.rec;
        let mut picks = HashMap::new();
        for e in rec.roots.iter().chain(rec.edges.iter().flatten()) {
            if let Some(i) = e.to {
                picks.entry(e.module.clone()).or_insert_with(|| (rec.nodes[i].0.clone(), self.artifact(i).version_str_for(&e.module)));
            }
        }
        picks
    }

    /// `bead tree`'s lines from `starts` down: (node, depth, the phases of the requirement
    /// that reached it, 0 for a start). Each dist shows once, under the first that needs it,
    /// and a start isn't repeated under another: with the cpanfile's requirements as the
    /// starts, each of them is at the top.
    pub(crate) fn tree_lines(&self, starts: &[usize]) -> Vec<(usize, usize, u8)> {
        let mut seen: HashSet<usize> = starts.iter().copied().collect();
        let mut out = vec![];
        for &s in starts {
            // depth-first, children in the order they were required
            let mut stack = vec![(s, 0usize, 0u8)];
            while let Some((i, depth, phases)) = stack.pop() {
                out.push((i, depth, phases));
                let mut kids = vec![];
                for e in &self.rec.edges[i] {
                    if let Some(to) = e.to
                        && seen.insert(to)
                    {
                        kids.push((to, depth + 1, e.phases));
                    }
                }
                stack.extend(kids.into_iter().rev());
            }
        }
        out
    }

    /// The nodes the cpanfile's requirements resolved to, once each, in their order
    pub(crate) fn root_nodes(&self) -> Vec<usize> {
        let mut seen = HashSet::new();
        self.rec.roots.iter().filter_map(|e| e.to).filter(|i| seen.insert(*i)).collect()
    }

    /// the first artifact the walk reached that provides `module`
    pub(crate) fn find(&self, module: &str) -> Option<usize> {
        (0..self.rec.nodes.len()).find(|&i| self.artifact(i).provides_pkg(module))
    }

    /// The runtime closure of the cpanfile's requirements that `wanted` keeps: the nodes
    /// reached from them through runtime edges only, in walk order. What goes on @INC and
    /// into local/; configure/build-only dependencies (and test modules some dists declare as
    /// build requires) stay in the artifact repository and the snapshot.
    ///
    /// A requirement the walk left to core still reaches the project's build of the module
    /// when there is one (another dist needed a newer release than core's), as the closure
    /// over META did before it read the graph.
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        let mut by_pkg: Option<HashMap<&str, usize>> = None;
        let provider = |module: &str| {
            let m = by_pkg.get_or_insert_with(|| {
                let mut m = HashMap::new();
                for i in 0..rec.nodes.len() {
                    for p in self.artifact(i).provides().keys() {
                        m.entry(p.as_str()).or_insert(i);
                    }
                }
                m
            });
            m.get(module).copied()
        };
        rec.runtime_closure(wanted, provider).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }
}

/// Where the project resolver looks for a module's build, in `ORDER`; the first source that
/// applies decides, with a build or with none: the module is missing, and the engine picks a
/// release from its own sources, the tail of this list (`engine::Lookup`: the snapshot's
/// pins, the project mirror, MetaDB, MetaCPAN, 02packages), and builds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ArtifactSource {
    /// what the engine picked for the module earlier in this run
    Picked,
    /// the snapshot pins the module: that dist's build
    Snapshot,
    /// the cpanfile's `dist`, `url` or `git` for it (or for a dist that provides it)
    CpanfilePin,
    /// the engine picks: under a cooldown, by release date; a module in `Resolver::deferred`
    Deferred,
    /// the artifact repository: the newest build that fits, at the index's latest version
    /// when there's a "latest" floor (Carmel #65), and not one too new for the perl ceiling
    Artifacts,
}

impl ArtifactSource {
    pub(crate) const ORDER: [ArtifactSource; 5] = [ArtifactSource::Picked, ArtifactSource::Snapshot, ArtifactSource::CpanfilePin, ArtifactSource::Deferred, ArtifactSource::Artifacts];
}

/// One lookup of the walk: the module, its merged requirement, the snapshot's dist for it
/// (when that dist fits), the cpanfile's pin, and every requirement merged so far
pub(crate) struct Query<'q, 'a> {
    pub(crate) module: &'q str,
    pub(crate) want: &'q str,
    pub(crate) dist: Option<&'a SnapshotDist>,
    pub(crate) pin: Option<&'q Pin>,
    pub(crate) root: &'q Requirements,
}

pub(crate) type FoundCb<'b> = dyn FnMut(&Artifact, usize) + 'b;
pub(crate) type MissingCb<'b> = dyn FnMut(&str, &str, usize) + 'b;
/// module -> the merged requirement an earlier walk ended with, and who asked for it
pub(crate) type Seeds = BTreeMap<String, (String, Vec<(String, String)>)>;

impl<'a> Resolver<'a> {
    /// Walk the cpanfile's requirements to a fixpoint. The walk is greedy: a module is
    /// picked against the requirements merged so far, so a dist reached later can tighten
    /// the requirement on a module already picked (Module::Implementation's Try::Tiny 0 took
    /// the snapshot's 0.06, then Test::Fatal asked for >= 0.07). Then the walk starts again
    /// with each such module's final merged requirement in from the start, as Carmel's root
    /// requirements carry over from one pass to the next, until every pick satisfies every
    /// requirement on what the walk took from it (a stale copy of a package inside a dist
    /// picked for something else, where the walk took that package from another dist or from
    /// core, isn't checked); `found` and `missing` hear only that last walk. A pick
    /// that still doesn't (a cpanfile pin) is an error naming the module, the requirers and
    /// their ranges; under --frozen, the walk itself says the snapshot's pin is ruled out.
    pub(crate) fn resolve(&self, root: &mut Requirements, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        let mut seeds = Seeds::new();
        for round in 0.. {
            *self.graph.borrow_mut() = GraphRec::default();
            self.why.borrow_mut().clear();
            self.unbuilt_pins.borrow_mut().clear();
            let mut r = root.clone();
            let mut picks: Vec<(PathBuf, usize)> = vec![];
            let mut absent: Vec<(String, String, usize)> = vec![];
            self.walk(&mut r, &seeds, &mut |a, d| picks.push((a.path.clone(), d)), &mut |m, v, d| absent.push((m.to_string(), v.to_string(), d)))?;
            // what a pick provides that the final requirements rule out
            let mut tighter = vec![];
            let mut stuck = vec![];
            // which node each requirement on a package resolved to (None: core)
            let targets: HashMap<String, Vec<Option<usize>>> = {
                let g = self.graph.borrow();
                let mut t: HashMap<String, Vec<Option<usize>>> = HashMap::new();
                for e in g.roots.iter().chain(g.edges.iter().flatten()) {
                    t.entry(e.module.clone()).or_default().push(e.to);
                }
                t
            };
            for (p, _) in &picks {
                let Some(a) = self.repo.by_path(p) else { continue };
                let node = self.graph.borrow().index.get(p).copied();
                for (pkg, v) in a.provides() {
                    let v = v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0");
                    if r.accepts_module(pkg, v) {
                        continue;
                    }
                    // a copy of a package the walk took from another dist or from core,
                    // inside a dist picked for something else, isn't this pick's to meet
                    if node.is_none() || !targets.get(pkg).is_some_and(|ts| ts.contains(&node)) {
                        continue;
                    }
                    let want = r.get(pkg).unwrap_or("0").to_string();
                    let lines = self.why.borrow().get(pkg).cloned().unwrap_or_default();
                    if seeds.get(pkg).is_some_and(|(s, _)| s == &want) {
                        stuck.push(not_satisfied_message(pkg, &a.distname(), v, &lines, self.pin_for(pkg).is_some()));
                    } else {
                        tighter.push((pkg.clone(), (want, lines)));
                    }
                }
            }
            if !stuck.is_empty() || (!tighter.is_empty() && round >= 16) {
                stuck.extend(tighter.iter().filter_map(|(pkg, (_, lines))| {
                    let (p, _) = picks.iter().find(|(p, _)| self.repo.by_path(p).is_some_and(|a| a.provides_pkg(pkg)))?;
                    let a = self.repo.by_path(p)?;
                    Some(not_satisfied_message(pkg, &a.distname(), &a.version_str_for(pkg), lines, self.pin_for(pkg).is_some()))
                }));
                bail!("{}", stuck.concat());
            }
            if tighter.is_empty() {
                *root = r;
                for (p, d) in &picks {
                    if let Some(a) = self.repo.by_path(p) {
                        found(a, *d);
                    }
                }
                for (m, v, d) in &absent {
                    missing(m, v, *d);
                }
                return Ok(());
            }
            crate::trace::mark(|| format!("resolver: picks ruled out later, walking again with {:?}", tighter.iter().map(|(m, (v, _))| format!("{m} {v}")).collect::<Vec<_>>()));
            seeds.extend(tighter);
        }
        unreachable!()
    }

    /// One walk of the cpanfile's requirements: `seeds` narrow what's asked for from the start
    pub(crate) fn walk(&self, root: &mut Requirements, seeds: &Seeds, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        let clone = root.clone();
        {
            let mut why = self.why.borrow_mut();
            for (m, v) in &root.map {
                why.entry(m.clone()).or_default().push((v.clone(), self.root_why.get(m).cloned().unwrap_or_else(|| "cpanfile".into())));
            }
            // they narrow what's asked for, and aren't walked themselves
            for c in &self.constraints {
                let lines = why.entry(c.module.clone()).or_default();
                lines.push((c.req.clone(), c.why.clone()));
                if root.try_add(&c.module, &c.req).is_err() {
                    bail!("{}", conflict_message(&c.module, lines));
                }
            }
            // from an earlier walk: who asked, so a conflict names them, not the seed
            for (m, (req, from)) in seeds {
                let lines = why.entry(m.clone()).or_default();
                for l in from {
                    if !lines.contains(l) {
                        lines.push(l.clone());
                    }
                }
                if root.try_add(m, req).is_err() {
                    bail!("{}", conflict_message(m, lines));
                }
            }
        }
        let mut seen = HashSet::new();
        self.recurse(&clone, &BTreeMap::new(), root, &mut seen, None, 0, found, missing)
    }

    /// Record that `parent`'s requirement on `module` resolved to `to` (None: core)
    pub(crate) fn add_edge(&self, parent: Option<usize>, module: &str, reqs: &Requirements, phases: &BTreeMap<String, u8>, to: Option<usize>) {
        let e = Edge { module: module.to_string(), req: reqs.map.get(module).cloned().unwrap_or_default(), phases: phases.get(module).copied().unwrap_or(0), to };
        let mut g = self.graph.borrow_mut();
        match parent {
            Some(p) => g.edges[p].push(e),
            None => g.roots.push(e),
        }
    }

    /// `parent`: the node whose requirements `reqs` are (and `phases`, which of its phases
    /// ask for each); None for the cpanfile's
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn recurse(&self, reqs: &Requirements, phases: &BTreeMap<String, u8>, root: &mut Requirements, seen: &mut HashSet<PathBuf>, parent: Option<usize>, depth: usize, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        for module in reqs.map.keys() {
            if module == "perl" {
                continue;
            }
            let mut want = root.get(module).unwrap_or("0").to_string();
            let dist = self.find_in_snapshot(module, root);
            if !self.should_handle(module, &want, dist) {
                self.add_edge(parent, module, reqs, phases, None);
                continue;
            }
            let pin = self.pin_for(module);
            if self.frozen && dist.is_none() && self.snapshot.is_some() {
                let src = self.why.borrow().get(module).and_then(|w| w.last().map(|(_, who)| who.clone())).unwrap_or_else(|| "cpanfile".into());
                let by = if src == "cpanfile" { "the cpanfile".to_string() } else { src };
                // a core module the snapshot's perl had new enough, and this perl doesn't
                // (Carton #125): the snapshot records no core modules
                if let Some(core_v) = self.core.get(module) {
                    let core_v = if core_v.is_empty() { "0" } else { core_v.as_str() };
                    bail!(
                        "{module} {} (required by {by}) isn't in cpanfile.snapshot, which doesn't record core modules, and this perl's core has {module} {core_v}: an older perl than the snapshot was made with? It can't be installed with --frozen. Install without --frozen to add it to the snapshot.\n",
                        show_req(&want)
                    );
                }
                // the snapshot has it, at a version a requirement rules out: say which one
                if native()
                    && let Some(d) = self.snapshot.and_then(|s| s.find_module(module))
                {
                    let pinned = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into());
                    let why = self.why.borrow().get(module).cloned().unwrap_or_default();
                    let fails = why.iter().find(|(r, _)| !crate::engine::satisfy_version(&pinned, r)).cloned();
                    let msg = match fails {
                        Some((r, who)) => format!(
                            "cpanfile.snapshot pins {}, and {} needs {module} {}",
                            d.name,
                            if who == "cpanfile" { "the cpanfile".to_string() } else { who },
                            show_req(&r)
                        ),
                        None => format!("cpanfile.snapshot pins {}, which isn't the build the cpanfile asks for", d.name),
                    };
                    bail!("{msg}, so it can't be installed with --frozen. Run `bead install` without --frozen to update the snapshot, and commit it.\n");
                }
                if native() {
                    // a dist's prereqs can depend on the OS or perl (dynamic_config) (PER-47)
                    let hint = if by == "the cpanfile" { "" } else { " If the snapshot was written on another OS or perl, a dist can need other modules here: run `bead install` once on this one, and commit what it adds." };
                    bail!("{module} (required by {by}) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Run `bead install` without --frozen to add it, and commit the snapshot.{hint}\n");
                }
                bail!("{module} (required by {by}) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Install without --frozen to update the snapshot.\n");
            }
            let q = Query { module, want: &want, dist, pin, root };
            let artifact = ArtifactSource::ORDER.iter().find_map(|&src| self.lookup(src, &q)).flatten();
            match artifact {
                Some(a) => {
                    let node = {
                        let mut g = self.graph.borrow_mut();
                        match g.index.get(&a.path) {
                            Some(&i) => i,
                            None => {
                                let i = g.nodes.len();
                                g.nodes.push((a.path.clone(), depth));
                                g.index.insert(a.path.clone(), i);
                                g.edges.push(vec![]);
                                i
                            }
                        }
                    };
                    self.add_edge(parent, module, reqs, phases, Some(node));
                    if !seen.insert(a.path.clone()) {
                        continue;
                    }
                    found(a, depth);
                    let (areqs, aphases) = a.phased_requirements();
                    for (m, new) in &areqs.map {
                        let old = root.get(m).unwrap_or("0").to_string();
                        root.try_add(m, new).map_err(|e| {
                            if native() {
                                let mut lines = self.why.borrow().get(m).cloned().unwrap_or_default();
                                lines.push((new.clone(), a.distname()));
                                return anyhow!("{}", conflict_message(m, &lines));
                            }
                            anyhow!("Found conflicting requirement for {}: '{}' <=> '{}' ({}): {}\n", m, old, new, a.distname(), strip_illegal(&e))
                        })?;
                        self.why.borrow_mut().entry(m.clone()).or_default().push((new.clone(), a.distname()));
                    }
                    self.recurse(&areqs, &aphases, root, seen, Some(node), depth + 1, found, missing)?;
                }
                None => {
                    if let Some(d) = dist {
                        want = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                    }
                    missing(module, &want, depth);
                }
            }
        }
        Ok(())
    }

    /// A build from another source than the cpanfile's doesn't count, even the snapshot's
    /// (the source changed): it's built again. Nor one made with other build options or
    /// distroprefs.
    pub(crate) fn usable(&self, a: &Artifact, pin: Option<&Pin>) -> bool {
        self.build_ok(a)
            && match pin {
                Some(p) => p.matches(a),
                // and a build from a repo or a patched tarball is only for those asking for it
                None => !Pin::from_elsewhere(a),
            }
    }

    /// Ask one source for a build of `q.module`: None when it doesn't apply (the next one is
    /// asked), Some(None) when it applies and has none (the module is missing)
    pub(crate) fn lookup(&self, src: ArtifactSource, q: &Query<'_, 'a>) -> Option<Option<&'a Artifact>> {
        let (module, want, root) = (q.module, q.want, q.root);
        let ok = |a: &Artifact| self.usable(a, q.pin);
        let repo: &'a Repository = self.repo;
        match src {
            ArtifactSource::Picked => {
                let picked = self.picked?;
                // --frozen: only the snapshot's dist, when the engine built from a source
                // that isn't a release (a directory that moved on to another version)
                let pinned = |a: &Artifact| !self.frozen || q.dist.is_none_or(|d| d.name == a.distname());
                repo.find_match(module, |a| picked.contains(&a.path) && ok(a) && pinned(a) && accepts_all(root, a.provides())).map(Some)
            }
            ArtifactSource::Snapshot => {
                let d = q.dist?;
                // the snapshot's own release: another author's dist of the same name and
                // version is another archive (PER-147)
                let ok = |a: &Artifact| ok(a) && (d.pathname.is_empty() || same_pause_path(a.pathname(), &d.pathname));
                let found = repo.find_dist_where(module, &d.name, ok).or_else(|| repo.find_dist(&d.name).filter(|a| ok(a)));
                if found.is_none() && !d.pathname.is_empty() && q.pin.is_none() {
                    let version = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "undef".into());
                    self.unbuilt_pins.borrow_mut().insert(module.to_string(), crate::index::Found { package: module.to_string(), version: Some(version), distfile: d.pathname.clone(), download_uri: None });
                }
                Some(found)
            }
            ArtifactSource::CpanfilePin => {
                q.pin?;
                Some(repo.find_match(module, ok))
            }
            // a cooldown: the engine picks each version the snapshot doesn't pin, by date
            // (PER-91); what's in the artifact repository may be too new. Not for a module the
            // cooldown exempts: refusing its fresh build failed `bead update --cooldown-exempt
            // Foo Foo` with "didn't install" (PER-119)
            ArtifactSource::Deferred => {
                if self.deferred.contains(module) {
                    return Some(None);
                }
                // an exemption may name the dist: the snapshot's, else a build's in the
                // artifact repository, says which it is
                let dist = || q.dist.map(|d| d.pathname.as_str()).filter(|p| !p.is_empty()).or_else(|| repo.find_match(module, ok).map(Artifact::pathname)).map(crate::cooldown::dist_name);
                (crate::cooldown::applies(module, None) && crate::cooldown::applies(module, dist().as_deref())).then_some(None)
            }
            ArtifactSource::Artifacts => {
                // CPAN's latest, unless a requirement rules its release out: on the module, or
                // on another package of the dist (URI != 5.40 rules out URI::Escape's 5.40 too,
                // and the newest build that fits is URI-5.39 for both)
                let latest = self.latest().and_then(|i| {
                    let f = i.lookup(module)?;
                    let fits = |m: &str| i.lookup(m).filter(|g| g.distfile == f.distfile).and_then(|g| g.version).filter(|v| v != "undef").is_none_or(|v| root.accepts_module(m, &v));
                    f.version.clone().filter(|v| v != "undef" && root.accepts_module(module, v) && root.map.keys().all(|m| m == module || fits(m)))
                });
                let floor = latest.as_deref().and_then(Version::parse);
                let pick = |floor: Option<&Version>, fits: &dyn Fn(&Artifact) -> bool| {
                    repo.find_match(module, |a| ok(a) && accepts_all(root, a.provides()) && floor.is_none_or(|f| &a.version_for(module) == f) && fits(a))
                };
                // not a release that needs a newer perl than the cpanfile's (PER-35): the
                // engine would pass it over
                let ceiling = self.perl_ceiling.as_ref().filter(|_| !want.trim_start().starts_with("=="));
                Some(match ceiling {
                    None => pick(floor.as_ref(), &|_| true),
                    Some(c) => {
                        let fits = |a: &Artifact| artifact_perl_too_new(a, c).is_none();
                        pick(floor.as_ref(), &fits).or_else(|| {
                            // the latest needs a newer perl: the newest release that fits
                            let newest = pick(floor.as_ref(), &|_| true)?;
                            let dist = crate::cooldown::dist_name(newest.pathname());
                            let older = crate::cooldown::older_release_for_perl(&Http::new(), &cache_dir(), module, Some(&dist), Some(want), latest.as_deref()?, c)?;
                            pick(Some(&Version::parse(older.version.as_deref()?)?), &fits)
                        })
                    }
                })
            }
        }
    }

    pub(crate) fn latest(&self) -> Option<&crate::index::PackagesIndex> {
        let load = self.latest.as_ref()?;
        self.latest_index.get_or_init(load).as_deref()
    }

    /// Is it the project's to provide, not core's: `core` is `App::core` (the one core rule,
    /// deprecated modules left out), and core's version doesn't meet the requirement, or the
    /// snapshot pins a newer release than core has
    pub(crate) fn should_handle(&self, module: &str, want: &str, dist: Option<&SnapshotDist>) -> bool {
        let Some(core_v) = self.core.get(module) else { return true };
        let core_v = if core_v.is_empty() { "0" } else { core_v };
        if !Requirement::parse(want).map(|r| r.accepts_str(core_v)).unwrap_or(false) {
            return true;
        }
        match dist {
            Some(d) => {
                let dv = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                Version::parse(&dv).unwrap_or_else(Version::zero) > Version::parse(core_v).unwrap_or_else(Version::zero)
            }
            None => false,
        }
    }

    /// The build was made with the cpanfile's options for what it provides, or with none
    /// when the cpanfile has none for it (PER-73), and with the distroprefs document that
    /// applies to its release, or with none when none does: the key the engine gives it
    pub(crate) fn build_ok(&self, a: &Artifact) -> bool {
        let opts = self.build_opts.iter().find(|(m, _)| a.provides().contains_key(m) || m.replace("::", "-") == a.package().replace("::", "-")).map(|(_, o)| o);
        let pref = self.prefs.for_pathname(Some(a.pathname()), self.perl);
        a.build_key() == crate::distroprefs::build_key(opts, pref.as_deref()).as_deref()
    }

    /// The cpanfile's pin for a module: its own, or else that of a pinned build that provides
    /// it, so another package of a pinned dist (XML::SAX::DocumentLocator, with XML::SAX
    /// pinned to a repo) comes from that build, not from another release of the dist (PER-122)
    /// A `dist` pin's builds are found by their directory name (PER-162): only a `url` or
    /// `git` pin needs the package index, which reads every artifact in the repository.
    pub(crate) fn pin_for(&self, module: &str) -> Option<&Pin> {
        self.pins.get(module).or_else(|| {
            self.pins.values().filter(|p| matches!(p, Pin::Dist(..))).find(|p| {
                let Pin::Dist(d, _) = p else { return false };
                self.repo.by_distname(d).any(|a| a.provides_pkg(module) && p.matches(a))
            })
        }).or_else(|| self.pins.values().filter(|p| !matches!(p, Pin::Dist(..))).find(|p| self.repo.list(module).into_iter().any(|a| p.matches(a))))
    }

    pub(crate) fn find_in_snapshot(&self, module: &str, root: &Requirements) -> Option<&'a SnapshotDist> {
        let d = self.snapshot?.find_module(module)?;
        // pinned elsewhere: the snapshot's dist counts only if its build is from there
        match self.pin_for(module) {
            Some(Pin::Dist(dv, path)) if dv != &d.name || path.as_ref().is_some_and(|p| !same_pause_path(&d.pathname, p)) => return None,
            // --frozen has only the snapshot to go by: a dist it has no PAUSE path for is
            // taken as the pin's, built or not, so a new artifact repository builds it from
            // there, and only a build of the snapshot's name and version counts (PER-150)
            Some(Pin::Url(_) | Pin::Git(..)) if self.frozen && d.pathname.is_empty() => {}
            Some(p @ (Pin::Url(_) | Pin::Git(..))) if self.repo.find_dist_where(module, &d.name, |a| p.matches(a)).is_none() => return None,
            _ => {}
        }
        accepts_all(root, &d.provides).then_some(d)
    }
}

/// Two PAUSE paths for the same archive, either written short (AUTHOR/Foo-1.0.tar.gz) or in
/// full (A/AU/AUTHOR/Foo-1.0.tar.gz)
pub(crate) fn same_pause_path(a: &str, b: &str) -> bool {
    a == b || crate::dist::expand_pause_path(a) == crate::dist::expand_pause_path(b)
}

pub(crate) fn accepts_all(reqs: &Requirements, provides: &BTreeMap<String, Option<String>>) -> bool {
    provides.iter().all(|(pkg, v)| reqs.accepts_module(pkg, v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")))
}

/// The project resolver's rules, on a made-up artifact repository: how requirements merge,
/// what a snapshot or cpanfile pin picks, when core satisfies a requirement, conflicts and
/// what's missing. The carmel suite's resolver.t, conflict.t, subdep_clobbers_root.t,
/// submodule_dep.t and core*.t check the same through the CLI.
#[cfg(test)]
mod resolver_tests {
    use super::*;

    /// An artifact repository in a temp dir, and what the resolver needs besides
    struct Fixture {
        dir: PathBuf,
        perl: Perl,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let dir = std::env::temp_dir().join(format!("bead-resolver-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let perl = Perl { path: "/usr/bin/perl".into(), version: "5.036000".into(), archname: "test-arch".into(), config: HashMap::new(), inc: vec![] };
            Fixture { dir, perl }
        }

        /// `Dist-Version` providing `provides` (package, version; "" for undef), with runtime
        /// and build requires
        fn artifact(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)]) {
            let d = self.dir.join("AUTHOR").join(distvname);
            std::fs::create_dir_all(d.join("blib/meta")).unwrap();
            let (name, _) = distvname.rsplit_once('-').unwrap();
            let provides: serde_json::Map<String, serde_json::Value> = provides
                .iter()
                .map(|(p, v)| (p.to_string(), if v.is_empty() { serde_json::json!({}) } else { serde_json::json!({ "version": v }) }))
                .collect();
            let install = serde_json::json!({ "name": name.replace('-', "::"), "pathname": format!("A/AU/AUTHOR/{distvname}.tar.gz"), "provides": provides });
            std::fs::write(d.join("blib/meta/install.json"), install.to_string()).unwrap();
            let reqs = |r: &[(&str, &str)]| -> serde_json::Value { r.iter().map(|(m, v)| (m.to_string(), serde_json::Value::String(v.to_string()))).collect::<serde_json::Map<_, _>>().into() };
            let meta = serde_json::json!({
                "name": name, "version": distvname.rsplit_once('-').unwrap().1, "dynamic_config": 0,
                "meta-spec": { "version": 2 },
                "prereqs": { "runtime": { "requires": reqs(runtime) }, "build": { "requires": reqs(build) } },
            });
            std::fs::write(d.join("blib/meta/MYMETA.json"), meta.to_string()).unwrap();
        }

        fn repo(&self) -> Repository {
            Repository::load(&self.dir)
        }
    }

    fn resolver<'a>(f: &'a Fixture, repo: &'a Repository, snapshot: Option<&'a Snapshot>, core: &'a HashMap<String, String>) -> Resolver<'a> {
        Resolver {
            repo,
            snapshot,
            core,
            perl: &f.perl,
            prefs: crate::distroprefs::for_project(None),
            latest: None,
            latest_index: OnceLock::new(),
            pins: HashMap::new(),
            build_opts: vec![],
            why: Default::default(),
            frozen: false,
            picked: None,
            deferred: HashSet::new(),
            unbuilt_pins: Default::default(),
            constraints: vec![],
            perl_ceiling: None,
            graph: Default::default(),
            root_why: HashMap::new(),
        }
    }

    fn reqs(r: &[(&str, &str)]) -> Requirements {
        let mut out = Requirements::default();
        for (m, v) in r {
            out.add(m, v);
        }
        out
    }

    /// (dists found, in walk order; missing module => want)
    type Walk = (Vec<String>, Vec<(String, String)>);

    fn run(r: &Resolver, root: &[(&str, &str)]) -> Result<Walk> {
        let mut root = reqs(root);
        let (mut found, mut missing) = (vec![], vec![]);
        r.resolve(&mut root, &mut |a, _| found.push(a.distname()), &mut |m, v, _| missing.push((m.to_string(), v.to_string())))?;
        Ok((found, missing))
    }

    fn snapshot(dists: &[(&str, &[(&str, &str)])]) -> Snapshot {
        let mut text = String::from("# carton snapshot format: version 1.0\nDISTRIBUTIONS\n");
        for (name, provides) in dists {
            text.push_str(&format!("  {name}\n    pathname: A/AU/AUTHOR/{name}.tar.gz\n    provides:\n"));
            for (p, v) in *provides {
                text.push_str(&format!("      {p} {}\n", if v.is_empty() { "undef" } else { v }));
            }
            text.push_str("    requirements:\n      perl 5.008\n");
        }
        crate::snapshot::parse(&text).unwrap()
    }

    /// `URI != 5.40` with URI::Escape also required: the latest release, 5.40, is ruled out for
    /// both, so the newest build that fits serves both, not a missing URI::Escape that the
    /// engine then takes the snapshot's 5.40 for ("didn't install")
    #[test]
    fn latest_ruled_out_by_another_package_of_its_dist() {
        let f = Fixture::new("sibling");
        f.artifact("URI-5.39", &[("URI", "5.39"), ("URI::Escape", "5.39")], &[], &[]);
        f.artifact("URI-5.40", &[("URI", "5.40"), ("URI::Escape", "5.40")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("URI-5.40", &[("URI", "5.40"), ("URI::Escape", "5.40")])]);
        let index = std::sync::Arc::new(crate::index::PackagesIndex::from_entries(["URI", "URI::Escape"].map(|p| (p.to_string(), "5.40".to_string(), "A/AU/AUTHOR/URI-5.40.tar.gz".to_string()))));
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.latest = Some(Box::new(move || Some(index.clone())));
        assert_eq!(run(&r, &[("URI", "!= 5.40"), ("URI::Escape", "0")]).unwrap(), (vec!["URI-5.39".to_string()], vec![]));
    }

    #[test]
    fn highest_artifact_that_satisfies() {
        let f = Fixture::new("highest");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "0")]).unwrap().0, vec!["Foo-2.0"]);
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "< 2")]).unwrap().0, vec!["Foo-1.0"]);
        // nothing fits: missing, with what was wanted
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "3.0")]).unwrap(), (vec![], vec![("Foo".into(), "3.0".into())]));
    }

    /// resolver.t: a range no build in the artifact repository meets is missing with the
    /// range as asked (`Can't find an artifact for Try::Tiny => < 0.22`), whatever newer
    /// build is there; once the older one is built both stay, and each requirement picks its own
    #[test]
    fn missing_keeps_the_range() {
        let f = Fixture::new("range");
        f.artifact("Tiny-0.31", &[("Tiny", "0.31")], &[], &[]);
        let core = HashMap::new();
        let repo = f.repo();
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "< 0.22")]).unwrap(), (vec![], vec![("Tiny".into(), "< 0.22".into())]));
        f.artifact("Tiny-0.21", &[("Tiny", "0.21")], &[], &[]);
        let repo = f.repo();
        assert_eq!(repo.list("Tiny").len(), 2);
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "< 0.22")]).unwrap().0, vec!["Tiny-0.21"]);
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Tiny", "0.22")]).unwrap().0, vec!["Tiny-0.31"]);
    }

    /// core.t with a clean artifact repository: a snapshot pin newer than core that isn't
    /// built is missing at the pinned version, for the engine to build; an older or equal pin
    /// is core's, with nothing to build
    #[test]
    fn core_rule_without_builds() {
        let f = Fixture::new("core-clean");
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let newer = snapshot(&[("Tiny-0.078", &[("Tiny", "0.078")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&newer), &core), &[("App", "0")]).unwrap(), (vec!["App-1.0".into()], vec![("Tiny".into(), "0.078".into())]));
        for pin in ["Tiny-0.056", "Tiny-0.076"] {
            let v = pin.rsplit_once('-').unwrap().1;
            let snap = snapshot(&[(pin, &[("Tiny", v)])]);
            assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap(), (vec!["App-1.0".into()], vec![]));
        }
    }

    /// subdep_clobbers_root.t: a dependency's requirement merges into the cpanfile's, and
    /// the module the cpanfile asks for later in the walk is picked by both
    #[test]
    fn sub_dependency_merges_into_root() {
        let f = Fixture::new("merge");
        f.artifact("Cookie-1.0", &[("Cookie", "1.0")], &[("Uri", "1.5")], &[]);
        f.artifact("Uri-1.0", &[("Uri", "1.0")], &[], &[]);
        f.artifact("Uri-1.6", &[("Uri", "1.6")], &[], &[]);
        f.artifact("Uri-2.0", &[("Uri", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let (found, missing) = run(&r, &[("Cookie", "0"), ("Uri", "< 2")]).unwrap();
        assert_eq!(found, vec!["Cookie-1.0", "Uri-1.6"]);
        assert!(missing.is_empty());
        // the edges: the cpanfile's two, and Cookie's to the same Uri build
        let g = r.graph.borrow();
        assert_eq!(g.roots.iter().map(|e| (e.module.as_str(), g.nodes[e.to.unwrap()].0.file_name().unwrap().to_str().unwrap())).collect::<Vec<_>>(), vec![("Cookie", "Cookie-1.0"), ("Uri", "Uri-1.6")]);
        assert_eq!(g.edges[0].len(), 1);
        assert_eq!(g.edges[0][0].to, g.roots[1].to);
    }

    /// conflict.t: a dependency's requirement that rules out the cpanfile's
    #[test]
    fn conflict_names_the_requirer() {
        let f = Fixture::new("conflict");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[("Digest", "5.45")], &[]);
        f.artifact("Digest-4.0", &[("Digest", "4.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let e = run(&r, &[("Path", "0"), ("Digest", "< 5")]).unwrap_err().to_string();
        assert!(e.starts_with("Found conflicting requirement for Digest: '< 5' <=> '5.45' (Path-1.0)"), "{e}");
        // build requires count as much as runtime ones
        let f = Fixture::new("conflict-build");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[], &[("Digest", "5.45")]);
        let repo = f.repo();
        let r = resolver(&f, &repo, None, &core);
        assert!(run(&r, &[("Path", "0"), ("Digest", "< 5")]).is_err());
    }

    /// A constraint narrows a module without asking for it, and one that rules out the
    /// cpanfile's requirement is a conflict that says why
    #[test]
    fn constraints_narrow() {
        let f = Fixture::new("constraint");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        assert_eq!(run(&r, &[("Foo", "0")]).unwrap().0, vec!["Foo-1.0"]);
        // not asked for: not walked
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        assert_eq!(run(&r, &[]).unwrap().0, Vec::<String>::new());
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        let e = run(&r, &[("Foo", "2.0")]).unwrap_err().to_string();
        assert!(e.contains("no version of Foo satisfies every requirement") && e.contains("the test"), "{e}");
    }

    /// core.t, core_same.t: core satisfies a requirement it meets, unless the snapshot pins
    /// a newer release than core has
    #[test]
    fn core_rule() {
        let f = Fixture::new("core");
        f.artifact("Tiny-0.056", &[("Tiny", "0.056")], &[], &[]);
        f.artifact("Tiny-0.078", &[("Tiny", "0.078")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let found = |snap: Option<&Snapshot>, root: &[(&str, &str)]| run(&resolver(&f, &repo, snap, &core), root).unwrap().0;
        // core meets it: no artifact
        assert_eq!(found(None, &[("App", "0")]), vec!["App-1.0"]);
        // core is too old for it
        assert_eq!(found(None, &[("App", "0"), ("Tiny", "0.077")]), vec!["App-1.0", "Tiny-0.078"]);
        // the snapshot pins a newer one than core: the pin
        let newer = snapshot(&[("Tiny-0.078", &[("Tiny", "0.078")])]);
        assert_eq!(found(Some(&newer), &[("App", "0")]), vec!["App-1.0", "Tiny-0.078"]);
        // an older one, or the same version: core
        let older = snapshot(&[("Tiny-0.056", &[("Tiny", "0.056")])]);
        assert_eq!(found(Some(&older), &[("App", "0")]), vec!["App-1.0"]);
        let same = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        assert_eq!(found(Some(&same), &[("App", "0")]), vec!["App-1.0"]);
        // core can still be pinned to an exact version
        assert_eq!(found(None, &[("Tiny", "== 0.056")]), vec!["Tiny-0.056"]);
        // a core module with no version counts as 0
        let core0: HashMap<String, String> = [("Tiny".to_string(), String::new())].into();
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("App", "0")]).unwrap().0, vec!["App-1.0"]);
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("Tiny", "0.01")]).unwrap().0, vec!["Tiny-0.078"]);
    }

    /// The one core rule (PER-35): a deprecated core module counts as missing, as the engine
    /// counts it, so the project provides it and the snapshot pins it
    #[test]
    fn deprecated_core_is_missing() {
        let f = Fixture::new("deprecated");
        f.artifact("Tiny-0.076", &[("Tiny", "0.076")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0"), ("Other", "0")], &[]);
        let repo = f.repo();
        let mut list = crate::perl::CoreList { known: true, perl_version: "5.012005".into(), ..Default::default() };
        list.versions.insert("Tiny".into(), Some("0.076".into()));
        list.versions.insert("Other".into(), None);
        list.deprecated.insert("Tiny".into());
        let core = list.satisfying();
        assert_eq!(core, [("Other".to_string(), String::new())].into());
        let (found, _) = run(&resolver(&f, &repo, None, &core), &[("App", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Tiny-0.076"]);
        // and the snapshot's pin of it at core's version stands
        let pinned = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        let (found, _) = run(&resolver(&f, &repo, Some(&pinned), &core), &[("App", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Tiny-0.076"]);
    }

    /// A dist walked later tightens the requirement on a module already picked: the walk
    /// starts again with it, so one release of the dist is picked, the one that satisfies
    /// both (not the snapshot's 1.0 for App and 2.0 for Strict, with 1.0 first on @INC)
    #[test]
    fn later_requirement_replaces_a_pick() {
        let f = Fixture::new("fixpoint");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Tiny-1.0", &[("Tiny", "1.0")]), ("App-1.0", &[("App", "1.0")])]);
        let r = resolver(&f, &repo, Some(&snap), &core);
        assert_eq!(run(&r, &[("App", "0"), ("Strict", "0")]).unwrap().0, vec!["App-1.0", "Tiny-2.0", "Strict-1.0"]);
        // the graph is the last walk's: App's edge goes to Tiny-2.0 too
        let g = r.graph.borrow();
        assert_eq!(g.nodes.len(), 3);
        let tiny = g.index[&repo.list("Tiny").into_iter().find(|a| a.distname() == "Tiny-2.0").unwrap().path];
        assert!(g.edges.iter().flatten().filter(|e| e.module == "Tiny").all(|e| e.to == Some(tiny)));
        drop(g);
        // nothing ruled out: one walk, the snapshot's pick stands
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap().0, vec!["App-1.0", "Tiny-1.0"]);
        // the pick that's ruled out isn't in the artifact repository's builds that fit: missing
        // at the merged requirement, for the engine to build
        let f2 = Fixture::new("fixpoint-missing");
        f2.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f2.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f2.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo2 = f2.repo();
        let (found, missing) = run(&resolver(&f2, &repo2, Some(&snap), &core), &[("App", "0"), ("Strict", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Strict-1.0"]);
        assert_eq!(missing, vec![("Tiny".to_string(), "2.0".to_string()); 2], "for App and for Strict");
    }

    /// No release satisfies everyone: the cpanfile pins a dist, and another dist needs a newer
    /// one. An error naming the module, who requires it and how, not a second release.
    #[test]
    fn pinned_pick_that_fails_a_later_requirement() {
        let f = Fixture::new("fixpoint-pin");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        r.pins.insert("Tiny".into(), Pin::dist("AUTHOR/Tiny-1.0.tar.gz"));
        let err = run(&r, &[("App", "0"), ("Strict", "0")]).unwrap_err().to_string();
        assert!(err.contains("no version of Tiny satisfies every requirement on it"), "{err}");
        assert!(err.contains(">= 2.0  required by Strict-1.0"), "{err}");
        assert!(err.contains("but the cpanfile pins it to Tiny-1.0, which has Tiny 1.0"), "{err}");
        assert_eq!(err.matches("required by Strict-1.0").count(), 1, "{err}");
    }

    /// A dist picked for something else carries an old copy of a package the walk takes from
    /// another dist, or leaves to core: that copy isn't the pick's to meet, in the resolver
    /// or in the snapshot check
    #[test]
    fn stale_bundled_copy_is_not_the_provider() {
        let f = Fixture::new("bundled");
        f.artifact("Bundle-1.0", &[("Bundle", "1.0"), ("Tiny", "0.5")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let none = HashMap::new();
        let found = run(&resolver(&f, &repo, None, &none), &[("Bundle", "0"), ("Strict", "0")]).unwrap().0;
        assert_eq!(found, vec!["Bundle-1.0", "Strict-1.0", "Tiny-2.0"]);
        let core: HashMap<String, String> = [("Tiny".to_string(), "3.0".to_string())].into();
        let found = run(&resolver(&f, &repo, None, &core), &[("Bundle", "0"), ("Strict", "0")]).unwrap().0;
        assert_eq!(found, vec!["Bundle-1.0", "Strict-1.0"], "Tiny left to core");
        let get = |d: &str| repo.list(d.split('-').next().unwrap()).into_iter().find(|a| a.distname() == d).unwrap();
        assert!(check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0"), get("Tiny-2.0")], &none).is_ok());
        assert!(check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0")], &core).is_ok());
        let err = check_one_release_each(&[get("Bundle-1.0"), get("Strict-1.0")], &none).unwrap_err().to_string();
        assert!(err.contains("Bundle-1.0 has Tiny 0.5"), "{err}");
    }

    /// The snapshot check: one release per dist, each meeting the others' requirements
    #[test]
    fn snapshot_invariant() {
        let f = Fixture::new("invariant");
        f.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f.artifact("Tiny-2.0", &[("Tiny", "2.0")], &[], &[]);
        f.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo = f.repo();
        let get = |d: &str| repo.list(if d.starts_with("Tiny") { "Tiny" } else { "Strict" }).into_iter().find(|a| a.distname() == d).unwrap();
        let none = HashMap::new();
        assert!(check_one_release_each(&[get("Strict-1.0"), get("Tiny-2.0")], &none).is_ok());
        let err = check_one_release_each(&[get("Tiny-1.0"), get("Strict-1.0"), get("Tiny-2.0")], &none).unwrap_err().to_string();
        assert!(err.contains("two releases of Tiny, Tiny-1.0 and Tiny-2.0"), "{err}");
        let err = check_one_release_each(&[get("Tiny-1.0"), get("Strict-1.0")], &none).unwrap_err().to_string();
        assert!(err.contains("Tiny-1.0 has Tiny 1.0, which doesn't satisfy"), "{err}");
        assert!(err.contains(">= 2.0  required by Strict-1.0"), "{err}");
    }

    /// The snapshot's dist wins over a newer build that also satisfies the requirement; one
    /// the merged requirements rule out doesn't count
    #[test]
    fn snapshot_pin() {
        let f = Fixture::new("snapshot");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Foo-1.0", &[("Foo", "1.0")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0")]).unwrap().0, vec!["Foo-1.0"]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "1.5")]).unwrap().0, vec!["Foo-2.0"]);
        // the snapshot's build isn't in the artifact repository: missing at the pinned version
        let snap = snapshot(&[("Foo-1.5", &[("Foo", "1.5")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0")]).unwrap(), (vec![], vec![("Foo".into(), "1.5".into())]));
    }

    /// --frozen: a requirement the snapshot doesn't pin is an error, not a pick
    #[test]
    fn frozen_needs_the_snapshot() {
        let f = Fixture::new("frozen");
        f.artifact("Foo-1.0", &[("Foo", "1.0")], &[("Bar", "0")], &[]);
        f.artifact("Bar-1.0", &[("Bar", "1.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Foo-1.0", &[("Foo", "1.0")])]);
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.frozen = true;
        let e = run(&r, &[("Foo", "0")]).unwrap_err().to_string();
        assert!(e.starts_with("Bar (required by Foo-1.0) isn't in cpanfile.snapshot"), "{e}");
    }

    /// A cpanfile `dist` pin picks that build over a newer one, and another package of the
    /// pinned dist comes from the same build (PER-122)
    #[test]
    fn cpanfile_pin() {
        let f = Fixture::new("pin");
        f.artifact("Sax-1.0", &[("Sax", "1.0"), ("Sax::Locator", "")], &[], &[]);
        f.artifact("Sax-2.0", &[("Sax", "2.0"), ("Sax::Locator", "")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Sax::Locator", "0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("App", "0")]).unwrap().0, vec!["App-1.0", "Sax-2.0"]);
        r = resolver(&f, &repo, None, &core);
        r.pins = [("Sax".to_string(), Pin::Dist("Sax-1.0".into(), None))].into();
        assert_eq!(run(&r, &[("App", "0"), ("Sax", "0")]).unwrap().0, vec!["App-1.0", "Sax-1.0"]);
    }

    /// A `dist` pin naming the author keeps it; the snapshot's pathname is compared in full,
    /// whether written short or not (PER-147)
    #[test]
    fn dist_pin_keeps_the_author() {
        assert!(matches!(Pin::dist("BETA/Foo-1.0.tar.gz"), Pin::Dist(d, Some(p)) if d == "Foo-1.0" && p == "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(matches!(Pin::dist("Foo-1.0.tar.gz"), Pin::Dist(d, None) if d == "Foo-1.0"));
        assert!(same_pause_path("BETA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(!same_pause_path("A/AS/ASTRA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
    }

    /// What goes on @INC: the runtime edges' closure, without build-only dependencies; a
    /// requirement left to core still reaches the project's build of that module
    #[test]
    fn runtime_closure_from_the_graph() {
        let f = Fixture::new("closure");
        f.artifact("App-1.0", &[("App", "1.0")], &[("Lib", "0"), ("Tiny", "0")], &[("Zbuilder", "0")]);
        f.artifact("Lib-1.0", &[("Lib", "1.0")], &[], &[]);
        f.artifact("Zbuilder-1.0", &[("Zbuilder", "1.0")], &[("Helper", "0"), ("Tiny", "0.077")], &[]);
        f.artifact("Helper-1.0", &[("Helper", "1.0")], &[], &[]);
        f.artifact("Tiny-0.078", &[("Tiny", "0.078")], &[], &[]);
        f.artifact("Dev-1.0", &[("Dev", "1.0")], &[], &[]);
        let repo = std::rc::Rc::new(f.repo());
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let r = resolver(&f, &repo, None, &core);
        let (found, _) = run(&r, &[("App", "0"), ("Dev", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Lib-1.0", "Zbuilder-1.0", "Helper-1.0", "Tiny-0.078", "Dev-1.0"]);
        let g = ResolvedGraph { repo: repo.clone(), rec: r.graph.into_inner() };
        // App's own requirement on Tiny was left to core when the walk reached it
        assert!(g.rec.edges[0].iter().any(|e| e.module == "Tiny" && e.to.is_none() && e.phases == crate::store::phase::RUNTIME));
        let names = |paths: Vec<PathBuf>| paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(g.runtime_closure(|m| m == "App")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|m| m != "Dev")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|_| true)), vec!["App-1.0", "Lib-1.0", "Tiny-0.078", "Dev-1.0"]);
    }

    /// submodule_dep.t: a package with an undef version comes from the build the other
    /// requirements chose for its dist, every time
    #[test]
    fn undef_submodule_follows_its_dist() {
        let f = Fixture::new("undef");
        f.artifact("Bump-0.01", &[("Bump", "0.01"), ("Bump::Undef", "")], &[], &[]);
        f.artifact("Bump-0.02", &[("Bump", "0.02"), ("Bump::Undef", "")], &[], &[]);
        f.artifact("Dep-1.0", &[("Dep", "1.0")], &[("Bump::Undef", "0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        for _ in 0..3 {
            assert_eq!(run(&resolver(&f, &repo, None, &core), &[("Bump", "== 0.01"), ("Dep", "0")]).unwrap().0, vec!["Bump-0.01", "Dep-1.0"]);
        }
    }
}

