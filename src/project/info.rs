//! `caravan info MODULE`: a module as the project has it. The dist that provides it and where
//! its pin came from, the build's metadata and requirements with the versions the project
//! uses for them, what in the project requires it, and where it's built and copied.
//!
//! It reads local files only: the cpanfile, the snapshot and its hashes, the builds, and
//! the copy of the index caravan has for what's latest. `--outdated` asks the index.

use super::*;
use crate::info::{By, Core, Dist, Have, Info, Latest, Provided, Req, Source};

/// What the project has for the module
enum Subject<'a> {
    /// a dist the snapshot pins (or, with no snapshot, the walk found), and its build
    Dist(Option<&'a SnapshotDist>, Option<&'a Artifact>),
    /// left to the perl: required, not pinned
    Core,
}

impl App {
    pub(super) fn cmd_info(&self, args: &InfoArgs) -> Result<()> {
        let module = crate::target::module_file(&args.module).into_owned();
        if !crate::module_name::is_package(&module) {
            return Err(anyhow::Error::new(crate::info::usage_error(&["info"], &not_a_name(&args.module))));
        }
        let snapshot = self.snapshot()?;
        let cf = self.cpanfile()?;
        let repo = self.repo();
        // the walk over the builds: Err when one of the project's dists isn't built
        let graph = self.graph().ok();
        let look = Look { app: self, module: &module, snapshot: snapshot.as_ref(), cf: &cf, repo: &repo, graph: graph.as_ref(), root: self.requirements().ok() };
        let subject = look.subject()?;
        if args.path {
            return match subject {
                Subject::Dist(_, Some(a)) => {
                    println!("{}", a.path.display());
                    Ok(())
                }
                Subject::Dist(..) => bail!("{module} isn't built yet: run caravan install\n"),
                Subject::Core => bail!("{module} is left to perl's core in this project: there's no build of it\n"),
            };
        }
        let mut info = Info { module: module.clone(), checked: args.outdated, ..Default::default() };
        info.requirement = look.root.as_ref().and_then(|r| r.get(&module).map(String::from));
        match subject {
            Subject::Core => look.core(&mut info),
            Subject::Dist(d, a) => look.dist(d, a, args, &mut info)?,
        }
        info.print(args.json, args.all);
        Ok(())
    }

    /// What the index that owns `pkg` lists for it, by the copy of its 02packages caravan has:
    /// no request is made. None when an index that could own it has no copy here (or none
    /// lists it): its entry, the index's URL, and whether that's public CPAN.
    fn cached_latest(&self, pkg: &str) -> Option<(crate::index::Found, String, bool)> {
        let lookups = self.lookups();
        let urls: Vec<String> = match &lookups.plan {
            Some(set) => match set.pin(pkg) {
                Some(i) => vec![i.url.clone()],
                None => set.searched().map(|i| i.url.clone()).chain([set.default_url().to_string()]).collect(),
            },
            None => lookups.mirrors.clone(),
        };
        for url in urls {
            let url = url.trim_end_matches('/');
            let index = crate::index::mirror_index(&self.http, &cache_dir(), url, std::time::Duration::ZERO, true).ok()?;
            if let Some(f) = index.lookup(pkg) {
                return Some((f, url.to_string(), crate::indexes::public_cpan(url)));
            }
        }
        None
    }
}

/// Why `arg` isn't what caravan info takes
fn not_a_name(arg: &str) -> String {
    if arg.contains(['@', '<', '>', '=', '~', '!']) {
        let name = arg.split(['@', '<', '>', '=', '~', '!']).next().unwrap_or(arg);
        let quoted = if arg.contains(['<', '>', '!', '~']) { format!("'{arg}'") } else { arg.to_string() };
        format!("caravan info shows the project's pin and takes a module name alone: caravan info {name}\ncaravan lib info {quoted} describes a release")
    } else {
        format!("{arg} isn't a module name: caravan info takes one, such as Plack::Request")
    }
}

