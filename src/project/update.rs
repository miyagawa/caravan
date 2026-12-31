//! `caravan update`: which releases it asks for.

use super::*;

fn is_perl_dist(distvname: &str) -> bool {
    let Some(rest) = distvname.strip_prefix("perl-5.") else { return false };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

pub(crate) fn strip_illegal(e: &str) -> String {
    e.split_once(": ").map(|(_, r)| r.to_string()).unwrap_or_else(|| e.to_string())
}

#[derive(Default)]
pub(super) struct UpdatePicks {
    /// the modules whose pins aren't left to core while it resolves, so an update gives the same
    /// snapshot on every perl; the install then leaves the new pin to core if core is newer
    /// (`core_regraph`)
    pub(super) repick: RefCell<Vec<String>>,
    /// of `repick`, the pinned modules named without a version: the walk takes a release for them
    /// though core satisfies the update's new minimum (`Resolver::repin`)
    pub(super) repin: RefCell<HashSet<String>>,
    /// a package required because the pinned module has no version, pinned to the same index
    pub(super) index_pins: RefCell<BTreeMap<String, crate::indexes::Index>>,
}

impl App {
    pub(super) fn cmd_update(&self, modules: &[String]) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to update yet: run `caravan install` first\n", self.snapshot_name()))?;
        self.update_or_install(Some(&snapshot), modules)?;
        if crate::audit::passive_enabled() {
            match self.advisory_data(crate::audit::Fetch::Refresh) {
                Ok(data) => self.report_advisories(&data, &snapshot),
                Err(e) => eprintln!("! Can't check advisories: {e:#}"),
            }
        }
        Ok(())
    }

    pub(super) fn update_or_install(&self, snapshot: Option<&Snapshot>, args: &[String]) -> Result<()> {
        if let Some(s) = snapshot {
            *self.state.git.refresh.borrow_mut() = git_refresh(s, args);
        }
        // the mode in effect before any lookup, the cooldown's prefetch included
        let _ = self.sources();
        let mut update = Update { app: self, snapshot, requirements: self.requirements()?, walked: Requirements::default() };
        if args.is_empty() {
            update.check_all()?;
        }
        for arg in args {
            update.check_named(arg)?;
        }
        self.update_dependencies(update.requirements, snapshot)
    }
}

fn git_refresh(snapshot: &Snapshot, args: &[String]) -> GitRefresh {
    if args.is_empty() {
        return GitRefresh::All;
    }
    let mut names: HashSet<String> = HashSet::new();
    for a in args {
        let m = a.split_once('@').map_or(a.as_str(), |(m, _)| m);
        names.insert(m.to_string());
        names.extend(snapshot.find_module(m).map(|d| d.name.clone()));
    }
    GitRefresh::Named(names)
}

fn distvname(distfile: &str) -> String {
    crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(distfile)).distvname
}

struct Update<'a> {
    app: &'a App,
    snapshot: Option<&'a Snapshot>,
    /// the cpanfile's, with a floor for each module that moves
    requirements: Requirements,
    /// the cpanfile's requirements merged with the dependencies'
    walked: Requirements,
}

