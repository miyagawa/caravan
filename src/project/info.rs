//! `bead info MODULE`: a module as the project has it. The dist that provides it and where
//! its pin came from, the build's metadata and requirements with the versions the project
//! uses for them, what in the project requires it, and where it's built and copied.
//!
//! It reads local files only: the cpanfile, the snapshot and its hashes, the builds, and
//! the copy of the index bead has for what's latest. `--outdated` asks the index.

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
    /// `bead info [--all] [--outdated [--dev]] [--path] [--json] MODULE`
    pub(super) fn cmd_info(&self, args: &[String]) -> Result<()> {
        let flag = |f: &str| args.iter().any(|a| a == f);
        let (all, outdated, dev, path, json) = (flag("--all"), flag("--outdated"), flag("--dev"), flag("--path"), flag("--json"));
        let arg = args.iter().find(|a| !a.starts_with('-')).ok_or_else(|| anyhow!("Usage: bead info Module\n"))?;
        let module = crate::target::module_file(arg).into_owned();
        if !crate::module_name::is_package(&module) {
            let msg = if arg.contains(['@', '<', '>', '=', '~', '!']) {
                let name = arg.split(['@', '<', '>', '=', '~', '!']).next().unwrap_or(arg);
                let quoted = if arg.contains(['<', '>', '!', '~']) { format!("'{arg}'") } else { arg.to_string() };
                format!("bead info shows the project's pin and takes a module name alone: bead info {name}\nbead lib info {quoted} describes a release")
            } else {
                format!("{arg} isn't a module name: bead info takes one, such as Plack::Request")
            };
            return Err(anyhow::Error::new(crate::info::usage_error(&["info"], &msg)));
        }
        let module = module.as_str();
        let snapshot = self.snapshot()?;
        let cf = self.cpanfile()?;
        let repo = self.repo();
        // the walk over the builds: Err when one of the project's dists isn't built
        let graph = self.graph().ok();
        let node = graph.as_ref().and_then(|g| g.find(module));
        let pinned = snapshot.as_ref().and_then(|s| s.find_module(module));
        let on_core = |name: &str| self.on_core.borrow().contains(name);
        let required = || self.requirements().is_ok_and(|r| r.get(module).is_some()) || snapshot.as_ref().is_some_and(|s| s.dists.iter().any(|d| d.requirements.contains_key(module)));
        let subject = match (node, pinned) {
            (Some(i), _) => Subject::Dist(pinned, graph.as_ref().map(|g| g.artifact(i))),
            // not in the walk: left to core, or not built; its build, when the artifact
            // repository has the pinned release
            (None, Some(d)) => Subject::Dist(Some(d), repo.by_distname(&d.name).find(|a| same_pause_path(a.pathname(), &d.pathname) && a.build_key().is_none())),
            (None, None) if self.running_core().contains_key(module) && required() => Subject::Core,
            (None, None) if self.requirements().is_ok_and(|r| r.get(module).is_some()) => {
                bail!("{module} is in the cpanfile but not in cpanfile.snapshot: run bead install\n")
            }
            (None, None) => {
                let names: Vec<&str> = snapshot.iter().flat_map(|s| s.dists.iter().flat_map(|d| d.provides.keys().map(String::as_str))).collect();
                let hint = crate::did_you_mean(module, &names).map(|m| format!("\nDid you mean: bead info {m}")).unwrap_or_default();
                bail!("{module} isn't in this project. bead lib info {module} looks it up on the index.{hint}\n")
            }
        };
        if path {
            return match subject {
                Subject::Dist(_, Some(a)) => {
                    println!("{}", a.path.display());
                    Ok(())
                }
                Subject::Dist(..) => bail!("{module} isn't built yet: run bead install\n"),
                Subject::Core => bail!("{module} is left to perl's core in this project: there's no build of it\n"),
            };
        }
        let perl_version = self.perl().cfg("version").to_string();
        let mut info = Info { module: module.to_string(), checked: outdated, ..Default::default() };
        info.requirement = self.requirements().ok().and_then(|r| r.get(module).map(String::from));
        // what the project uses for a requirement: its pin, else the perl's own copy
        let have = |m: &str| -> Option<Have> {
            let core = || self.running_core().get(m).map(|v| Have { version: Some(v.clone()).filter(|v| !v.is_empty() && v != "0"), dist: None, core: true });
            if let Some(d) = snapshot.as_ref().and_then(|s| s.find_module(m)) {
                if on_core(&d.name) {
                    return core();
                }
                return Some(Have { version: d.provides.get(m).cloned().flatten(), dist: Some(d.name.clone()), core: false });
            }
            if let Some(a) = graph.as_ref().and_then(|g| g.find(m).map(|i| g.artifact(i))) {
                return Some(Have { version: a.provides().get(m).cloned().flatten(), dist: Some(a.distname()), core: false });
            }
            core()
        };
        // who requires it: the cpanfile, then the project's dists
        let features = self.selected_features().unwrap_or_default();
        let prereqs = cf.prereqs_with(&features).unwrap_or_else(|_| cf.prereqs.clone());
        let mut by: Vec<By> = vec![];
        let mut cpanfile_requires = |provides: &dyn Fn(&str) -> bool| {
            for ((phase, rel), map) in &prereqs.map {
                for (m, r) in map.iter().filter(|(m, _)| provides(m)) {
                    by.push(By { dist: None, module: m.clone(), phase: Some(phase.clone()), relationship: rel.clone(), requirement: r.clone() });
                }
            }
        };
        let phase_of = |bits: u8| -> String {
            use crate::store::phase;
            [(phase::RUNTIME, "runtime"), (phase::CONFIGURE, "configure"), (phase::BUILD, "build"), (phase::TEST, "test"), (phase::DEVELOP, "develop")].into_iter().find(|(b, _)| bits & b != 0).map_or("runtime", |(_, n)| n).to_string()
        };
        // the dists whose requirements name one of `provides`: by the walk's edges, which
        // know the phase, else by the snapshot's lists
        let dist_requires = |own: &str, provides: &dyn Fn(&str) -> bool| -> Vec<By> {
            let mut out = vec![];
            match (&graph, &snapshot) {
                (Some(g), _) => {
                    for (j, edges) in g.rec.edges.iter().enumerate() {
                        let a = g.artifact(j);
                        if a.distname() == own {
                            continue;
                        }
                        for e in edges.iter().filter(|e| provides(&e.module)) {
                            out.push(By { dist: Some((crate::context::dist_name(&a.distname()), a.version_str())), module: e.module.clone(), phase: Some(phase_of(e.phases)), relationship: "requires".into(), requirement: e.req.clone() });
                        }
                    }
                }
                (None, Some(s)) => {
                    for d in s.dists.iter().filter(|d| d.name != own) {
                        let i = d.info();
                        for (m, r) in d.requirements.iter().filter(|(m, _)| provides(m)) {
                            out.push(By { dist: Some((i.dist.clone(), i.version.clone())), module: m.clone(), phase: None, relationship: "requires".into(), requirement: r.clone() });
                        }
                    }
                }
                (None, None) => {}
            }
            out
        };
        match subject {
            Subject::Core => {
                let file = crate::perl::ModuleChecker::spawn(self.perl()).ok().and_then(|c| {
                    let dirs = [self.perl().cfg("archlibexp").to_string(), self.perl().cfg("privlibexp").to_string()];
                    c.find(module, &dirs, &dirs).ok().flatten().map(|i| i.file)
                });
                let version = self.running_core().get(module).cloned().filter(|v| !v.is_empty() && v != "0");
                info.version = version.clone();
                info.source = Source { kind: "core", ..Default::default() };
                info.core = Some(Core { perl: perl_version, version, used: true, file });
                cpanfile_requires(&|m| m == module);
                by.extend(dist_requires("", &|m| m == module));
                info.required_by = Some(by);
                info.notes.push(format!("the snapshot leaves {module} to the perl; bead lib info {module} describes CPAN's release"));
            }
            Subject::Dist(d, a) => {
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
                let main = a.map(|a| a.package().to_string()).filter(|m| !m.is_empty()).or_else(|| Some(name.replace('-', "::")).filter(|m| provides.contains_key(m)));
                info.version = provides.get(module).cloned().flatten().filter(|v| !v.is_empty());
                info.pinned_version = Some(version.clone());
                info.dist = Some(Dist { name: name.clone(), version, main_module: main.clone(), pathname: pathname.clone() });
                // where the pin came from: the cpanfile's source for one of its packages,
                // else the index
                let opts = std::iter::once(module).chain(provides.keys().map(String::as_str)).find_map(|p| cf.options_for(p));
                let git = d.and_then(|d| d.git.as_ref()).map(|g| (g.url.clone(), g.git_ref.clone(), Some(g.rev.clone()))).or_else(|| a.and_then(|a| a.git().map(|(u, r)| (crate::log::redact_uri(u), r.map(String::from), a.git_rev().map(String::from)))));
                let relative = |p: &str| relative_to(Path::new(p), &self.ctx.root());
                let remote = |u: &str| ["http://", "https://", "ftp://", "file://"].iter().any(|s| u.starts_with(s));
                let url = opts.and_then(|o| o.url.clone()).or_else(|| a.filter(|_| pathname.is_none()).and_then(|a| a.target().map(String::from)));
                info.source = if let Some(git) = git {
                    Source { kind: "git", git: Some(git), ..Default::default() }
                } else if let Some(u) = url.filter(|_| pathname.is_none() || opts.is_some_and(|o| o.url.is_some())) {
                    if remote(&u) { Source { kind: "url", url: Some(crate::log::redact_uri(&u)), ..Default::default() } } else { Source { kind: "path", path: Some(relative(&u)), ..Default::default() } }
                } else if opts.is_some_and(|o| o.dist.is_some()) {
                    Source { kind: "dist", pathname: pathname.clone(), ..Default::default() }
                } else {
                    Source { kind: "index", pathname: pathname.clone(), ..Default::default() }
                };
                // what's latest, and which index says so: asked afresh with --outdated,
                // else read from the copy bead has
                let owner = d.filter(|d| !d.pathname.is_empty()).and_then(|d| self.owner_package(d));
                let listed = match (&owner, outdated) {
                    (Some(pkg), true) => self.lookups().latest_checked(pkg).map_err(|e| anyhow!("Can't look {pkg} up: {e}\n"))?.map(|o| (o.found, o.url, o.public)),
                    (Some(pkg), false) => self.cached_latest(pkg),
                    (None, _) => None,
                };
                if info.source.kind == "index" {
                    let set = self.index_set();
                    let url = listed.as_ref().map(|(_, u, _)| u.clone()).or_else(|| owner.as_ref().and_then(|p| set.and_then(|s| s.pin(p)).map(|i| i.url.clone()))).unwrap_or_else(|| match set {
                        Some(s) => s.default_url().to_string(),
                        None => self.lookups().mirrors.first().cloned().unwrap_or_else(|| crate::indexes::CPAN.to_string()),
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
                if let Some((found, ..)) = listed.filter(|(f, ..)| crate::dist::DistnameInfo::new(&f.distfile).dist == name) {
                    info.latest = Some(Latest { version: crate::dist::DistnameInfo::new(&found.distfile).version, pathname: found.distfile, held_back_by: None });
                }
                if let (true, Some(s)) = (outdated, &snapshot) {
                    let rows = self.outdated_rows(s)?;
                    if let Some(r) = rows.iter().find(|r| r.dist == name) {
                        let held = (!r.blockers.is_empty()).then(|| r.blockers.join(", "));
                        if let Some(l) = &mut info.latest {
                            l.held_back_by = held.clone();
                        }
                        info.outdated = Some(crate::info::Outdated { version: r.latest.clone(), update_takes_it: r.blockers.is_empty(), held_back_by: held, hint: r.hint() });
                    }
                    if dev && let Some(dr) = self.dev_rows(s, &rows).into_iter().find(|r| r.dist == name) {
                        info.developer_release = Some((dr.release.shown.clone(), dr.line(true)));
                    }
                }
                // core's copy: used in place of the pin, or passed over for it
                let left_to_core = d.is_some_and(|d| on_core(&d.name));
                if let Some(v) = self.running_core().get(module) {
                    info.core = Some(Core { perl: perl_version, version: Some(v.clone()).filter(|v| !v.is_empty() && v != "0"), used: left_to_core, file: None });
                }
                match a {
                    Some(a) => {
                        crate::info::describe(&a.path, &mut info);
                        if let Some(meta) = a.meta() {
                            crate::info::requirements(meta, &mut info, &mut |m| have(m));
                        }
                        let meta = a.meta();
                        let manifest = a.manifest();
                        let file = |pkg: &str| {
                            let rel = format!("{}.pm", pkg.replace("::", "/"));
                            meta.and_then(|m| m.provides.get(pkg)).map(|(f, _)| f.clone()).filter(|f| !f.is_empty()).or_else(|| ["lib", "arch"].iter().any(|d| manifest.files(d).contains(&rel)).then(|| format!("lib/{rel}")))
                        };
                        info.provides = provides.iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: file(p) }).collect();
                        info.build = Some(a.path.clone());
                    }
                    None => {
                        // the snapshot's own record of it
                        info.metadata_from = Some("cpanfile.snapshot".into());
                        info.requires = d.iter().flat_map(|d| d.requirements.iter()).filter(|(m, _)| *m != "perl").map(|(m, r)| Req { module: m.clone(), phase: None, relationship: "requires".into(), requirement: r.clone(), have: have(m) }).collect();
                        info.perl = d.and_then(|d| d.requirements.get("perl")).map(|r| show_req(r));
                        info.provides = provides.iter().map(|(p, v)| Provided { module: p.clone(), version: v.clone().filter(|v| !v.is_empty()), file: None }).collect();
                        info.no_metadata = Some("not built: run bead install (the abstract, license and requirements by phase come from the build)".into());
                    }
                }
                cpanfile_requires(&|m| provides.contains_key(m));
                by.extend(dist_requires(&distvname, &|m| provides.contains_key(m)));
                info.required_by = Some(by);
                // local/, when `bead install --local` copied this dist there
                let rel = format!("{}.pm", module.replace("::", "/"));
                let local = self.ctx.in_root("local");
                info.local = [format!("lib/perl5/{rel}"), format!("lib/perl5/{}/{rel}", self.perl().archname)].into_iter().find(|f| local.join(f).is_file()).map(|f| format!("local/{f}"));
                if let Some(p) = &pathname {
                    info.sha256 = read_integrity(&self.integrity_path()).ok().and_then(|m| m.get(p).cloned());
                }
                let mut next = vec![format!("bead tree --invert {module} for each chain")];
                if !outdated && owner.is_some() {
                    next.push(format!("bead info --outdated {module} for newer releases"));
                }
                info.notes.push(next.join("; "));
            }
        }
        info.print(json, all);
        Ok(())
    }

    /// What the index that owns `pkg` lists for it, by the copy of its 02packages bead has:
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
