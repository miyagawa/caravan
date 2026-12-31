//! The resolver: which build satisfies each requirement of a project, and the graph that
//! comes out of it (docs/RESOLVER.md).

use crate::perl::Perl;
use crate::requirements::{Requirement, Requirements};
use crate::snapshot::{Snapshot, SnapshotDist};
use crate::store::{Artifact, Repository};
use crate::version::Version;
use anyhow::{anyhow, bail, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;

pub(crate) mod picker;
pub(crate) use picker::Picker;

/// `parent` is a node of the graph (None: the cpanfile), `phases` which of its phases ask
struct Item {
    parent: Option<usize>,
    module: String,
    req: String,
    phases: u8,
    depth: usize,
}

/// What's asked of each module across the whole tree and who asked. The project's walk and the
/// engine both merge into one. Not SAT: there's no search over alternatives.
#[derive(Default)]
pub(crate) struct Worklist {
    wanted: Requirements,
    chosen: HashMap<String, String>,
    why: HashMap<String, Vec<Asked>>,
    queue: VecDeque<Item>,
}

/// `who` is a dist (`Foo-1.0`), `cpanfile`, or a constraint in its own words (`Constraint::why`);
/// `phases` are `store::phase` bits, 0 when that isn't known or doesn't apply
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) req: String,
    pub(crate) who: String,
    pub(crate) phases: u8,
}

impl Asked {
    pub(crate) fn new(req: &str, who: &str) -> Asked {
        Asked { req: req.to_string(), who: who.to_string(), phases: 0 }
    }

    pub(crate) fn by(&self) -> String {
        if self.who == "cpanfile" { "the cpanfile".to_string() } else { self.who.clone() }
    }

