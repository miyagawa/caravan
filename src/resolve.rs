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

/// One requirement waiting to be resolved: `parent`'s (a node of the graph; None: the
/// cpanfile's) on `module`, as it declared it, and which of its phases ask for it
struct Item {
    parent: Option<usize>,
    module: String,
    req: String,
    phases: u8,
    depth: usize,
}

/// What's asked of each module across the whole tree, who asked, and what each was picked
/// as: the merge both halves of the resolver work against. The project's walk queues the
/// requirements it has yet to resolve here and merges each build's into `wanted` as it
/// picks it (`Resolver::walk`); the engine merges what its tasks discover when one version
/// of a module serves every requirer (installs into the artifact repository, as Carmel and
/// cpm do; cpanm resolves each requirement where it's met and keeps none of this). A
/// requirement that rules out a pick makes it `stale`, and the module is picked again
/// (the walk queues the cpanfile's requirements again, with what ruled it out carried
/// over). Not SAT: there's no search over alternatives, and requirements that can't
/// all hold are an error with who asked.
#[derive(Default)]
pub(crate) struct Worklist {
    /// module -> every requirement on it seen so far, merged
    wanted: Requirements,
    /// module -> the version its pick provides (the engine's; the walk's picks are its graph)
    chosen: HashMap<String, String>,
    /// module -> each requirement merged into it and who asked, to explain a conflict
    why: HashMap<String, Vec<Asked>>,
    /// the walk's requirements still to resolve, next first
    queue: VecDeque<Item>,
}