impl Update<'_> {
    fn check_named(&mut self, arg: &str) -> Result<()> {
        let (module, version) = match arg.split_once('@') {
            Some((m, v)) => (m, Some(format!("== {v}"))),
            None => (arg, None),
        };
        if self.snapshot.and_then(|s| s.find_module(module)).is_none() && self.requirements.get(module).is_none() {
            bail!("{module} is not found in cpanfile or cpanfile.snapshot\n");
        }
        self.check(module, true, version)
    }

    fn check_all(&mut self) -> Result<()> {
        let (mut checks, mut missing) = self.walk()?;
        // without the snapshot's builds (a fresh machine, another perl) the walk stops at the
        // cpanfile's own requirements, so build the snapshot first
        if let Some(s) = self.snapshot
            && missing.map.keys().any(|m| s.find_module(m).is_some())
        {
            self.app.install(self.requirements.clone(), self.snapshot)?;
            (checks, missing) = self.walk()?;
        }
        // a requirement core satisfies stays with core, unless the snapshot pins it (Carton #125)
        let core = self.app.core();
        missing.map.retain(|m, want| {
            if self.snapshot.is_some_and(|s| s.find_module(m).is_some()) {
                return true;
            }
            let Some(v) = core.get(m) else { return true };
            !Requirement::parse(want).is_ok_and(|r| r.accepts_str(crate::version::or_zero(v)))
        });
        checks.extend(missing.map.keys().cloned());
        if self.app.ctx.settings.cooldown().active() {
            self.prefetch_dates(&checks);
        }
        for m in checks {
            self.check(&m, false, None)?;
        }
        Ok(())
    }

    fn walk(&mut self) -> Result<(Vec<String>, Requirements)> {
        let missing = std::cell::RefCell::new(self.requirements.clone());
        let mut checks: Vec<String> = vec![];
        let repo = self.app.repo();
        let mut root = self.requirements.clone();
        let mut resolver = self.app.resolver(&repo, self.snapshot);
        if self.app.test_edges() {
            self.app.walk_test_edges(&mut resolver)?;
        }
        resolver.resolve(
            &mut root,
            &mut |a, _| {
                for pkg in a.provides().keys() {
                    missing.borrow_mut().map.remove(pkg);
                }
                let pinned = self.app.index_set().and_then(|set| a.provides().keys().find(|p| set.pin(p).is_some()).cloned());
                checks.push(pinned.unwrap_or_else(|| a.package().to_string()));
            },
            &mut |m, v, _| missing.borrow_mut().add(m, v),
        )?;
        // a pin left to core on this perl is updated like any other
        if let Some(s) = self.snapshot {
            for d in s.dists.iter().filter(|d| resolver.on_core.borrow().contains(&d.name)) {
                for pkg in d.provides.keys() {
                    missing.borrow_mut().map.remove(pkg);
                }
                let main = d.name.rsplit_once('-').map(|(n, _)| crate::module_name::from_dist(n)).filter(|m| d.provides.contains_key(m));
                if let Some(m) = main.or_else(|| d.provides.keys().next().cloned()) {
                    checks.push(m);
                }
            }
        }
        self.walked = root;
        Ok((checks, missing.into_inner()))
    }

    fn prefetch_dates(&self, checks: &[String]) {
        let lookups = self.app.lookups();
        let wanted = |m: &str, f: &crate::index::Found| self.app.ctx.settings.cooldown().applies(m, Some(&crate::cooldown::dist_name(&f.distfile)));
        let paths: std::collections::BTreeSet<String> = match self.app.index_set() {
            Some(_) => checks.iter().filter_map(|m| lookups.latest(m).map(|(f, _)| f).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect(),
            None => {
                let index = lookups.mirrors.iter().find_map(|m| lookups.mirror_index(m).ok());
                checks.iter().filter_map(|m| index.as_ref()?.lookup(m).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect()
            }
        };
        let paths: Vec<String> = paths.into_iter().collect();
        crate::cooldown::prefetch_dates(&self.app.http, &cache_dir(), &paths);
    }

    fn repick(&self, module: &str, exact: bool) {
        let picks = &self.app.state.update;
        picks.repick.borrow_mut().push(module.to_string());
        if !exact && self.snapshot.and_then(|s| s.find_module(module)).is_some() {
            picks.repin.borrow_mut().insert(module.to_string());
        }
    }

    /// The newest release isn't a minimum where a dependency rules it out (A needs Foo < 2, and CPAN
    /// has Foo 2)
    fn range(&self, module: &str) -> Option<String> {
        let mut both = Requirements::default();
        both.add(module, self.requirements.get(module).unwrap_or("0"));
        if let Some(w) = self.walked.get(module) {
            both.add(module, w);
        }
        both.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from)
    }

    fn place(&self, module: &str) -> String {
        let sources = self.app.sources();
        match (self.app.index_set().is_some(), self.app.mirror().filter(|_| sources.mode != crate::sources::Mode::Normal)) {
            (true, _) => match self.app.owning_index(module) {
                Some(name) => format!("on the index {name}, which lists {module}, so no later index or CPAN is asked for it"),
                None => format!("on {}", self.app.looked_in(module)),
            },
            (false, Some(m)) => format!("on the mirror {}, and {}: CPAN wasn't asked", crate::log::redact_uri(&m), sources.why()),
            (false, None) => "on CPAN".to_string(),
        }
    }

    /// `in_args`: the command named `module`
    fn check(&mut self, module: &str, in_args: bool, version: Option<String>) -> Result<()> {
        if module == "perl" {
            return Ok(());
        }
        // CPAN's latest isn't a floor on a release the cpanfile's `dist`, `url` or `git` decides
        if version.is_none() {
            let repo = self.app.repo();
            if self.app.resolver(&repo, None).pin_for(module).is_some() {
                return Ok(());
            }
        }
        let range = if version.is_none() { self.range(module) } else { None };
        let found = self.app.lookups().newest(module, version.as_deref().or(range.as_deref()), &mut |line| crate::event::say(line));
        let Ok(found) = found else {
            if let Err(crate::resolve::picker::Unfit::Unreachable(e)) = &found {
                bail!("Can't look {module} up: {e}\n");
            }
            if let Some(v) = version {
                bail!("Can't find {module} ({v}) {}\n", self.place(module));
            }
            return Ok(());
        };
        let found_dist = distvname(&found.distfile);
        if is_perl_dist(&found_dist) {
            return Ok(());
        }
        let pinned = self.snapshot.and_then(|s| s.find_module(module));
        let pin = self.app.index_set().and_then(|set| set.pin(module)).cloned();
        if version.is_none() && (in_args || pin.is_some()) {
            // say so, rather than finishing with no change listed (Carton #218)
            if pinned.is_some_and(|d| d.name == found_dist) {
                if in_args {
                    let within = range.as_deref().map(|r| format!(" the cpanfile's {r} allows")).unwrap_or_default();
                    crate::event::say(&format!("{module} is up to date: {found_dist} is the newest release{within}"));
                }
                return Ok(());
            }
            // no requirement on a module with no version of its own (Data::Printer::Common) rules the
            // snapshot's release out, so require another package of the newer one (Carton #218)
            if found.version.as_deref().is_none_or(|v| v == "undef")
                && let Some(d) = pinned
            {
                return self.check_versionless(module, d, &found_dist, pin);
            }
        }
        // a requirement rules this release out by another package (URI == 1.76, with URI::Escape
        // reached through Plack): a floor would ask for that release
        if version.is_none()
            && self.requirements.map.iter().any(|(p, want)| {
                p != module
                    && !want.is_empty()
                    && want != "0"
                    && self.app.lookups().latest(p).is_some_and(|(f, _)| f.distfile == found.distfile && f.version.as_deref().is_some_and(|v| v != "undef" && !self.requirements.accepts_module(p, v)))
            })
        {
            return Ok(());
        }
        let dist_version = found.version.unwrap_or_else(|| "0".into());
        let old = self.requirements.get(module).unwrap_or("0").to_string();
        let exact = version.is_some();
        match version {
            Some(v) => self.requirements.try_add(module, &v).map_err(|e| {
                anyhow!("Requested version for {} '{}' conflicts with version required in cpanfile '{}': {}\n", module, v, old, strip_illegal(&e))
            })?,
            None => match self.requirements.try_add(module, &dist_version) {
                Err(e) if in_args => bail!("The update for {} '{}' conflicts with version required in cpanfile '{}' {}\n", module, dist_version, old, strip_illegal(&e)),
                Err(_) => return Ok(()),
                Ok(()) => {}
            },
        }
        // the pinned release stays with core and isn't fetched
        if pinned.is_none_or(|d| d.name != found_dist) {
            self.repick(module, exact);
        }
        Ok(())
    }

    fn check_versionless(&mut self, module: &str, d: &SnapshotDist, found_dist: &str, pin: Option<crate::indexes::Index>) -> Result<()> {
        let main = d.name.rsplit_once('-').map(|(n, _)| crate::module_name::from_dist(n)).unwrap_or_default();
        let mut packages: Vec<&String> = d.provides.keys().filter(|p| **p != module).collect();
        packages.sort_by_key(|p| **p != main);
        let newer = packages.into_iter().find_map(|p| {
            let f = match &pin {
                Some(i) => self.app.lookups().index(&i.url).ok()?.lookup(p)?,
                None => self.app.lookups().newest(p, None, &mut |_| {}).ok()?,
            };
            let v = f.version.filter(|v| v != "undef" && distvname(&f.distfile) == found_dist)?;
            Some((p.clone(), v))
        });
        match newer {
            Some((p, v)) => {
                self.requirements.try_add(&p, &v).map_err(|e| anyhow!("The update for {module} ({found_dist}) conflicts with version required in cpanfile for {p}: {}\n", strip_illegal(&e)))?;
                self.repick(module, false);
                if let Some(i) = pin {
                    self.app.state.update.index_pins.borrow_mut().entry(p).or_insert(i);
                }
            }
            None => crate::event::say(&format!("{module} stays at {}: it has no version, and no package of {found_dist} has one to update to", d.name)),
        }
        Ok(())
    }
}