    /// A requirement another phase shares with runtime is runtime's, as in `caravan tree`'s marks.
    fn purpose(&self) -> String {
        use crate::store::phase;
        if self.phases == 0 || self.phases & phase::RUNTIME != 0 {
            return String::new();
        }
        let names: Vec<&str> = [(phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().filter(|(b, _)| self.phases & b != 0).map(|(_, n)| n).collect();
        format!(" to {}", names.join(" and "))
    }
}

impl Worklist {
    /// True if that narrowed it. A conflicting requirement isn't merged: the walk reports it.
    pub(crate) fn want(&mut self, module: &str, version: Option<&str>) -> bool {
        let Some(v) = version.filter(|v| Requirement::parse(v).is_ok()) else {
            self.wanted.map.entry(module.to_string()).or_insert_with(|| "0".into());
            return false;
        };
        let before = self.wanted.get(module).unwrap_or("0").to_string();
        if self.wanted.try_add(module, v).is_err() {
            return false;
        }
        self.wanted.get(module) != Some(before.as_str())
    }

    /// Err on a conflict (CPAN::Meta::Requirements' message), with nothing merged
    fn ask(&mut self, module: &str, req: &str, who: &str, phases: u8) -> Result<(), String> {
        self.wanted.try_add(module, req)?;
        self.why.entry(module.to_string()).or_default().push(Asked { req: req.to_string(), who: who.to_string(), phases });
        Ok(())
    }

    fn why(&self, module: &str) -> Vec<Asked> {
        self.why.get(module).cloned().unwrap_or_default()
    }

    /// None when nothing narrows it
    pub(crate) fn merged(&self, module: &str) -> Option<String> {
        self.wanted.get(module).filter(|m| !m.is_empty() && *m != "0").map(str::to_string)
    }

    pub(crate) fn choose(&mut self, module: &str, version: String) {
        self.chosen.insert(module.to_string(), version);
    }

    pub(crate) fn stale(&self, module: &str) -> bool {
        self.chosen.get(module).is_some_and(|v| self.wanted.map.contains_key(module) && !self.wanted.accepts_module(module, v))
    }

    pub(crate) fn requeue(&mut self, module: &str) {
        self.chosen.remove(module);
    }
}

pub(crate) fn show_req(r: &str) -> String {
    match r.trim() {
        "" | "0" => "any version".into(),
        r if r.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => format!(">= {r}"),
        r => r.to_string(),
    }
}

pub(crate) fn conflict_message(module: &str, lines: &[Asked]) -> String {
    let lines: Vec<&Asked> = lines.iter().filter(|l| !matches!(l.req.trim(), "" | "0")).collect();
    let w = lines.iter().map(|l| show_req(&l.req).len()).max().unwrap_or(0);
    let mut out = format!("error: no version of {module} satisfies every requirement on it:\n");
    for l in lines {
        let who = match l.who.as_str() {
            "cpanfile" => "the cpanfile".to_string(),
            w if w.starts_with("the ") || w.starts_with("--") => w.to_string(),
            w => format!("required by {w}{}", l.purpose()),
        };
        out.push_str(&format!("  {:<w$}  {who}\n", show_req(&l.req)));
    }
    out
}

/// `pinned`: the cpanfile's `dist`, `url` or `git`. One release of a dist goes on @INC, so the
/// requirers can't each have their own.
pub(crate) fn not_satisfied_message(module: &str, dist: &str, version: &str, lines: &[Asked], pinned: bool) -> String {
    let mut uniq: Vec<Asked> = vec![];
    for l in lines {
        if !uniq.contains(l) {
            uniq.push(l.clone());
        }
    }
    let why = if pinned { format!("the cpanfile pins it to {dist}") } else { format!("{dist} is the only release that can be used for it") };
    format!("{}  but {why}, which has {module} {version}\n", conflict_message(module, &uniq))
}

pub(crate) fn split_distvname(d: &str) -> (String, Option<String>) {
    match d.rsplit_once('-') {
        Some((n, v)) if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => (n.to_string(), Some(v.to_string())),
        _ => (d.to_string(), None),
    }
}

/// Two releases of a dist would both go on @INC, and the first would win whatever the
/// requirements say. A stale copy of a package inside a dist counts only when no other artifact
/// or `core` meets the requirement.
pub(crate) fn check_one_release_each(artifacts: &[&Artifact], core: &HashMap<String, String>) -> Result<()> {
    let mut by_name: HashMap<String, &Artifact> = HashMap::new();
    for a in artifacts {
        let (name, _) = split_distvname(&a.distname());
        if let Some(b) = by_name.insert(name.clone(), a)
            && b.path != a.path
        {
            bail!("cpanfile.snapshot isn't written: the resolver picked two releases of {name}, {} and {}. This is a bug in caravan\n", b.distname(), a.distname());
        }
    }
    let mut merged = Requirements::default();
    let mut why: HashMap<String, Vec<Asked>> = HashMap::new();
    for a in artifacts {
        let (reqs, phases) = a.phased_requirements();
        for (m, r) in &reqs.map {
            let lines = why.entry(m.clone()).or_default();
            lines.push(Asked { req: r.clone(), who: a.distname(), phases: phases.get(m).copied().unwrap_or(0) });
            if merged.try_add(m, r).is_err() {
                bail!("{}", conflict_message(m, lines));
            }
        }
    }
    for a in artifacts {
        for (pkg, v) in a.provides() {
            let v = v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0");
            let fits = |v: &str| merged.accepts_module(pkg, crate::version::or_zero(v));
            let elsewhere = || {
                core.get(pkg).is_some_and(|c| fits(c))
                    || artifacts.iter().any(|b| b.path != a.path && b.provides().get(pkg).is_some_and(|bv| fits(bv.as_deref().unwrap_or(""))))
            };
            if !merged.accepts_module(pkg, v) && !elsewhere() {
                let lines = conflict_message(pkg, why.get(pkg).map(Vec::as_slice).unwrap_or_default());
                let lines = lines.split_once('\n').map_or("", |(_, l)| l);
                bail!("cpanfile.snapshot isn't written: {} has {pkg} {v}, which doesn't satisfy every requirement on it:\n{lines}This is a bug in caravan.\n", a.distname());
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) enum Pin {
    /// Dist-Version, and the full PAUSE path when the pin names the author
    Dist(String, Option<String>),
    /// What the build was made from: a URL, or an absolute path
    Url(String),
    /// URL, ref, and the commit when that's known
    Git(String, Option<String>, Option<String>),
}

impl Pin {
    pub(crate) fn dist(path: &str) -> Pin {
        let path = crate::dist::expand_pause_path(path);
        let info = crate::dist::DistnameInfo::new(&path);
        Pin::Dist(info.distvname, (!info.cpanid.is_empty()).then_some(path))
    }

    /// Built from a git repo, a local path or a URL outside CPAN's authors/id
    pub(crate) fn from_elsewhere(a: &Artifact) -> bool {
        a.url_archive().is_some() || a.pathname().is_empty() && (a.git().is_some() || a.has_source() || a.target().is_some_and(|t| t.contains('/')))
    }

    pub(crate) fn matches(&self, a: &Artifact) -> bool {
        match self {
            Pin::Dist(d, path) => a.url_archive().is_none() && &a.distname() == d && path.as_ref().is_none_or(|p| same_pause_path(a.pathname(), p)),
            // A url under public CPAN's authors/id/ names a PAUSE release, the same archive on any
            // mirror. Another host may serve another archive under that name, so its bytes are checked.
            Pin::Url(u) => {
                (a.built_from(u) || u.split_once("authors/id/").is_some_and(|(_, path)| !a.pathname().is_empty() && same_pause_path(a.pathname(), path) && crate::engine::url_archive_is(u, a.pathname(), a.sha256(), a.url_archive().is_some())))
                    && a.source_unchanged()
            }
            // with no commit known (an abbreviated ID, a repository that couldn't be asked) a build of the ref
            Pin::Git(g, _, Some(c)) => a.git().is_some_and(|(url, _)| url == g) && a.git_rev() == Some(c.as_str()),
            Pin::Git(g, r, None) => a.git() == Some((g.as_str(), r.as_deref())),
        }
    }
}

pub(crate) struct Resolver<'a> {
    pub(crate) repo: &'a Repository,
    pub(crate) snapshot: Option<&'a Snapshot>,
    pub(crate) core: &'a HashMap<String, String>,
    /// a requirement not in the snapshot is satisfied only by an artifact at the index's version,
    /// unless the requirement rules it out
    pub(crate) latest: bool,
    pub(crate) pins: HashMap<String, Pin>,
    pub(crate) build_opts: Vec<(String, crate::cpanfile::ModuleOptions)>,
    pub(crate) perl: &'a Perl,
    pub(crate) prefs: &'static crate::distroprefs::Prefs,
    /// install --frozen: every module comes from the snapshot
    pub(crate) frozen: bool,
    /// the artifacts the engine built or reused in this run: its pick for a module is the answer,
    /// before any other source is asked
    pub(crate) picked: Option<&'a HashSet<PathBuf>>,
    /// modules whose release the engine picks, whatever the artifact repository has
    pub(crate) deferred: HashSet<String>,
    /// module -> the snapshot's dist for it, where that dist isn't built
    pub(crate) unbuilt_pins: std::cell::RefCell<HashMap<String, crate::index::Found>>,
    pub(crate) constraints: Vec<Constraint>,
    pub(crate) picker: &'a Picker,
    pub(crate) graph: std::cell::RefCell<GraphRec>,
    /// who asks for a cpanfile requirement, where it isn't the cpanfile (`caravan run --with`)
    pub(crate) root_why: HashMap<String, String>,
    /// `caravan run --with` in a project: the project's dists
    pub(crate) held: Option<&'a crate::context::Held>,
    /// a snapshot pin stays the project's though `core` satisfies its requirement: without
    /// `requires 'perl'`, the snapshot is for the perl it was made on too
    pub(crate) keep_pins: bool,
    /// the snapshot's dists this perl's core is used in place of, each package with core's version
    pub(crate) subst: std::cell::RefCell<BTreeMap<String, BTreeMap<String, String>>>,
    /// of `subst`, the dists the last pass reached and left to core
    pub(crate) on_core: std::cell::RefCell<BTreeSet<String>>,
    /// caravan update NAME's modules: a release is taken for them though core satisfies the minimum
    pub(crate) repin: HashSet<String>,
    /// lock-test-deps: resolve the test requirements of the dists the roots need, but not those of
    /// the dists reached only that way
    pub(crate) test_edges: bool,
    /// The root requirements that are walked, when not all of them. The others (an update's
    /// minimums) only narrow, so a minimum on a test-only module doesn't make it a dependency.
    pub(crate) own_roots: Option<HashSet<String>>,
    /// with `test_edges`, module -> the dists whose tests ask for it, in the last pass
    pub(crate) test_asked: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// The last walk's nodes from here on were reached for the tests.
    pub(crate) test_from: std::cell::Cell<usize>,
}

/// Narrows a module wherever it's asked for, without asking for it: `< 3.24` when
/// HTML-Tagset-3.24 needs a newer perl than the cpanfile's `requires 'perl'` allows
#[derive(Clone, Debug)]
pub(crate) struct Constraint {
    pub(crate) module: String,
    pub(crate) req: String,
    pub(crate) why: String,
}

#[derive(Clone, Debug)]
pub(crate) struct TooNew {
    pub(crate) name: String,
    pub(crate) module: String,
    /// "" when it's not known
    pub(crate) version: String,
    pub(crate) want: String,
    /// from a dist, url, git repository or path: a `< V` can't skip it
    pub(crate) pinned: bool,
}

pub(crate) fn too_new_for_perl<'b>(artifacts: &[&'b Artifact], min: &Version) -> Vec<(&'b Artifact, String)> {
    artifacts.iter().filter_map(|a| Some((*a, artifact_perl_too_new(a, min)?))).collect()
}

pub(crate) fn artifact_perl_too_new(a: &Artifact, min: &Version) -> Option<String> {
    let want = a.requirements().get("perl")?.to_string();
    let need = Requirement::parse(&want).ok()?.minimum?;
    (&need > min).then_some(want)
}

pub(crate) struct Edge {
    pub(crate) module: String,
    /// as its requirer declared it ("0" or "" for any version)
    pub(crate) req: String,
    /// `store::phase` bits; 0 for the cpanfile's
    pub(crate) phases: u8,
    /// None: left to core
    pub(crate) to: Option<usize>,
}

impl Edge {
    pub(crate) fn test_only(&self) -> bool {
        use crate::store::phase;
        self.phases & phase::TEST != 0 && self.phases & (phase::CONFIGURE | phase::BUILD | phase::RUNTIME) == 0
    }
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub module: String,
    pub req: String,
    pub phases: u8,
    /// None: satisfied without a build (core, or installed already)
    pub to: Option<PathBuf>,
}

/// Artifacts in the order the walk first reached them, with their depth, and what each one's
/// requirements resolved to
#[derive(Default)]
pub(crate) struct GraphRec {
    pub(crate) nodes: Vec<(PathBuf, usize)>,
    pub(crate) index: HashMap<PathBuf, usize>,
    pub(crate) edges: Vec<Vec<Edge>>,
    pub(crate) roots: Vec<Edge>,
}

impl GraphRec {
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

    /// The nodes reached through runtime edges only, in walk order. An edge left to core still
    /// reaches the graph's build of the module when `provider` knows one.
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |e| e.phases & crate::store::phase::RUNTIME != 0, provider)
    }