/// A requirement on a module and who asked: a dist (`Foo-1.0`), the cpanfile (`cpanfile`),
/// or a constraint in its own words (`Constraint::why`); and for a dist, which of its
/// phases ask (`store::phase` bits; 0 when that isn't known or doesn't apply)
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

    /// Who asked, as a message names them: `the cpanfile`, a constraint's own words, a dist
    pub(crate) fn by(&self) -> String {
        if self.who == "cpanfile" { "the cpanfile".to_string() } else { self.who.clone() }
    }

    /// What the dist needs the module for, when it isn't to run: ` to build`,
    /// ` to configure and build`. A requirement another phase shares with runtime is
    /// runtime's, as in `caravan tree`'s marks.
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
    /// Merge `version` into what's wanted of `module`; true if that narrowed it. A
    /// conflicting requirement isn't merged: the walk reports it, with its source.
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

    /// Merge `req`, which `who` asks of `module` in `phases`, and note who asked; Err on a
    /// conflict (CPAN::Meta::Requirements' message), with nothing merged
    fn ask(&mut self, module: &str, req: &str, who: &str, phases: u8) -> Result<(), String> {
        self.wanted.try_add(module, req)?;
        self.why.entry(module.to_string()).or_default().push(Asked { req: req.to_string(), who: who.to_string(), phases });
        Ok(())
    }

    /// Who asked what of `module`
    fn why(&self, module: &str) -> Vec<Asked> {
        self.why.get(module).cloned().unwrap_or_default()
    }

    /// Everything asked of `module` so far, as one requirement; None when nothing narrows it
    pub(crate) fn merged(&self, module: &str) -> Option<String> {
        self.wanted.get(module).filter(|m| !m.is_empty() && *m != "0").map(str::to_string)
    }

    /// `module` was picked at `version`
    pub(crate) fn choose(&mut self, module: &str, version: String) {
        self.chosen.insert(module.to_string(), version);
    }

    /// The pick for `module` no longer satisfies what's wanted of it
    pub(crate) fn stale(&self, module: &str) -> bool {
        self.chosen.get(module).is_some_and(|v| self.wanted.map.contains_key(module) && !self.wanted.accepts_module(module, v))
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

/// The main CLI: which requirements on `module` can't all hold, and who asked,
/// with what a dist needs it for when that isn't to run (`required by Foo-1.0 to build`)
pub(crate) fn conflict_message(module: &str, lines: &[Asked]) -> String {
    let lines: Vec<&Asked> = lines.iter().filter(|l| !matches!(l.req.trim(), "" | "0")).collect();
    let w = lines.iter().map(|l| show_req(&l.req).len()).max().unwrap_or(0);
    let mut out = format!("error: no version of {module} satisfies every requirement on it:\n");
    for l in lines {
        let who = match l.who.as_str() {
            "cpanfile" => "the cpanfile".to_string(),
            // a constraint says why itself (Constraint::why)
            w if w.starts_with("the ") || w.starts_with("--") => w.to_string(),
            w => format!("required by {w}{}", l.purpose()),
        };
        out.push_str(&format!("  {:<w$}  {who}\n", show_req(&l.req)));
    }
    out
}

/// The pick for `module` (`dist`, at `version`) doesn't satisfy every requirement on it, and
/// walking again picks it again (`pinned`: the cpanfile's `dist`, `url` or `git` for it). One
/// release of a dist goes on @INC, so the requirers can't each have their own.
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
            let fits = |v: &str| merged.accepts_module(pkg, if v.is_empty() { "0" } else { v });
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


/// Where the cpanfile says a module comes from
#[derive(Debug, Clone)]
pub(crate) enum Pin {
    /// `dist => 'AUTHOR/Foo-1.0.tar.gz'`: the build's Dist-Version, and its full PAUSE path
    /// when the pin names the author (another author's Foo-1.0 isn't it)
    Dist(String, Option<String>),
    /// `url => ...`: what the build was made from (a URL, or an absolute path)
    Url(String),
    /// `git => URL, ref => REF`, and the commit it's built from when that's known (the
    /// snapshot's, or what the ref names now)
    Git(String, Option<String>, Option<String>),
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
        a.url_archive().is_some() || a.pathname().is_empty() && (a.git().is_some() || a.has_source() || a.target().is_some_and(|t| t.contains('/')))
    }

    pub(crate) fn matches(&self, a: &Artifact) -> bool {
        match self {
            // never another host's archive of that name (a url's build)
            Pin::Dist(d, path) => a.url_archive().is_none() && &a.distname() == d && path.as_ref().is_none_or(|p| same_pause_path(a.pathname(), p)),
            // a directory's build only while the directory is as it was built. A url under
            // public CPAN's authors/id/ names a PAUSE release: its build from any mirror is
            // the same archive. Another host may serve another archive under that name: a
            // build of the release only when it was made from the bytes at the url
            Pin::Url(u) => {
                (a.built_from(u) || u.split_once("authors/id/").is_some_and(|(_, path)| !a.pathname().is_empty() && same_pause_path(a.pathname(), path) && crate::engine::url_archive_is(u, a.pathname(), a.sha256(), a.url_archive().is_some())))
                    && a.source_unchanged()
            }
            // the build of that commit, from whichever ref; with no commit known (an
            // abbreviated commit ID, a repository that couldn't be asked) a build of the ref
            Pin::Git(g, _, Some(c)) => a.git().is_some_and(|(url, _)| url == g) && a.git_rev() == Some(c.as_str()),
            Pin::Git(g, r, None) => a.git() == Some((g.as_str(), r.as_deref())),
        }
    }
}