fn phase_name(bits: u8) -> String {
    use crate::store::phase;
    [(phase::RUNTIME, "runtime"), (phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().find(|(b, _)| bits & b != 0).map_or("runtime", |(_, n)| n).to_string()
}

/// A module looked at in the project
struct Look<'a> {
    app: &'a App,
    module: &'a str,
    snapshot: Option<&'a Snapshot>,
    cf: &'a CpanFile,
    repo: &'a Repository,
    /// None when one of the project's dists isn't built
    graph: Option<&'a ResolvedGraph>,
    /// the cpanfile's requirements
    root: Option<Requirements>,
}

impl<'a> Look<'a> {
    fn subject(&self) -> Result<Subject<'a>> {
        let module = self.module;
        let snapshot = self.snapshot;
        let pinned = snapshot.and_then(|s| s.find_module(module));
        // a snapshot says what the project has: a build the walk found for a module it
        // doesn't pin (another project's, in the shared repository) isn't the project's
        let node = self.graph.and_then(|g| g.find(module)).filter(|_| pinned.is_some() || snapshot.is_none());
        let in_cpanfile = self.root.as_ref().is_some_and(|r| r.get(module).is_some());
        // every requirement on the module: the cpanfile's and the snapshot's dists'
        let asked: Vec<String> = self.root.iter().filter_map(|r| r.get(module).map(String::from)).chain(snapshot.iter().flat_map(|s| s.dists.iter().filter_map(|d| d.requirements.get(module).cloned()))).collect();
        Ok(match (node, pinned) {
            (Some(i), _) => Subject::Dist(pinned, self.graph.map(|g| g.artifact(i))),
            // not in the walk: left to core, or not built
            (None, Some(d)) => Subject::Dist(Some(d), self.build_of(d)),
            (None, None) if !asked.is_empty() && asked.iter().all(|r| self.core_fits(module, r)) => Subject::Core,
            (None, None) if in_cpanfile => {
                bail!("{module} is in the cpanfile but not in cpanfile.snapshot: run caravan install\n")
            }
            (None, None) if !asked.is_empty() => {
                bail!("{module} is required in this project but not in cpanfile.snapshot, and the perl's own doesn't satisfy what's required: run caravan install\n")
            }
            (None, None) => {
                let names: Vec<&str> = snapshot.iter().flat_map(|s| s.dists.iter().flat_map(|d| d.provides.keys().map(String::as_str))).collect();
                let hint = crate::errors::did_you_mean(module, &names).map(|m| format!("\nDid you mean: caravan info {m}")).unwrap_or_default();
                bail!("{module} isn't in this project. caravan lib info {module} looks it up on the index.{hint}\n")
            }
        })
    }

    /// The pinned release's build, by the walk's rules: made from the pin's source (the
    /// PAUSE path, the cpanfile's url, the snapshot's commit) with the project's options
    fn build_of(&self, d: &SnapshotDist) -> Option<&'a Artifact> {
        let resolver = self.app.resolver(self.repo, self.snapshot);
        let pin = std::iter::once(self.module).chain(d.provides.keys().map(String::as_str)).find_map(|p| resolver.pin_for(p));
        self.repo.by_distname(&d.name).find(|a| {
            let from_source = match &d.git {
                Some(g) => a.git_rev() == Some(g.rev.as_str()),
                None if !d.pathname.is_empty() => same_pause_path(a.pathname(), &d.pathname) && (pin.is_some() || a.url_archive().is_none()),
                None => pin.is_some(),
            };
            from_source && pin.is_none_or(|p| p.matches(a)) && resolver.build_ok(a)
        })
    }

    fn on_core(&self, name: &str) -> bool {
        self.app.state.on_core.borrow().contains(name)
    }

    /// The perl's own copy does for a requirement only when its version satisfies it
    fn core_fits(&self, module: &str, req: &str) -> bool {
        self.app.running_core().get(module).is_some_and(|v| crate::engine::satisfy_version(crate::version::or_zero(v), req))
    }

    /// What the project uses for a requirement: its pin, else the perl's own copy
    fn have(&self, m: &str) -> Option<Have> {
        let core = || self.app.running_core().get(m).map(|v| Have { version: Some(v.clone()).filter(|v| !v.is_empty() && v != "0"), dist: None, core: true });
        if let Some(d) = self.snapshot.and_then(|s| s.find_module(m)) {
            if self.on_core(&d.name) {
                return core();
            }
            return Some(Have { version: d.provides.get(m).cloned().flatten(), dist: Some(d.name.clone()), core: false });
        }
        if let Some(a) = self.graph.filter(|_| self.snapshot.is_none()).and_then(|g| g.find(m).map(|i| g.artifact(i))) {
            return Some(Have { version: a.provides().get(m).cloned().flatten(), dist: Some(a.distname()), core: false });
        }
        core()
    }

    /// Who requires one of the modules `provides` names: the cpanfile, then the project's
    /// dists but `own`
    fn required_by(&self, own: &str, provides: &dyn Fn(&str) -> bool) -> Vec<By> {
        // the cpanfile's own requirements, then each feature's: the snapshot pins every
        // feature's, selected or not
        let features = self.app.selected_features().unwrap_or_default();
        let mut by: Vec<By> = vec![];
        let sets = std::iter::once((None, &self.cf.prereqs)).chain(self.cf.features.iter().map(|f| (Some((f.name.clone(), features.contains(&f.name))), &f.prereqs)));
        for (feature, prereqs) in sets {
            for ((phase, rel), map) in &prereqs.map {
                for (m, r) in map.iter().filter(|(m, _)| provides(m)) {
                    by.push(By { dist: None, module: m.clone(), phase: Some(phase.clone()), relationship: rel.clone(), requirement: r.clone(), feature: feature.clone() });
                }
            }
        }
        // by the walk's edges, which know the phase, else by the snapshot's lists
        match (self.graph, self.snapshot) {
            (Some(g), _) => {
                for (j, edges) in g.rec.edges.iter().enumerate() {
                    let a = g.artifact(j);
                    if a.distname() == own {
                        continue;
                    }
                    for e in edges.iter().filter(|e| provides(&e.module)) {
                        by.push(By { dist: Some((crate::context::dist_name(&a.distname()), a.version_str())), module: e.module.clone(), phase: Some(phase_name(e.phases)), relationship: "requires".into(), requirement: e.req.clone(), feature: None });
                    }
                }
            }
            (None, Some(s)) => {
                for d in s.dists.iter().filter(|d| d.name != own) {
                    let i = d.info();
                    for (m, r) in d.requirements.iter().filter(|(m, _)| provides(m)) {
                        by.push(By { dist: Some((i.dist.clone(), i.version.clone())), module: m.clone(), phase: None, relationship: "requires".into(), requirement: r.clone(), feature: None });
                    }
                }
            }
            (None, None) => {}
        }
        by
    }

    /// A module the project leaves to the perl
    fn core(&self, info: &mut Info) {
        let file = crate::perl::ModuleChecker::spawn(self.app.perl()).ok().and_then(|c| {
            let dirs = [self.app.perl().cfg("archlibexp").to_string(), self.app.perl().cfg("privlibexp").to_string()];
            c.find(self.module, &dirs, &dirs).ok().flatten().map(|i| i.file)
        });
        let version = self.app.running_core().get(self.module).cloned().filter(|v| !v.is_empty() && v != "0");
        info.version = version.clone();
        info.source = Source { kind: "core", ..Default::default() };
        info.core = Some(Core { perl: self.app.perl().cfg("version").to_string(), version, used: true, file });
        info.required_by = Some(self.required_by("", &|m| m == self.module));
        let module = self.module;
        info.notes.push(format!("the snapshot leaves {module} to the perl; caravan lib info {module} describes CPAN's release"));
    }

    /// A dist the project has: its pin, its build, or both
    fn dist(&self, d: Option<&SnapshotDist>, a: Option<&Artifact>, args: &InfoArgs, info: &mut Info) -> Result<()> {
        let provides: BTreeMap<String, Option<String>> = match (d, a) {
            (Some(d), _) => d.provides.clone(),
            (None, Some(a)) => a.provides().clone(),
            (None, None) => BTreeMap::new(),
        };
        let distvname = d.map(|d| d.name.clone()).or_else(|| a.map(|a| a.distname())).unwrap_or_default();
        let pathname = d.map(|d| d.pathname.clone()).or_else(|| a.map(|a| a.pathname().to_string())).filter(|p| !p.is_empty());
        let (name, version) = match d {
            Some(d) => {
                let i = d.info();
                (i.dist, i.version)
            }
            None => {
                let (n, v) = split_distvname(&distvname);
                (n, v.unwrap_or_default())
            }
        };
        let main = a.map(|a| a.package().to_string()).filter(|m| !m.is_empty()).or_else(|| Some(crate::module_name::from_dist(&name)).filter(|m| provides.contains_key(m)));
        info.version = provides.get(self.module).cloned().flatten().filter(|v| !v.is_empty());
        info.pinned_version = Some(version.clone());
        info.dist = Some(Dist { name: name.clone(), version, main_module: main.clone(), pathname: pathname.clone() });
        info.source = self.source(d, a, &provides, pathname.as_deref());
        self.latest(d, &name, args, info)?;
        // core's copy: used in place of the pin, or passed over for it
        let left_to_core = d.is_some_and(|d| self.on_core(&d.name));
        if let Some(v) = self.app.running_core().get(self.module) {
            info.core = Some(Core { perl: self.app.perl().cfg("version").to_string(), version: Some(v.clone()).filter(|v| !v.is_empty() && v != "0"), used: left_to_core, file: None });
        }
        self.metadata(d, a, &provides, info);
        info.required_by = Some(self.required_by(&distvname, &|m| provides.contains_key(m)));
        // local/, when `caravan install --local` copied this dist there
        let rel = crate::module_name::to_file(self.module);
        let local = self.app.ctx.in_root("local");
        info.local = [format!("lib/perl5/{rel}"), format!("lib/perl5/{}/{rel}", self.app.perl().archname)].into_iter().find(|f| local.join(f).is_file()).map(|f| format!("local/{f}"));
        if let Some(p) = &pathname {
            info.sha256 = read_integrity(&self.app.integrity_path()).ok().and_then(|m| m.get(p).cloned());
        }
        Ok(())
    }

    /// Where the pin came from: the cpanfile's source for one of its packages, else the index
    fn source(&self, d: Option<&SnapshotDist>, a: Option<&Artifact>, provides: &BTreeMap<String, Option<String>>, pathname: Option<&str>) -> Source {
        let opts = std::iter::once(self.module).chain(provides.keys().map(String::as_str)).find_map(|p| self.cf.options_for(p));
        let git = d.and_then(|d| d.git.as_ref()).map(|g| (g.url.clone(), g.git_ref.clone(), Some(g.rev.clone()))).or_else(|| a.and_then(|a| a.git().map(|(u, r)| (crate::log::redact_uri(u), r.map(String::from), a.git_rev().map(String::from)))));
        let relative = |p: &str| relative_to(Path::new(p), &self.app.ctx.root());
        let remote = |u: &str| ["http://", "https://", "ftp://", "file://"].iter().any(|s| u.starts_with(s));
        let url = opts.and_then(|o| o.url.clone()).or_else(|| a.filter(|_| pathname.is_none()).and_then(|a| a.target().map(String::from)));
        if let Some(git) = git {
            Source { kind: "git", git: Some(git), ..Default::default() }
        } else if let Some(u) = url.filter(|_| pathname.is_none() || opts.is_some_and(|o| o.url.is_some())) {
            if remote(&u) { Source { kind: "url", url: Some(crate::log::redact_uri(&u)), ..Default::default() } } else { Source { kind: "path", path: Some(relative(&u)), ..Default::default() } }
        } else if opts.is_some_and(|o| o.dist.is_some()) {
            Source { kind: "dist", pathname: pathname.map(String::from), ..Default::default() }
        } else {
            Source { kind: "index", pathname: pathname.map(String::from), ..Default::default() }
        }
    }

    /// What's latest, and which index says so: asked afresh with --outdated, else read from
    /// the copy caravan has
    fn latest(&self, d: Option<&SnapshotDist>, name: &str, args: &InfoArgs, info: &mut Info) -> Result<()> {
        let owner = d.filter(|d| !d.pathname.is_empty()).and_then(|d| self.app.owner_package(d));
        let listed = match (&owner, args.outdated) {
            (Some(pkg), true) => self.app.lookups().latest_checked(pkg).map_err(|e| anyhow!("Can't look {pkg} up: {e}\n"))?.map(|o| (o.found, o.url, o.public)),
            (Some(pkg), false) => self.app.cached_latest(pkg),
            (None, _) => None,
        };
        if info.source.kind == "index" {
            let set = self.app.index_set();
            let url = listed.as_ref().map(|(_, u, _)| u.clone()).or_else(|| owner.as_ref().and_then(|p| set.and_then(|s| s.pin(p)).map(|i| i.url.clone()))).unwrap_or_else(|| match set {
                Some(s) => s.default_url().to_string(),
                None => self.app.lookups().mirrors.first().cloned().unwrap_or_else(|| crate::indexes::CPAN.to_string()),
            });
            let public = crate::indexes::public_cpan(&url);
            info.source.index_shown = Some(match set {
                Some(s) => s.shown(&url),
                None if public => "CPAN".to_string(),
                None => crate::log::redact_uri(url.trim_end_matches('/')),
            });
            info.source.index = Some(crate::log::redact_uri(&url));
            info.source.public = Some(public);
        }
        // whether an index can say there's nothing newer: only when it lists this dist
        if args.outdated {
            let pin = Version::parse(info.pinned_version.as_deref().unwrap_or("0")).unwrap_or_else(Version::zero);
            info.not_checked = match (&listed, info.source.kind) {
                (_, "git") => Some("it comes from a git repository, not an index".into()),
                (_, "url" | "path") => Some("it comes from the cpanfile's source, not an index".into()),
                (None, _) => Some(format!("no index lists {name}")),
                (Some((f, ..)), _) => {
                    let l = crate::dist::DistnameInfo::new(&f.distfile);
                    if l.dist != name {
                        Some(format!("the index has {} in {}", owner.as_deref().unwrap_or(self.module), l.distvname))
                    } else if Version::parse(&l.version).unwrap_or_else(Version::zero) < pin {
                        Some(format!("the index's latest is {}, older than the pin", l.version))
                    } else {
                        None
                    }
                }
            };
        }
        if let Some((found, ..)) = listed.filter(|(f, ..)| crate::dist::DistnameInfo::new(&f.distfile).dist == name) {
            info.latest = Some(Latest { version: crate::dist::DistnameInfo::new(&found.distfile).version, pathname: found.distfile, held_back_by: None });
        }
        if let (true, Some(s), Some(d)) = (args.outdated, self.snapshot, d.filter(|_| info.not_checked.is_none())) {
            let rows = self.app.outdated_rows_of(s, Some(&d.name))?;
            if let Some(r) = rows.iter().find(|r| r.dist == name) {
                let held = (!r.blockers.is_empty()).then(|| r.blockers.join(", "));
                if let Some(l) = &mut info.latest {
                    l.held_back_by = held.clone();
                }
                info.outdated = Some(crate::info::Outdated { version: r.latest.clone(), update_takes_it: r.blockers.is_empty(), held_back_by: held, hint: r.hint() });
            }
            if args.dev && let Some(dr) = self.app.dev_rows_of(s, &rows, Some(&d.name)).into_iter().find(|r| r.dist == name) {
                info.developer_release = Some((dr.release.shown.clone(), dr.line(true)));
            }
        }
        Ok(())
    }

    /// What the build's metadata says, or the snapshot when there's no build
    fn metadata(&self, d: Option<&SnapshotDist>, a: Option<&Artifact>, provides: &BTreeMap<String, Option<String>>, info: &mut Info) {
        match a {
            Some(a) => {
                crate::info::describe(&a.path, info);
                if let Some(meta) = a.meta() {
                    crate::info::requirements(meta, info, &mut |m| self.have(m));
                }
                // the perl's own copy counts only when it satisfies the requirement
                for r in info.requires.iter_mut().filter(|r| r.relationship != "conflicts") {
                    if r.have.as_ref().is_some_and(|h| h.core) && !self.core_fits(&r.module, &r.requirement) {
                        r.have = None;
                    }
                }
                let meta = a.meta();
                let manifest = a.manifest();
                let file = |pkg: &str| {
                    let rel = crate::module_name::to_file(pkg);
                    meta.and_then(|m| m.provides.get(pkg)).map(|(f, _)| f.clone()).filter(|f| !f.is_empty()).or_else(|| ["lib", "arch"].iter().any(|d| manifest.files(d).contains(&rel)).then(|| format!("lib/{rel}")))
                };
                info.provides = provides.iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: file(p) }).collect();
                info.build = Some(a.path.clone());
            }
            None => {
                // the snapshot's own record of it
                info.metadata_from = Some("cpanfile.snapshot".into());
                info.requires = d.iter().flat_map(|d| d.requirements.iter()).filter(|(m, _)| *m != "perl").map(|(m, r)| Req { module: m.clone(), phase: None, relationship: "requires".into(), requirement: r.clone(), have: self.have(m).filter(|h| !h.core || self.core_fits(m, r)), feature: None }).collect();
                info.perl = d.and_then(|d| d.requirements.get("perl")).map(|r| show_req(r));
                info.provides = provides.iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: None }).collect();
                info.no_metadata = Some("not built: run caravan install (the abstract, license and requirements by phase come from the build)".into());
            }
        }
    }
}