    /// The nodes reached through what a dist needs to configure, build or run. A node outside
    /// this closure of every root is test-only.
    pub(crate) fn dependency_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |e| !e.test_only(), provider)
    }

    pub(crate) fn full_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |_| true, provider)
    }

    fn closure(&self, wanted: impl Fn(&str) -> bool, follow: impl Fn(&Edge) -> bool, mut provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        let mut target = |e: &Edge| e.to.or_else(|| provider(&e.module));
        let mut seen = vec![false; self.nodes.len()];
        let mut todo: Vec<usize> = self.roots.iter().filter(|e| wanted(&e.module)).filter_map(&mut target).collect();
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            todo.extend(self.edges[i].iter().filter(|e| follow(e)).filter_map(&mut target));
        }
        (0..self.nodes.len()).filter(|&i| seen[i]).collect()
    }

    /// Breadth first through runtime edges; those not reached come after, by path. The builds are
    /// numbered as they finished, which varies: with this order, of two dists that install the same
    /// file the same one wins each time (Carton #293).
    pub(crate) fn walk_order(&self, nodes: &[usize], mut provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        let wanted: HashSet<usize> = nodes.iter().copied().collect();
        let mut seen = vec![false; self.nodes.len()];
        let mut out = Vec::with_capacity(nodes.len());
        let mut todo: VecDeque<usize> = self.roots.iter().filter_map(|e| e.to.or_else(|| provider(&e.module))).collect();
        while let Some(i) = todo.pop_front() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            if wanted.contains(&i) {
                out.push(i);
            }
            todo.extend(self.edges[i].iter().filter(|e| e.phases & crate::store::phase::RUNTIME != 0).filter_map(|e| e.to.or_else(|| provider(&e.module))));
        }
        let mut rest: Vec<usize> = nodes.iter().copied().filter(|&i| !seen[i]).collect();
        rest.sort_by(|&a, &b| self.nodes[a].0.cmp(&self.nodes[b].0));
        out.extend(rest);
        out
    }

    /// Each after those of `nodes` it needs at run time; a cycle is cut where it closes
    pub(crate) fn runtime_order(&self, nodes: &[usize], mut provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        let pos: HashMap<usize, usize> = nodes.iter().enumerate().map(|(k, &i)| (i, k)).collect();
        let deps: Vec<Vec<usize>> = nodes
            .iter()
            .map(|&i| self.edges[i].iter().filter(|e| e.phases & crate::store::phase::RUNTIME != 0).filter_map(|e| e.to.or_else(|| provider(&e.module))).filter_map(|d| pos.get(&d).copied()).collect())
            .collect();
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

pub(crate) struct ResolvedGraph {
    pub(crate) repo: std::rc::Rc<Repository>,
    pub(crate) rec: GraphRec,
}

impl ResolvedGraph {
    pub(crate) fn artifact(&self, i: usize) -> &Artifact {
        self.repo.by_path(&self.rec.nodes[i].0).expect("the resolver found it in the artifact repository")
    }

    pub(crate) fn artifacts(&self) -> impl Iterator<Item = (&Artifact, usize)> {
        (0..self.rec.nodes.len()).map(|i| (self.artifact(i), self.rec.nodes[i].1))
    }

    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        self.rec.nodes.iter().map(|(p, _)| p.clone()).collect()
    }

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

    /// (node, depth, the phases of the requirement that reached it, 0 for a start). Each dist
    /// shows once, and a start isn't repeated under another.
    pub(crate) fn tree_lines(&self, starts: &[usize]) -> Vec<(usize, usize, u8)> {
        let mut seen: HashSet<usize> = starts.iter().copied().collect();
        let mut out = vec![];
        for &s in starts {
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

    pub(crate) fn root_nodes(&self) -> Vec<usize> {
        let mut seen = HashSet::new();
        self.rec.roots.iter().filter_map(|e| e.to).filter(|i| seen.insert(*i)).collect()
    }

    pub(crate) fn find(&self, module: &str) -> Option<usize> {
        (0..self.rec.nodes.len()).find(|&i| self.artifact(i).provides_pkg(module))
    }

    /// What goes on @INC and into local/. Configure/build-only dependencies stay in the artifact
    /// repository and the snapshot.
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.runtime_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    pub(crate) fn dependency_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.dependency_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    pub(crate) fn full_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.full_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    fn provider(&self) -> impl FnMut(&str) -> Option<usize> + '_ {
        let rec = &self.rec;
        let mut by_pkg: Option<HashMap<&str, usize>> = None;
        move |module: &str| {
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
        }
    }
}

/// `dist` is the snapshot's, when it fits; `root` is every requirement merged so far
pub(crate) struct Query<'q, 'a> {
    pub(crate) module: &'q str,
    pub(crate) dist: Option<&'a SnapshotDist>,
    pub(crate) pin: Option<&'q Pin>,
    pub(crate) root: &'q Requirements,
}

pub(crate) type FoundCb<'b> = dyn FnMut(&Artifact, usize) + 'b;
pub(crate) type MissingCb<'b> = dyn FnMut(&str, &str, usize) + 'b;
/// module -> the merged requirement an earlier pass ended with, and who asked for it
type Carried = BTreeMap<String, (String, Vec<Asked>)>;

impl<'a> Resolver<'a> {
    /// Resolve to a fixpoint. The walk is greedy, so a dist reached later can rule out a pick.
    /// Then it runs again with the merged requirement in from the start, as Carmel carries its root
    /// requirements over. `found` and `missing` hear only the last pass.
    pub(crate) fn resolve(&self, root: &mut Requirements, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        let mut carried = Carried::new();
        for round in 0.. {
            *self.graph.borrow_mut() = GraphRec::default();
            self.unbuilt_pins.borrow_mut().clear();
            self.on_core.borrow_mut().clear();
            self.test_asked.borrow_mut().clear();
            let mut work = Worklist::default();
            let mut picks: Vec<(PathBuf, usize)> = vec![];
            let mut absent: Vec<(String, String, usize)> = vec![];
            self.walk(&mut work, root, &carried, &mut |a, d| picks.push((a.path.clone(), d)), &mut |m, v, d| absent.push((m.to_string(), v.to_string(), d)))?;
            let r = &work.wanted;
            // core's versions that a final requirement rules out: walk again with the snapshot's pin
            let ruled_out: Vec<String> = {
                let subst = self.subst.borrow();
                self.on_core.borrow().iter().filter(|d| subst.get(*d).is_some_and(|pkgs| pkgs.iter().any(|(p, v)| !r.accepts_module(p, crate::version::or_zero(v))))).cloned().collect()
            };
            if !ruled_out.is_empty() {
                crate::trace::mark(|| format!("resolver: core ruled out for {ruled_out:?}, walking again"));
                let mut subst = self.subst.borrow_mut();
                for d in &ruled_out {
                    subst.remove(d);
                }
                continue;
            }
            // lock-test-deps: a module left to core, that a test requirement then took a dist for, is a
            // dependency, and its own tests count. Without another walk, the next install would find it
            // pinned and pin what its tests need only then.
            if self.test_edges {
                let promoted: Vec<(String, (String, Vec<Asked>))> = {
                    let g = self.graph.borrow();
                    let from = self.test_from.get();
                    let for_tests = |m: &str| (from..g.nodes.len()).any(|i| self.repo.by_path(&g.nodes[i].0).is_some_and(|a| a.provides_pkg(m)));
                    let mut seen = HashSet::new();
                    g.roots
                        .iter()
                        .chain(g.edges.iter().take(from).flatten())
                        .filter(|e| e.to.is_none() && !e.test_only() && seen.insert(e.module.as_str()) && for_tests(&e.module))
                        .filter_map(|e| {
                            let want = r.get(&e.module)?.to_string();
                            (carried.get(&e.module).is_none_or(|(s, _)| s != &want)).then(|| (e.module.clone(), (want, work.why(&e.module))))
                        })
                        .collect()
                };
                if !promoted.is_empty() {
                    crate::trace::mark(|| format!("resolver: {:?} left to core, then taken for a test requirement; walking again", promoted.iter().map(|(m, _)| m).collect::<Vec<_>>()));
                    carried.extend(promoted);
                    continue;
                }
            }
            let mut tighter = vec![];
            let mut stuck = vec![];
            // None: core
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
                    // a stale copy of a package the walk took from another dist or from core isn't this pick's
                    // to meet; taken from another release of this dist, it is
                    let ts = targets.get(pkg).map_or(&[][..], Vec::as_slice);
                    if node.is_none() || !(ts.contains(&node) || ts.iter().flatten().any(|&t| self.same_dist(t, a))) {
                        continue;
                    }
                    let want = r.get(pkg).unwrap_or("0").to_string();
                    let lines = work.why(pkg);
                    if carried.get(pkg).is_some_and(|(s, _)| s == &want) {
                        stuck.push(self.held_hint(pkg, not_satisfied_message(pkg, &a.distname(), v, &lines, self.pin_for(pkg).is_some()), &lines));
                    } else {
                        tighter.push((pkg.clone(), (want, lines)));
                    }
                }
            }
            if !stuck.is_empty() || (!tighter.is_empty() && round >= 16) {
                stuck.extend(tighter.iter().filter_map(|(pkg, (_, lines))| {
                    let (p, _) = picks.iter().find(|(p, _)| self.repo.by_path(p).is_some_and(|a| a.provides_pkg(pkg)))?;
                    let a = self.repo.by_path(p)?;
                    Some(self.held_hint(pkg, not_satisfied_message(pkg, &a.distname(), &a.version_str_for(pkg), lines, self.pin_for(pkg).is_some()), lines))
                }));
                bail!("{}", stuck.concat());
            }
            if tighter.is_empty() {
                *root = work.wanted;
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
            crate::trace::mark(|| format!("resolver: picks ruled out later, queued again with {:?}", tighter.iter().map(|(m, (v, _))| format!("{m} {v}")).collect::<Vec<_>>()));
            carried.extend(tighter);
        }
        unreachable!()
    }

    /// One pass. A build's own requirements go ahead of everything queued: a depth-first walk, the
    /// order Carmel prints and merges in (which requirement a conflict names first).
    fn walk(&self, work: &mut Worklist, root: &Requirements, carried: &Carried, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        work.wanted = root.clone();
        for (m, v) in &root.map {
            work.why.entry(m.clone()).or_default().push(Asked::new(v, self.root_why.get(m).map_or("cpanfile", String::as_str)));
        }
        for c in &self.constraints {
            let lines = work.why.entry(c.module.clone()).or_default();
            lines.push(Asked::new(&c.req, &c.why));
            if work.wanted.try_add(&c.module, &c.req).is_err() {
                bail!("{}", self.held_hint(&c.module, conflict_message(&c.module, lines), lines));
            }
        }
        // from an earlier pass: who asked, so a conflict names them, not what's carried
        for (m, (req, from)) in carried {
            let lines = work.why.entry(m.clone()).or_default();
            for l in from {
                if !lines.contains(l) {
                    lines.push(l.clone());
                }
            }
            if work.wanted.try_add(m, req).is_err() {
                bail!("{}", self.held_hint(m, conflict_message(m, lines), lines));
            }
        }
        work.queue.extend(root.map.iter().filter(|(m, _)| self.own_roots.as_ref().is_none_or(|own| own.contains(*m))).map(|(m, v)| Item { parent: None, module: m.clone(), req: v.clone(), phases: 0, depth: 0 }));
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut tests_queued = !self.test_edges;
        let mut stage_tests = false;
        loop {
            let Some(Item { parent, module, req, phases, depth }) = work.queue.pop_front() else {
                if std::mem::replace(&mut tests_queued, true) {
                    break;
                }
                self.queue_test_requirements(work)?;
                stage_tests = true;
                continue;
            };
            if module == "perl" {
                continue;
            }
            let module = module.as_str();
            let mut want = work.wanted.get(module).unwrap_or("0").to_string();
            let dist = self.find_in_snapshot(module, &work.wanted);
            if !self.should_handle(module, &want, dist) {
                self.add_edge(parent, Edge { module: module.to_string(), req, phases, to: None });
                continue;
            }
            if let Some(d) = dist
                && self.subst.borrow().get(&d.name).and_then(|pkgs| pkgs.get(module)).is_some_and(|v| Requirement::parse(&want).is_ok_and(|r| r.accepts_str(crate::version::or_zero(v))))
            {
                self.on_core.borrow_mut().insert(d.name.clone());
                self.add_edge(parent, Edge { module: module.to_string(), req, phases, to: None });
                continue;
            }
            let pin = self.pin_for(module);
            if self.frozen && dist.is_none() && self.snapshot.is_some() {
                let by = work.why.get(module).and_then(|w| w.last()).map_or_else(|| "the cpanfile".to_string(), Asked::by);
                // a core module this perl has too old (Carton #125): the snapshot records no core modules
                if let Some(core_v) = self.core.get(module) {
                    let core_v = crate::version::or_zero(core_v);
                    bail!(
                        "{module} {} (required by {by}) isn't in cpanfile.snapshot, which doesn't record core modules, and this perl's core has {module} {core_v}: an older perl than the snapshot was made with? It can't be installed with --frozen. Install without --frozen to add it to the snapshot\n",
                        show_req(&want)
                    );
                }
                if let Some(d) = self.snapshot.and_then(|s| s.find_module(module)) {
                    let pinned = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into());
                    let fails = work.why(module).into_iter().find(|l| !crate::engine::satisfy_version(&pinned, &l.req));
                    let msg = match fails {
                        Some(l) => {
                            // a range no release fits: installing without --frozen can't help either (None: CPAN's
                            // history couldn't be had, and it may)
                            if crate::cooldown::any_release_in_range(&crate::http::Http::new(), module, Some(&want)) == Some(false) {
                                let all = if show_req(&want) == show_req(&l.req) { String::new() } else { format!(" (with the other requirements on it, {})", show_req(&want)) };
                                bail!(
                                    "cpanfile.snapshot pins {}, and {} needs {module} {}{all}, which no release of {module} satisfies: change the requirement\n",
                                    d.name,
                                    l.by(),
                                    show_req(&l.req)
                                );
                            }
                            format!("cpanfile.snapshot pins {}, and {} needs {module} {}", d.name, l.by(), show_req(&l.req))
                        }
                        None => format!("cpanfile.snapshot pins {}, which isn't the build the cpanfile asks for", d.name),
                    };
                    bail!("{msg}, so it can't be installed with --frozen. Run `caravan install` without --frozen to update the snapshot, and commit it\n");
                }
                // a dist's prereqs can depend on the OS or perl (dynamic_config)
                let hint = if by == "the cpanfile" { "" } else { ". If the snapshot was written on another OS or perl, a dist can need other modules here: run `caravan install` once on this one, and commit what it adds" };
                if stage_tests {
                    let tests = if work.why.get(module).and_then(|w| w.last()).is_some_and(|l| l.phases == crate::store::phase::TEST) { "'s tests" } else { ", for a dependency's tests" };
                    bail!("{module} (required by {by}{tests}) isn't in cpanfile.snapshot, so caravan test-deps --frozen can't run the suite{hint}\n");
                }
                bail!("{module} (required by {by}) isn't in cpanfile.snapshot, so it can't be installed with --frozen. Run `caravan install` without --frozen to add it, and commit the snapshot{hint}\n");
            }
            let q = Query { module, dist, pin, root: &work.wanted };
            let Some(a) = self.picker.build(self, &q) else {
                if let Some(d) = dist {
                    want = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                }
                missing(module, &want, depth);
                continue;
            };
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
            self.add_edge(parent, Edge { module: module.to_string(), req, phases, to: Some(node) });
            if !seen.insert(a.path.clone()) {
                continue;
            }
            found(a, depth);
            let (areqs, aphases) = a.phased_requirements();
            let who = a.distname();
            for (m, new) in &areqs.map {
                let phases = aphases.get(m).copied().unwrap_or(0);
                work.ask(m, new, &who, phases).map_err(|_| {
                    let mut lines = work.why(m);
                    lines.push(Asked { req: new.clone(), who: who.clone(), phases });
                    anyhow!("{}", self.held_hint(m, conflict_message(m, &lines), &lines))
                })?;
            }
            for (m, r) in areqs.map.into_iter().rev() {
                let phases = aphases.get(&m).copied().unwrap_or(0);
                work.queue.push_front(Item { parent: Some(node), module: m, req: r, phases, depth: depth + 1 });
            }
        }
        Ok(())
    }

    fn queue_test_requirements(&self, work: &mut Worklist) -> Result<()> {
        let nodes: Vec<(PathBuf, usize)> = self.graph.borrow().nodes.clone();
        self.test_from.set(nodes.len());
        for (i, (path, depth)) in nodes.iter().enumerate() {
            let Some(a) = self.repo.by_path(path) else { continue };
            let who = a.distname();
            for (m, new) in a.test_requirements().map {
                let phases = crate::store::phase::TEST;
                work.ask(&m, &new, &who, phases).map_err(|_| {
                    let mut lines = work.why(&m);
                    lines.push(Asked { req: new.clone(), who: who.clone(), phases });
                    anyhow!("{}", self.held_hint(&m, conflict_message(&m, &lines), &lines))
                })?;
                self.test_asked.borrow_mut().entry(m.clone()).or_default().push(who.clone());
                work.queue.push_back(Item { parent: Some(i), module: m, req: new, phases, depth: depth + 1 });
            }
        }
        Ok(())
    }

    fn same_dist(&self, i: usize, a: &Artifact) -> bool {
        let g = self.graph.borrow();
        self.repo.by_path(&g.nodes[i].0).is_some_and(|b| b.package() == a.package())
    }

    fn add_edge(&self, parent: Option<usize>, e: Edge) {
        let mut g = self.graph.borrow_mut();
        match parent {
            Some(p) => g.edges[p].push(e),
            None => g.roots.push(e),
        }
    }

    /// A build from another source than the cpanfile's doesn't count, even the snapshot's
    pub(crate) fn usable(&self, a: &Artifact, pin: Option<&Pin>) -> bool {
        self.build_ok(a)
            && self.held_release(&a.distname())
            && match pin {
                Some(p) => p.matches(a),
                None => !Pin::from_elsewhere(a),
            }
    }

    pub(crate) fn held_hint(&self, module: &str, msg: String, lines: &[Asked]) -> String {
        match self.held {
            Some(h) if lines.iter().any(|l| h.is_snapshot(&l.who)) => format!("{msg}{}\n", h.hint.replace("{module}", module)),
            // only lock-test-deps puts a dependency's tests among the requirers
            _ if self.test_edges && lines.iter().any(|l| l.phases == crate::store::phase::TEST) => {
                format!("{msg}lock-test-deps = true pins what the dependencies' tests need, at one version of each module: the tests' requirement on {module} counts like any other.\n")
            }
            _ => msg,
        }
    }

    /// Only the project's own release of a dist it holds (`caravan run --with`); a release named
    /// without a version holds nothing by name
    fn held_release(&self, distvname: &str) -> bool {
        self.held.is_none_or(|h| h.dists.get(&crate::dist::name_of(distvname)).is_none_or(|v| v == distvname || split_distvname(v).1.is_none()))
    }

    /// A package the project holds is its dist's to provide (`caravan run --with`): another dist's
    /// copy doesn't count (Types-Serialiser's JSON::PP::Boolean 1.01, with JSON-PP-4.19's pinned)
    pub(crate) fn accepts(&self, root: &Requirements, module: &str, distvname: &str, provides: &BTreeMap<String, Option<String>>) -> bool {
        let Some(held) = self.held else { return accepts_all(root, provides) };
        let dist = crate::dist::name_of(distvname);
        let ours = held.dists.get(&dist).is_some_and(|v| v == distvname);
        if !ours && held.packages.contains_key(module) {
            return false;
        }
        provides.iter().all(|(pkg, v)| held.packages.get(pkg).is_some_and(|h| h != &dist) || root.accepts_module(pkg, v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")))
    }

    /// Whether it's the project's to provide, not core's
    pub(crate) fn should_handle(&self, module: &str, want: &str, dist: Option<&SnapshotDist>) -> bool {
        let Some(core_v) = self.core.get(module) else { return true };
        let core_v = crate::version::or_zero(core_v);
        if !Requirement::parse(want).map(|r| r.accepts_str(core_v)).unwrap_or(false) {
            return true;
        }
        match dist {
            Some(_) if self.keep_pins => true,
            Some(d) => {
                let dv = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                Version::parse(&dv).unwrap_or_else(Version::zero) > Version::parse(core_v).unwrap_or_else(Version::zero)
            }
            None => self.repin.contains(module),
        }
    }

    /// Made with the cpanfile's options and the distroprefs document that apply to it, or with
    /// none when none do
    pub(crate) fn build_ok(&self, a: &Artifact) -> bool {
        let opts = self.build_opts.iter().find(|(m, _)| a.provides().contains_key(m) || crate::module_name::to_dist(m) == crate::module_name::to_dist(a.package())).map(|(_, o)| o);
        let pref = self.prefs.for_pathname(Some(a.pathname()), self.perl);
        a.build_key() == crate::distroprefs::build_key(opts, pref.as_deref()).as_deref()
    }

    /// A module's own pin, or that of a pinned build that provides it, so another package of a
    /// pinned dist comes from that build. `dist` pins go first: a `url` or `git` pin needs the
    /// package index, which reads every artifact in the repository.
    pub(crate) fn pin_for(&self, module: &str) -> Option<&Pin> {
        self.pins.get(module).or_else(|| {
            self.pins.values().filter(|p| matches!(p, Pin::Dist(..))).find(|p| {
                let Pin::Dist(d, _) = p else { return false };
                self.repo.by_distname(d).any(|a| a.provides_pkg(module) && p.matches(a))
            })
        }).or_else(|| self.pins.values().filter(|p| !matches!(p, Pin::Dist(..))).find(|p| self.repo.list(module).into_iter().any(|a| p.matches(a))))
    }

    pub(crate) fn find_in_snapshot(&self, module: &str, root: &Requirements) -> Option<&'a SnapshotDist> {
        let snapshot = self.snapshot?;
        // a package the project holds: its dist, not an extra's that declares it too
        let held = self.held.and_then(|h| h.dists.get(h.packages.get(module)?)).and_then(|v| snapshot.dists.iter().find(|d| &d.name == v && d.provides.contains_key(module)));
        let d = held.or_else(|| snapshot.find_module(module))?;
        match self.pin_for(module) {
            Some(Pin::Dist(dv, path)) if dv != &d.name || path.as_ref().is_some_and(|p| !same_pause_path(&d.pathname, p)) => return None,
            // the snapshot's commit isn't the one the project builds now (`caravan update` of it)
            Some(Pin::Git(_, _, Some(c))) if d.git.as_ref().is_some_and(|g| &g.rev != c) => return None,
            // --frozen has only the snapshot to go by: a dist with no PAUSE path is taken as the pin's,
            // built or not, so a new artifact repository builds it from there
            Some(Pin::Url(_) | Pin::Git(..)) if self.frozen && d.pathname.is_empty() => {}
            Some(p @ (Pin::Url(_) | Pin::Git(..))) if self.repo.find_dist_where(module, &d.name, |a| p.matches(a)).is_none() => return None,
            _ => {}
        }
        self.accepts(root, module, &d.name, &d.provides).then_some(d)
    }
}