pub(crate) struct Resolver<'a> {
    pub(crate) repo: &'a Repository,
    pub(crate) snapshot: Option<&'a Snapshot>,
    pub(crate) core: &'a HashMap<String, String>,
    /// when set, a requirement not in the snapshot is satisfied only by an artifact at the
    /// index's version (CPAN's, or the project mirror's: `Picker::latest_index`, loaded only
    /// when an unpinned requirement needs it), unless the requirement rules it out
    pub(crate) latest: bool,
    /// module -> where the cpanfile says it comes from (`dist`, `url`, `git`)
    pub(crate) pins: HashMap<String, Pin>,
    /// module -> the cpanfile's build options for it (configure_args, env): a dist
    /// providing it is used only as a build made with those, and a build made with options
    /// only where they're asked for
    pub(crate) build_opts: Vec<(String, crate::cpanfile::ModuleOptions)>,
    /// the perl the builds are for: what distroprefs match on
    pub(crate) perl: &'a Perl,
    /// the project's distroprefs, as its builds were made with (Engine::pref)
    pub(crate) prefs: &'static crate::distroprefs::Prefs,
    /// install --frozen: every module comes from the snapshot, never from whatever else is
    /// in the artifact repository (where a new requirement already built for another project would get in)
    pub(crate) frozen: bool,
    /// the artifacts the engine built or reused so far in this run: its pick for a module is
    /// the answer, before any other source is asked (it looked at the mirrors, the release
    /// dates and the perl each release needs)
    pub(crate) picked: Option<&'a HashSet<PathBuf>>,
    /// modules whose release the engine picks, whatever the artifact repository has: one
    /// narrowed to keep out a release that needs a newer perl, so the newest that
    /// fits is looked for on CPAN
    pub(crate) deferred: HashSet<String>,
    /// module -> the snapshot's dist for it, where the walk found that dist isn't built:
    /// the release the engine is told to build
    pub(crate) unbuilt_pins: std::cell::RefCell<HashMap<String, crate::index::Found>>,
    /// requirements that narrow a module without asking for it
    pub(crate) constraints: Vec<Constraint>,
    /// the sources, in order
    pub(crate) picker: &'a Picker,
    /// what the walk chose: the commands that show the project read it
    pub(crate) graph: std::cell::RefCell<GraphRec>,
    /// who asks for a cpanfile requirement, where it isn't the cpanfile: `caravan run --with`'s
    /// extras, in the cpanfile of the environment it adds to a project
    pub(crate) root_why: HashMap<String, String>,
    /// `caravan run --with` in a project: the project's dists, which hold their packages and
    /// releases (`Locked::held`)
    pub(crate) held: Option<&'a crate::context::Held>,
    /// a snapshot pin stays the project's though `core` satisfies its requirement: without
    /// `requires 'perl'`, `core` is this perl's, and the snapshot is for the perl it was made
    /// on too
    pub(crate) keep_pins: bool,
    /// the snapshot's dists this perl's core is used in place of, each package with core's
    /// version (`App::core_substitutes`). One that a merged requirement on any of its
    /// packages rules core's version out of is taken out, and the walk runs again.
    pub(crate) subst: std::cell::RefCell<BTreeMap<String, BTreeMap<String, String>>>,
    /// of `subst`, the dists the last pass reached and left to core
    pub(crate) on_core: std::cell::RefCell<BTreeSet<String>>,
    /// caravan update NAME's pinned modules (`App::repin`): a release is taken for them though
    /// core satisfies the update's minimum, which rules the old pin out
    pub(crate) repin: HashSet<String>,
    /// lock-test-deps: once the walk is through what the roots need to configure, build and
    /// run, each dist it reached has its test requirements resolved too, and what those need
    /// to configure, build and run. Not the test requirements of the dists reached that way:
    /// what's pinned is what the dependencies' suites need, not what their test modules'
    /// own suites do.
    pub(crate) test_edges: bool,
    /// The root requirements that are walked, when not all of them: the cpanfile's own.
    /// The others (an update's minimums) only narrow what's asked for where the walk
    /// reaches the module, so a minimum on a test-only module doesn't make it a dependency.
    pub(crate) own_roots: Option<HashSet<String>>,
    /// with `test_edges`, module -> the dists whose tests ask for it, in the last pass
    pub(crate) test_asked: std::cell::RefCell<BTreeMap<String, Vec<String>>>,
    /// lock-test-deps: how many nodes the last walk had when it turned to the test
    /// requirements. The nodes from there on were reached for the tests.
    pub(crate) test_from: std::cell::Cell<usize>,
}

/// A requirement on a module that nothing asked for, which narrows it wherever it's asked
/// for: `< 3.24` when HTML-Tagset-3.24 needs a newer perl than the cpanfile's
/// `requires 'perl'` allows. The resolver and the engine both merge it in.
#[derive(Clone, Debug)]
pub(crate) struct Constraint {
    pub(crate) module: String,
    pub(crate) req: String,
    /// why, as a conflict or a missing module explains it
    pub(crate) why: String,
}

/// A release that needs a newer perl than the cpanfile's requires 'perl', for the error
/// that lists them (`App::perl_too_new_error`)
#[derive(Clone, Debug)]
pub(crate) struct TooNew {
    /// the release, as its name and version say (Foo-2.0)
    pub(crate) name: String,
    /// a module of it, for the cpanfile line that skips it
    pub(crate) module: String,
    /// that module's version there ("" when it's not known)
    pub(crate) version: String,
    /// the perl its META (or MYMETA) needs
    pub(crate) want: String,
    /// the cpanfile takes it from a dist, url, git repository or path: a `< V` can't
    /// skip it, its source has to change
    pub(crate) pinned: bool,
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

impl Edge {
    /// Asked for by its requirer's tests alone
    pub(crate) fn test_only(&self) -> bool {
        use crate::store::phase;
        self.phases & phase::TEST != 0 && self.phases & (phase::CONFIGURE | phase::BUILD | phase::RUNTIME) == 0
    }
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
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |e| e.phases & crate::store::phase::RUNTIME != 0, provider)
    }

    /// The dependency closure of the roots that `wanted` keeps: the nodes reached from them
    /// through what a dist needs to configure, build or run, in walk order. A dist's test
    /// requirements aren't followed: a node outside this closure of every root is test-only.
    pub(crate) fn dependency_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |e| !e.test_only(), provider)
    }

    /// Everything the roots that `wanted` keeps reach, their test requirements included
    pub(crate) fn full_closure(&self, wanted: impl Fn(&str) -> bool, provider: impl FnMut(&str) -> Option<usize>) -> Vec<usize> {
        self.closure(wanted, |_| true, provider)
    }

    /// The nodes reached from the roots that `wanted` keeps through the edges `follow` keeps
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

    /// `nodes` in the order a walk from the roots reaches them through runtime edges,
    /// breadth first, each node's edges in their order; those it doesn't reach after, by
    /// path. The engine's builds are numbered as they finished, which varies from run to
    /// run: this order doesn't, so of two dists that install the same file the same one
    /// wins each time (Carton #293).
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

/// The resolved project: what tree, info, list and the rest print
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

    /// `caravan tree`'s lines from `starts` down: (node, depth, the phases of the requirement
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
    /// when there is one (another dist needed a newer release than core's).
    pub(crate) fn runtime_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.runtime_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    /// The dependency closure of the cpanfile's requirements that `wanted` keeps: what they
    /// need to configure, build or run, in walk order (`GraphRec::dependency_closure`)
    pub(crate) fn dependency_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.dependency_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    /// Everything the cpanfile's requirements that `wanted` keeps reach, with what their
    /// tests need (a walk with test edges), in walk order
    pub(crate) fn full_closure(&self, wanted: impl Fn(&str) -> bool) -> Vec<PathBuf> {
        let rec = &self.rec;
        rec.full_closure(wanted, self.provider()).into_iter().map(|i| rec.nodes[i].0.clone()).collect()
    }

    /// module -> the first node that provides it, for an edge the walk left to core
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