/// Either may be written short (AUTHOR/Foo-1.0.tar.gz) or in full (A/AU/AUTHOR/Foo-1.0.tar.gz)
pub(crate) fn same_pause_path(a: &str, b: &str) -> bool {
    a == b || crate::dist::expand_pause_path(a) == crate::dist::expand_pause_path(b)
}

pub(crate) fn accepts_all(reqs: &Requirements, provides: &BTreeMap<String, Option<String>>) -> bool {
    provides.iter().all(|(pkg, v)| reqs.accepts_module(pkg, v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")))
}

#[cfg(test)]
mod resolver_tests {
    use super::*;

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
            let dir = std::env::temp_dir().join(format!("caravan-resolver-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let perl = Perl { path: "/usr/bin/perl".into(), version: "5.036000".into(), archname: "test-arch".into(), config: HashMap::new(), inc: vec![] };
            Fixture { dir, perl }
        }

        /// "" for an undef version
        fn artifact(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)]) {
            self.artifact_with_tests(distvname, provides, runtime, build, &[]);
        }

        fn artifact_with_tests(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)], test: &[(&str, &str)]) {
            let d = self.dir.join("AUTHOR").join(distvname);
            std::fs::create_dir_all(d.join("blib/meta")).unwrap();
            let (name, _) = distvname.rsplit_once('-').unwrap();
            let provides: serde_json::Map<String, serde_json::Value> = provides
                .iter()
                .map(|(p, v)| (p.to_string(), if v.is_empty() { serde_json::json!({}) } else { serde_json::json!({ "version": v }) }))
                .collect();
            let install = serde_json::json!({ "name": crate::module_name::from_dist(name), "pathname": format!("A/AU/AUTHOR/{distvname}.tar.gz"), "provides": provides });
            std::fs::write(d.join(crate::store::INSTALL_JSON), install.to_string()).unwrap();
            let reqs = |r: &[(&str, &str)]| -> serde_json::Value { r.iter().map(|(m, v)| (m.to_string(), serde_json::Value::String(v.to_string()))).collect::<serde_json::Map<_, _>>().into() };
            let meta = serde_json::json!({
                "name": name, "version": distvname.rsplit_once('-').unwrap().1, "dynamic_config": 0,
                "meta-spec": { "version": 2 },
                "prereqs": { "runtime": { "requires": reqs(runtime) }, "build": { "requires": reqs(build) }, "test": { "requires": reqs(test) } },
            });
            std::fs::write(d.join("blib/meta/MYMETA.json"), meta.to_string()).unwrap();
        }

        fn repo(&self) -> Repository {
            Repository::load(&self.dir, &crate::settings::Settings::env())
        }
    }

    fn resolver<'a>(f: &'a Fixture, repo: &'a Repository, snapshot: Option<&'a Snapshot>, core: &'a HashMap<String, String>) -> Resolver<'a> {
        Resolver {
            repo,

            snapshot,
            core,
            perl: &f.perl,
            prefs: crate::distroprefs::for_project(None, None, &crate::settings::Settings::env()),
            latest: false,
            pins: HashMap::new(),
            build_opts: vec![],
            frozen: false,
            picked: None,
            deferred: HashSet::new(),
            unbuilt_pins: Default::default(),
            constraints: vec![],
            picker: Picker::builds(),
            graph: Default::default(),
            root_why: HashMap::new(),
            held: None,
            keep_pins: false,
            subst: Default::default(),
            on_core: Default::default(),
            repin: HashSet::new(),
            test_edges: false,
            own_roots: None,
            test_asked: Default::default(),
            test_from: Default::default(),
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

    #[test]
    fn worklist_merge() {
        let mut w = Worklist::default();
        assert!(!w.want("Foo", None));
        assert_eq!(w.merged("Foo"), None);
        assert!(!w.want("Foo", Some("0")));
        assert!(w.want("Foo", Some("1.0")));
        assert!(!w.want("Foo", Some("0.5")), "already wanted");
        assert!(w.want("Foo", Some("< 3")));
        assert_eq!(w.merged("Foo").as_deref(), Some(">= 1.0, < 3"));
        assert!(!w.want("Foo", Some("== 5")), "a conflict isn't merged");
        assert!(!w.want("Foo", Some("not a version")));
        assert_eq!(w.merged("Foo").as_deref(), Some(">= 1.0, < 3"));
        w.choose("Foo", "2.0".into());
        assert!(!w.stale("Foo"));
        assert!(w.want("Foo", Some("< 2")));
        assert!(w.stale("Foo"));
        w.requeue("Foo");
        assert!(!w.stale("Foo"));
        assert!(w.ask("Foo", "== 9", "Bar-1.0", 0).is_err());
        assert!(w.ask("Foo", "1.5", "Bar-1.0", 0).is_ok());
        assert_eq!(w.why("Foo"), vec![Asked::new("1.5", "Bar-1.0")]);
    }

    /// The order Carmel walks in, which its `Using` lines and tree depths follow
    #[test]
    fn queue_keeps_depth_first_order() {
        let f = Fixture::new("order");
        f.artifact("A-1.0", &[("A", "1.0")], &[("C", "0"), ("D", "0")], &[]);
        f.artifact("B-1.0", &[("B", "1.0")], &[("E", "0")], &[]);
        f.artifact("C-1.0", &[("C", "1.0")], &[("E", "0"), ("F", "0")], &[]);
        for d in ["D", "E", "F"] {
            f.artifact(&format!("{d}-1.0"), &[(d, "1.0")], &[], &[]);
        }
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let mut root = reqs(&[("A", "0"), ("B", "0")]);
        let mut found = vec![];
        r.resolve(&mut root, &mut |a, d| found.push((a.distname(), d)), &mut |_, _, _| {}).unwrap();
        let want = [("A-1.0", 0), ("C-1.0", 1), ("E-1.0", 2), ("F-1.0", 2), ("D-1.0", 1), ("B-1.0", 0)];
        assert_eq!(found, want.map(|(d, n)| (d.to_string(), n)));
        let g = r.graph.borrow();
        assert_eq!(g.nodes.iter().map(|(_, d)| *d).collect::<Vec<_>>(), vec![0, 1, 2, 2, 1, 0]);
        assert_eq!(g.edges[5].iter().map(|e| e.to).collect::<Vec<_>>(), vec![Some(2)]);
    }

    #[test]
    fn test_edges_after_the_walk() {
        let f = Fixture::new("test-edges");
        f.artifact_with_tests("A-1.0", &[("A", "1.0")], &[("C", "0")], &[], &[("T", "0"), ("C", "0")]);
        f.artifact_with_tests("B-1.0", &[("B", "1.0")], &[], &[("D", "0")], &[("T", "0")]);
        f.artifact("C-1.0", &[("C", "1.0")], &[], &[]);
        f.artifact("D-1.0", &[("D", "1.0")], &[], &[]);
        f.artifact_with_tests("T-1.0", &[("T", "1.0")], &[("U", "0")], &[], &[("V", "0")]);
        f.artifact("U-1.0", &[("U", "1.0")], &[], &[]);
        f.artifact("V-1.0", &[("V", "1.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let plain = run(&resolver(&f, &repo, None, &core), &[("A", "0"), ("B", "0")]).unwrap().0;
        assert_eq!(plain, ["A-1.0", "C-1.0", "B-1.0", "D-1.0"]);
        let mut r = resolver(&f, &repo, None, &core);
        r.test_edges = true;
        let found = run(&r, &[("A", "0"), ("B", "0")]).unwrap().0;
        assert_eq!(found, ["A-1.0", "C-1.0", "B-1.0", "D-1.0", "T-1.0", "U-1.0"], "the walk's order, then the tests'; not V, which T's own tests ask for");
        assert_eq!(r.test_asked.borrow().get("T"), Some(&vec!["A-1.0".to_string(), "B-1.0".to_string()]));
        let g = r.graph.borrow();
        let name = |i: usize| g.nodes[i].0.file_name().unwrap().to_string_lossy().into_owned();
        let names = |v: Vec<usize>| v.into_iter().map(name).collect::<Vec<_>>();
        assert_eq!(names(g.dependency_closure(|_| true, |_| None)), ["A-1.0", "C-1.0", "B-1.0", "D-1.0"], "T and U are test-only");
        assert_eq!(names(g.runtime_closure(|_| true, |_| None)), ["A-1.0", "C-1.0", "B-1.0"], "a test edge isn't a runtime one, nor a build one");
        assert_eq!(g.edges[0].iter().map(|e| (e.module.as_str(), e.test_only())).collect::<Vec<_>>(), [("C", false), ("C", true), ("T", true)]);
    }

    #[test]
    fn test_edge_cycle() {
        let f = Fixture::new("test-cycle");
        f.artifact_with_tests("A-1.0", &[("A", "1.0")], &[], &[], &[("B", "0")]);
        f.artifact("B-1.0", &[("B", "1.0")], &[("A", "0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let mut r = resolver(&f, &repo, None, &core);
        r.test_edges = true;
        assert_eq!(run(&r, &[("A", "0")]).unwrap().0, ["A-1.0", "B-1.0"]);
        let g = r.graph.borrow();
        assert_eq!(g.dependency_closure(|_| true, |_| None), [0]);
        assert_eq!(g.edges[1].iter().map(|e| e.to).collect::<Vec<_>>(), [Some(0)], "B's requirement is an edge back to A");
    }

    #[test]
    fn test_requirement_tightens_a_pick() {
        let f = Fixture::new("test-tighten");
        f.artifact_with_tests("App-1.0", &[("App", "1.0")], &[("Lib", "< 3")], &[], &[("Lib", "2.0")]);
        f.artifact("Lib-1.0", &[("Lib", "1.0")], &[], &[]);
        f.artifact("Lib-2.0", &[("Lib", "2.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Lib-1.0", &[("Lib", "1.0")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap().0, ["App-1.0", "Lib-1.0"], "without test edges, the pin");
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.test_edges = true;
        assert_eq!(run(&r, &[("App", "0")]).unwrap().0, ["App-1.0", "Lib-2.0"], "with them, the release that fits the tests too");
        assert_eq!(r.graph.borrow().nodes.len(), 2, "one release of Lib");

        f.artifact_with_tests("Old-1.0", &[("Old", "1.0")], &[("Lib", "< 2")], &[], &[]);
        let repo = f.repo();
        let mut r = resolver(&f, &repo, None, &core);
        r.test_edges = true;
        let e = run(&r, &[("App", "0"), ("Old", "0")]).unwrap_err().to_string();
        assert!(e.starts_with("error: no version of Lib satisfies every requirement on it:\n"), "{e}");
        assert!(e.contains("required by App-1.0 to test\n"), "{e}");
        assert!(e.contains("lock-test-deps = true"), "{e}");
    }

    /// The dist taken for A's tests serves A too, so its own test requirements are pinned in the same walk
    #[test]
    fn test_requirement_promotes_core() {
        let f = Fixture::new("test-core");
        f.artifact_with_tests("A-1.0", &[("A", "1.0")], &[("M", "0")], &[], &[("M", "2.0")]);
        f.artifact_with_tests("M-2.0", &[("M", "2.0")], &[], &[], &[("T", "0")]);
        f.artifact("T-1.0", &[("T", "1.0")], &[], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("M".to_string(), "1.0".to_string())].into();
        assert_eq!(run(&resolver(&f, &repo, None, &core), &[("A", "0")]).unwrap().0, ["A-1.0"], "without test edges, core's M");
        let mut r = resolver(&f, &repo, None, &core);
        r.test_edges = true;
        assert_eq!(run(&r, &[("A", "0")]).unwrap().0, ["A-1.0", "M-2.0", "T-1.0"], "M's own test requirement is pinned");
        let g = r.graph.borrow();
        assert_eq!(g.dependency_closure(|_| true, |_| None), [0, 1], "M is a dependency, T test-only");
        drop(g);
        let snap = snapshot(&[("A-1.0", &[("A", "1.0")]), ("M-2.0", &[("M", "2.0")]), ("T-1.0", &[("T", "1.0")])]);
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.test_edges = true;
        assert_eq!(run(&r, &[("A", "0")]).unwrap().0, ["A-1.0", "M-2.0", "T-1.0"]);
    }

    #[test]
    fn other_roots_only_narrow() {
        let f = Fixture::new("own-roots");
        f.artifact_with_tests("App-1.0", &[("App", "1.0")], &[], &[], &[("T", "0")]);
        f.artifact("T-1.0", &[("T", "1.0")], &[], &[]);
        f.artifact("T-2.0", &[("T", "2.0")], &[], &[]);
        f.artifact("Gone-1.0", &[("Gone", "1.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("T-1.0", &[("T", "1.0")])]);
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.test_edges = true;
        r.own_roots = Some(["App".to_string()].into());
        assert_eq!(run(&r, &[("App", "0"), ("T", "2.0"), ("Gone", "1.0")]).unwrap().0, ["App-1.0", "T-2.0"]);
        let g = r.graph.borrow();
        assert_eq!(g.roots.len(), 1, "only the cpanfile's requirement is a root");
        assert_eq!(g.dependency_closure(|_| true, |_| None), [0], "T stays test-only");
    }

    /// The newest build that fits serves both, not a missing URI::Escape that the engine then takes 5.40 for
    #[test]
    fn latest_ruled_out_by_another_package_of_its_dist() {
        let f = Fixture::new("sibling");
        f.artifact("URI-5.39", &[("URI", "5.39"), ("URI::Escape", "5.39")], &[], &[]);
        f.artifact("URI-5.40", &[("URI", "5.40"), ("URI::Escape", "5.40")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("URI-5.40", &[("URI", "5.40"), ("URI::Escape", "5.40")])]);
        let picker = Picker::from_options(&crate::options::Options { mirrors: vec!["https://mirror.example".into()], ..Default::default() }, PathBuf::new());
        picker.set_index("https://mirror.example", crate::index::PackagesIndex::from_entries(["URI", "URI::Escape"].map(|p| (p.to_string(), "5.40".to_string(), "A/AU/AUTHOR/URI-5.40.tar.gz".to_string()))));
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.picker = &picker;
        r.latest = true;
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
        let r = resolver(&f, &repo, None, &core);
        assert_eq!(run(&r, &[("Foo", "3.0")]).unwrap(), (vec![], vec![("Foo".into(), "3.0".into())]));
    }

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
        let g = r.graph.borrow();
        assert_eq!(g.roots.iter().map(|e| (e.module.as_str(), g.nodes[e.to.unwrap()].0.file_name().unwrap().to_str().unwrap())).collect::<Vec<_>>(), vec![("Cookie", "Cookie-1.0"), ("Uri", "Uri-1.6")]);
        assert_eq!(g.edges[0].len(), 1);
        assert_eq!(g.edges[0][0].to, g.roots[1].to);
    }

    #[test]
    fn conflict_names_the_requirer() {
        let f = Fixture::new("conflict");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[("Digest", "5.45")], &[]);
        f.artifact("Digest-4.0", &[("Digest", "4.0")], &[], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let r = resolver(&f, &repo, None, &core);
        let e = run(&r, &[("Path", "0"), ("Digest", "< 5")]).unwrap_err().to_string();
        assert!(e.contains("no version of Digest satisfies every requirement on it") && e.contains("< 5      the cpanfile") && e.contains(">= 5.45  required by Path-1.0"), "{e}");
        let f = Fixture::new("conflict-build");
        f.artifact("Path-1.0", &[("Path", "1.0")], &[], &[("Digest", "5.45")]);
        let repo = f.repo();
        let r = resolver(&f, &repo, None, &core);
        assert!(run(&r, &[("Path", "0"), ("Digest", "< 5")]).is_err());
    }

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
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        assert_eq!(run(&r, &[]).unwrap().0, Vec::<String>::new());
        let mut r = resolver(&f, &repo, None, &core);
        r.constraints = vec![Constraint { module: "Foo".into(), req: "< 2.0".into(), why: "the test".into() }];
        let e = run(&r, &[("Foo", "2.0")]).unwrap_err().to_string();
        assert!(e.contains("no version of Foo satisfies every requirement") && e.contains("the test"), "{e}");
    }

    #[test]
    fn core_rule() {
        let f = Fixture::new("core");
        f.artifact("Tiny-0.056", &[("Tiny", "0.056")], &[], &[]);
        f.artifact("Tiny-0.078", &[("Tiny", "0.078")], &[], &[]);
        f.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        let repo = f.repo();
        let core: HashMap<String, String> = [("Tiny".to_string(), "0.076".to_string())].into();
        let found = |snap: Option<&Snapshot>, root: &[(&str, &str)]| run(&resolver(&f, &repo, snap, &core), root).unwrap().0;
        assert_eq!(found(None, &[("App", "0")]), vec!["App-1.0"]);
        assert_eq!(found(None, &[("App", "0"), ("Tiny", "0.077")]), vec!["App-1.0", "Tiny-0.078"]);
        let newer = snapshot(&[("Tiny-0.078", &[("Tiny", "0.078")])]);
        assert_eq!(found(Some(&newer), &[("App", "0")]), vec!["App-1.0", "Tiny-0.078"]);
        let older = snapshot(&[("Tiny-0.056", &[("Tiny", "0.056")])]);
        assert_eq!(found(Some(&older), &[("App", "0")]), vec!["App-1.0"]);
        let same = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        assert_eq!(found(Some(&same), &[("App", "0")]), vec!["App-1.0"]);
        assert_eq!(found(None, &[("Tiny", "== 0.056")]), vec!["Tiny-0.056"]);
        let core0: HashMap<String, String> = [("Tiny".to_string(), String::new())].into();
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("App", "0")]).unwrap().0, vec!["App-1.0"]);
        assert_eq!(run(&resolver(&f, &repo, None, &core0), &[("Tiny", "0.01")]).unwrap().0, vec!["Tiny-0.078"]);
    }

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
        let pinned = snapshot(&[("Tiny-0.076", &[("Tiny", "0.076")])]);
        let (found, _) = run(&resolver(&f, &repo, Some(&pinned), &core), &[("App", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Tiny-0.076"]);
    }

    /// Not the snapshot's 1.0 for App and 2.0 for Strict, with 1.0 first on @INC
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
        let g = r.graph.borrow();
        assert_eq!(g.nodes.len(), 3);
        let tiny = g.index[&repo.list("Tiny").into_iter().find(|a| a.distname() == "Tiny-2.0").unwrap().path];
        assert!(g.edges.iter().flatten().filter(|e| e.module == "Tiny").all(|e| e.to == Some(tiny)));
        drop(g);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("App", "0")]).unwrap().0, vec!["App-1.0", "Tiny-1.0"]);
        let f2 = Fixture::new("fixpoint-missing");
        f2.artifact("Tiny-1.0", &[("Tiny", "1.0")], &[], &[]);
        f2.artifact("App-1.0", &[("App", "1.0")], &[("Tiny", "0")], &[]);
        f2.artifact("Strict-1.0", &[("Strict", "1.0")], &[("Tiny", "2.0")], &[]);
        let repo2 = f2.repo();
        let (found, missing) = run(&resolver(&f2, &repo2, Some(&snap), &core), &[("App", "0"), ("Strict", "0")]).unwrap();
        assert_eq!(found, vec!["App-1.0", "Strict-1.0"]);
        assert_eq!(missing, vec![("Tiny".to_string(), "2.0".to_string()); 2], "for App and for Strict");
    }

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

    #[test]
    fn sibling_package_requirement_replaces_the_snapshots_release() {
        let f = Fixture::new("sibling-pin");
        f.artifact("Foo-1.0", &[("Foo", "1.0"), ("Foo::Util", "1.0")], &[], &[]);
        f.artifact("Foo-2.0", &[("Foo", "2.0"), ("Foo::Util", "2.0")], &[], &[]);
        f.artifact("Zed-1.0", &[("Zed", "1.0")], &[("Foo::Util", "2.0")], &[]);
        let repo = f.repo();
        let core = HashMap::new();
        let snap = snapshot(&[("Foo-1.0", &[("Foo", "1.0"), ("Foo::Util", "1.0")])]);
        let (found, missing) = run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0"), ("Zed", "0")]).unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(found, vec!["Foo-2.0", "Zed-1.0"], "one release of Foo");
    }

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
        let snap = snapshot(&[("Foo-1.5", &[("Foo", "1.5")])]);
        assert_eq!(run(&resolver(&f, &repo, Some(&snap), &core), &[("Foo", "0")]).unwrap(), (vec![], vec![("Foo".into(), "1.5".into())]));
    }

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

    #[test]
    fn dist_pin_keeps_the_author() {
        assert!(matches!(Pin::dist("BETA/Foo-1.0.tar.gz"), Pin::Dist(d, Some(p)) if d == "Foo-1.0" && p == "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(matches!(Pin::dist("Foo-1.0.tar.gz"), Pin::Dist(d, None) if d == "Foo-1.0"));
        assert!(same_pause_path("BETA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
        assert!(!same_pause_path("A/AS/ASTRA/Foo-1.0.tar.gz", "B/BE/BETA/Foo-1.0.tar.gz"));
    }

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
        assert!(g.rec.edges[0].iter().any(|e| e.module == "Tiny" && e.to.is_none() && e.phases == crate::store::phase::RUNTIME));
        let names = |paths: Vec<PathBuf>| paths.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(g.runtime_closure(|m| m == "App")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|m| m != "Dev")), vec!["App-1.0", "Lib-1.0", "Tiny-0.078"]);
        assert_eq!(names(g.runtime_closure(|_| true)), vec!["App-1.0", "Lib-1.0", "Tiny-0.078", "Dev-1.0"]);
    }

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