/// One lookup of the walk: the module, the snapshot's dist for it
/// (when that dist fits), the cpanfile's pin, and every requirement merged so far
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
    /// Resolve the cpanfile's requirements to a fixpoint. The walk is greedy: a module is
    /// picked against the requirements merged so far, so a dist reached later can tighten
    /// the requirement on a module already picked (Module::Implementation's Try::Tiny 0 took
    /// the snapshot's 0.06, then Test::Fatal asked for >= 0.07). Such a pick is stale: the
    /// cpanfile's requirements are queued again, with each stale module's final merged
    /// requirement carried over and in from the start, as Carmel's root requirements carry
    /// over from one pass to the next, until every pick satisfies every requirement on what
    /// the walk took from it (a stale copy of a package inside a dist picked for something
    /// else, where the walk took that package from another dist or from core, isn't
    /// checked; where it took it from another release of the same dist, it is, so one
    /// release ends up serving both); `found` and `missing` hear only that last pass. A pick that still doesn't
    /// (a cpanfile pin) is an error naming the module, the requirers and their ranges; under
    /// --frozen, the walk itself says the snapshot's pin is ruled out.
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
            // a dist left to core whose core versions a final requirement rules out (`< 1.52`):
            // the snapshot's pin is used, so walk again without it
            let ruled_out: Vec<String> = {
                let subst = self.subst.borrow();
                self.on_core.borrow().iter().filter(|d| subst.get(*d).is_some_and(|pkgs| pkgs.iter().any(|(p, v)| !r.accepts_module(p, if v.is_empty() { "0" } else { v })))).cloned().collect()
            };
            if !ruled_out.is_empty() {
                crate::trace::mark(|| format!("resolver: core ruled out for {ruled_out:?}, walking again"));
                let mut subst = self.subst.borrow_mut();
                for d in &ruled_out {
                    subst.remove(d);
                }
                continue;
            }
            // lock-test-deps: a module a dependency needs that the walk left to core, and a
            // test requirement then took a dist for (A runs with core's M, its tests need a
            // newer M). That dist serves A too, so it's a dependency, and its own tests
            // count: walk again with the requirement in from the start, which reaches it
            // before the test requirements are asked. Left as it is, the next install would
            // find it pinned, reach it first, and pin what its tests need only then.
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
                    // inside a dist picked for something else, isn't this pick's to meet;
                    // taken from another release of this dist, it is: one release serves both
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

    /// One pass over the worklist: `root`, the cpanfile's requirements, are queued, with
    /// `carried` narrowing what's asked for from the start, and each is resolved in turn. A
    /// build picked for one has its own requirements merged into what's wanted and queued
    /// ahead of everything else, so they're resolved next, and theirs before the rest of its
    /// own: the order of a depth-first walk, which is the order Carmel prints (`Using`
    /// lines, the depths of `tree`) and merges in (which requirement a conflict names
    /// first). A module is picked against what's merged when its turn comes.
    fn walk(&self, work: &mut Worklist, root: &Requirements, carried: &Carried, found: &mut FoundCb, missing: &mut MissingCb) -> Result<()> {
        work.wanted = root.clone();
        for (m, v) in &root.map {
            work.why.entry(m.clone()).or_default().push(Asked::new(v, self.root_why.get(m).map_or("cpanfile", String::as_str)));
        }
        // they narrow what's asked for, and aren't resolved themselves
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
        // the test requirements are queued once, when the walk above is through
        let mut tests_queued = !self.test_edges;
        // what's resolved from here on is for the dependencies' tests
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
            // the snapshot's pin this perl's core is used in place of (checked against the
            // final requirements once the pass is done)
            if let Some(d) = dist
                && self.subst.borrow().get(&d.name).and_then(|pkgs| pkgs.get(module)).is_some_and(|v| Requirement::parse(&want).is_ok_and(|r| r.accepts_str(if v.is_empty() { "0" } else { v })))
            {
                self.on_core.borrow_mut().insert(d.name.clone());
                self.add_edge(parent, Edge { module: module.to_string(), req, phases, to: None });
                continue;
            }
            let pin = self.pin_for(module);
            if self.frozen && dist.is_none() && self.snapshot.is_some() {
                let by = work.why.get(module).and_then(|w| w.last()).map_or_else(|| "the cpanfile".to_string(), Asked::by);
                // a core module the snapshot's perl had new enough, and this perl doesn't
                // (Carton #125): the snapshot records no core modules
                if let Some(core_v) = self.core.get(module) {
                    let core_v = if core_v.is_empty() { "0" } else { core_v.as_str() };
                    bail!(
                        "{module} {} (required by {by}) isn't in cpanfile.snapshot, which doesn't record core modules, and this perl's core has {module} {core_v}: an older perl than the snapshot was made with? It can't be installed with --frozen. Install without --frozen to add it to the snapshot\n",
                        show_req(&want)
                    );
                }
                // the snapshot has it, at a version a requirement rules out: say which one
                if let Some(d) = self.snapshot.and_then(|s| s.find_module(module)) {
                    let pinned = d.provides.get(module).cloned().flatten().filter(|v| !v.is_empty()).unwrap_or_else(|| "0".into());
                    let fails = work.why(module).into_iter().find(|l| !crate::engine::satisfy_version(&pinned, &l.req));
                    let msg = match fails {
                        Some(l) => {
                            // a range no release fits: installing without --frozen can't help
                            // either (None: CPAN's history couldn't be had, and it may)
                            // what all of them ask of it together, not just the one that fails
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
                // caravan test-deps --frozen: a test requirement the snapshot doesn't pin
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
            // its requirements are next, in their order, before what's already queued
            for (m, r) in areqs.map.into_iter().rev() {
                let phases = aphases.get(&m).copied().unwrap_or(0);
                work.queue.push_front(Item { parent: Some(node), module: m, req: r, phases, depth: depth + 1 });
            }
        }
        Ok(())
    }

    /// lock-test-deps: the test requirements of every dist the walk has reached, merged into
    /// what's wanted and queued in the dists' order. One version of a module serves the
    /// tests too: a test requirement narrows a module the walk already picked like any
    /// other requirement reached later (`resolve`), and one that conflicts is an error.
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

    /// Whether the walk's node `i` is a release of the dist `a` is one of
    fn same_dist(&self, i: usize, a: &Artifact) -> bool {
        let g = self.graph.borrow();
        self.repo.by_path(&g.nodes[i].0).is_some_and(|b| b.package() == a.package())
    }

    /// Record a requirement of `parent` (None: the cpanfile) and what it resolved to
    fn add_edge(&self, parent: Option<usize>, e: Edge) {
        let mut g = self.graph.borrow_mut();
        match parent {
            Some(p) => g.edges[p].push(e),
            None => g.roots.push(e),
        }
    }

    /// A build from another source than the cpanfile's doesn't count, even the snapshot's
    /// (the source changed): it's built again. Nor one made with other build options or
    /// distroprefs.
    pub(crate) fn usable(&self, a: &Artifact, pin: Option<&Pin>) -> bool {
        self.build_ok(a)
            && self.held_release(&a.distname())
            && match pin {
                Some(p) => p.matches(a),
                // and a build from a repo or a patched tarball is only for those asking for it
                None => !Pin::from_elsewhere(a),
            }
    }

    /// A conflict's message over `module`, with what to do when the project's versions
    /// (`caravan run --with`, `caravan test-deps`) are among the requirements in it: `Held::hint`
    pub(crate) fn held_hint(&self, module: &str, msg: String, lines: &[Asked]) -> String {
        match self.held {
            Some(h) if lines.iter().any(|l| h.is_snapshot(&l.who)) => format!("{msg}{}\n", h.hint.replace("{module}", module)),
            // a dependency's tests are among the requirers, which only lock-test-deps makes so
            _ if self.test_edges && lines.iter().any(|l| l.phases == crate::store::phase::TEST) => {
                format!("{msg}lock-test-deps = true pins what the dependencies' tests need, at one version of each module: the tests' requirement on {module} counts like any other.\n")
            }
            _ => msg,
        }
    }

    /// Not another release of a dist the project holds (`caravan run --with`): only its own
    /// (a release named without a version holds nothing by name)
    fn held_release(&self, distvname: &str) -> bool {
        self.held.is_none_or(|h| h.dists.get(&crate::context::dist_name(distvname)).is_none_or(|v| v == distvname || split_distvname(v).1.is_none()))
    }

    /// Whether the release `distvname`, with `provides`, fits every requirement on what it
    /// provides (`accepts_all`), as the pick for `module`. A package the project holds is the
    /// project's dist's to provide (`caravan run --with`): another dist's copy of it doesn't count
    /// (Types-Serialiser's JSON::PP::Boolean 1.01, with JSON-PP-4.19's pinned), and for that
    /// package itself a dist outside the project isn't the pick at all.
    pub(crate) fn accepts(&self, root: &Requirements, module: &str, distvname: &str, provides: &BTreeMap<String, Option<String>>) -> bool {
        let Some(held) = self.held else { return accepts_all(root, provides) };
        let dist = crate::context::dist_name(distvname);
        let ours = held.dists.get(&dist).is_some_and(|v| v == distvname);
        if !ours && held.packages.contains_key(module) {
            return false;
        }
        provides.iter().all(|(pkg, v)| held.packages.get(pkg).is_some_and(|h| h != &dist) || root.accepts_module(pkg, v.as_deref().filter(|s| !s.is_empty()).unwrap_or("0")))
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
            Some(_) if self.keep_pins => true,
            Some(d) => {
                let dv = d.provides.get(module).cloned().flatten().unwrap_or_else(|| "0".into());
                Version::parse(&dv).unwrap_or_else(Version::zero) > Version::parse(core_v).unwrap_or_else(Version::zero)
            }
            None => self.repin.contains(module),
        }
    }

    /// The build was made with the cpanfile's options for what it provides, or with none
    /// when the cpanfile has none for it, and with the distroprefs document that
    /// applies to its release, or with none when none does: the key the engine gives it
    pub(crate) fn build_ok(&self, a: &Artifact) -> bool {
        let opts = self.build_opts.iter().find(|(m, _)| a.provides().contains_key(m) || m.replace("::", "-") == a.package().replace("::", "-")).map(|(_, o)| o);
        let pref = self.prefs.for_pathname(Some(a.pathname()), self.perl);
        a.build_key() == crate::distroprefs::build_key(opts, pref.as_deref()).as_deref()
    }

    /// The cpanfile's pin for a module: its own, or else that of a pinned build that provides
    /// it, so another package of a pinned dist (XML::SAX::DocumentLocator, with XML::SAX
    /// pinned to a repo) comes from that build, not from another release of the dist.
    /// A `dist` pin's builds are found by their directory name: only a `url` or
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
        let snapshot = self.snapshot?;
        // a package the project holds: its dist, not an extra's that declares it too
        let held = self.held.and_then(|h| h.dists.get(h.packages.get(module)?)).and_then(|v| snapshot.dists.iter().find(|d| &d.name == v && d.provides.contains_key(module)));
        let d = held.or_else(|| snapshot.find_module(module))?;
        // pinned elsewhere: the snapshot's dist counts only if its build is from there
        match self.pin_for(module) {
            Some(Pin::Dist(dv, path)) if dv != &d.name || path.as_ref().is_some_and(|p| !same_pause_path(&d.pathname, p)) => return None,
            // the snapshot's commit isn't the one the project builds now (`caravan update` of it)
            Some(Pin::Git(_, _, Some(c))) if d.git.as_ref().is_some_and(|g| &g.rev != c) => return None,
            // --frozen has only the snapshot to go by: a dist it has no PAUSE path for is
            // taken as the pin's, built or not, so a new artifact repository builds it from
            // there, and only a build of the snapshot's name and version counts
            Some(Pin::Url(_) | Pin::Git(..)) if self.frozen && d.pathname.is_empty() => {}
            Some(p @ (Pin::Url(_) | Pin::Git(..))) if self.repo.find_dist_where(module, &d.name, |a| p.matches(a)).is_none() => return None,
            _ => {}
        }
        self.accepts(root, module, &d.name, &d.provides).then_some(d)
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
            let dir = std::env::temp_dir().join(format!("caravan-resolver-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let perl = Perl { path: "/usr/bin/perl".into(), version: "5.036000".into(), archname: "test-arch".into(), config: HashMap::new(), inc: vec![] };
            Fixture { dir, perl }
        }

        /// `Dist-Version` providing `provides` (package, version; "" for undef), with runtime
        /// and build requires
        fn artifact(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)]) {
            self.artifact_with_tests(distvname, provides, runtime, build, &[]);
        }

        /// `artifact`, with what its tests require
        fn artifact_with_tests(&self, distvname: &str, provides: &[(&str, &str)], runtime: &[(&str, &str)], build: &[(&str, &str)], test: &[(&str, &str)]) {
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

    /// The merge the engine's tasks and the walk share: a requirement narrows what's
    /// wanted, a conflicting one isn't merged, and a pick the merge rules out is stale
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

    /// A build's requirements are resolved before what was queued before them, and theirs
    /// first: the order Carmel walks in, which its `Using` lines and tree depths follow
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
        // B's requirement on E is an edge to the build C's reached first
        let g = r.graph.borrow();
        assert_eq!(g.nodes.iter().map(|(_, d)| *d).collect::<Vec<_>>(), vec![0, 1, 2, 2, 1, 0]);
        assert_eq!(g.edges[5].iter().map(|e| e.to).collect::<Vec<_>>(), vec![Some(2)]);
    }

    /// lock-test-deps: the test requirements are resolved once the walk is through, so the
    /// order of what the project needs is as it was; a test module's own test requirements
    /// aren't followed; and what only tests need is outside the dependency closure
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
        // A's test requirement on C is an edge of its own, beside its runtime one
        assert_eq!(g.edges[0].iter().map(|e| (e.module.as_str(), e.test_only())).collect::<Vec<_>>(), [("C", false), ("C", true), ("T", true)]);
    }

    /// lock-test-deps: A's tests need B, and B needs A to run. The walk ends, and B is
    /// test-only though it reaches A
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

    /// lock-test-deps: one version of a module serves the tests too. A test requirement
    /// that rules out the walk's pick is carried into another pass, which picks one that
    /// fits both; one that can't hold with a runtime requirement is a conflict naming the tests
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

    /// lock-test-deps: A runs with core's M, and its tests need a newer M than core has. The
    /// dist taken for the tests serves A too, so it's a dependency: its own test requirements
    /// are pinned in the same walk, not on the next install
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
        // the snapshot that walk writes resolves the same way
        let snap = snapshot(&[("A-1.0", &[("A", "1.0")]), ("M-2.0", &[("M", "2.0")]), ("T-1.0", &[("T", "1.0")])]);
        let mut r = resolver(&f, &repo, Some(&snap), &core);
        r.test_edges = true;
        assert_eq!(run(&r, &[("A", "0")]).unwrap().0, ["A-1.0", "M-2.0", "T-1.0"]);
    }

    /// With `own_roots`, a root requirement that isn't the cpanfile's (an update's minimum)
    /// narrows the module where the walk reaches it, and doesn't make it a root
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
        assert!(e.contains("no version of Digest satisfies every requirement on it") && e.contains("< 5      the cpanfile") && e.contains(">= 5.45  required by Path-1.0"), "{e}");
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

    /// The one core rule: a deprecated core module counts as missing, as the engine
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

    /// The snapshot pins Foo-1.0 (Foo and Foo::Util 1.0), and a new requirement, Zed, needs
    /// Foo::Util 2.0, with Foo-2.0 already built: Foo-2.0 serves both Foo and Foo::Util, not
    /// Foo-1.0 for Foo and Foo-2.0 for Foo::Util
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
    /// pinned dist comes from the same build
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
    /// whether written short or not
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

