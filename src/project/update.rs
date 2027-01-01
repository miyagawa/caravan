//! `caravan update`: the releases it asks for. Also the first install, which asks for the newest
//! that fit, as an update does.

use super::*;

fn distvname(distfile: &str) -> String {
    crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(distfile)).distvname
}

impl App {
    pub(super) fn cmd_update(&self, args: &[String]) -> Result<()> {
        if let Some(o) = args.iter().find(|a| a.starts_with('-')) {
            return Err(unknown_option("update", o));
        }
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to update yet: run `caravan install` first\n", self.snapshot_name()))?;
        // a module whose lookup asks for another release than its pin is re-picked against
        // the floor, though this perl's core satisfies it (`repick`, set as update_or_install
        // looks it up): an update gives the same snapshot on every perl
        self.update_or_install(Some(&snapshot), args)?;
        if crate::audit::passive_enabled() {
            match self.advisory_data(crate::audit::Fetch::Refresh) {
                Ok(data) => self.report_advisories(&data, &snapshot),
                Err(e) => eprintln!("! Can't check advisories: {e:#}"),
            }
        }
        Ok(())
    }

    pub(super) fn update_or_install(&self, snapshot: Option<&Snapshot>, args: &[String]) -> Result<()> {
        // an update asks the git sources it updates for their ref's commit again
        if let Some(s) = snapshot {
            *self.git_refresh.borrow_mut() = git_refresh(s, args);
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
        if let Some(d) = snapshot.find_module(m) {
            names.insert(d.name.clone());
        }
    }
    GitRefresh::Named(names)
}

/// The requirements an update resolves with, as it checks each module for a newer release
struct Update<'a> {
    app: &'a App,
    snapshot: Option<&'a Snapshot>,
    /// the cpanfile's, and what each module checked so far is to be updated to
    requirements: Requirements,
    /// what the walk over the builds ended up asking of each module: the cpanfile's
    /// requirement merged with the dependencies' (and their tests', with lock-test-deps)
    walked: Requirements,
}

impl Update<'_> {
    /// `caravan update MODULE` or `MODULE@VERSION`
    fn check_named(&mut self, arg: &str) -> Result<()> {
        let (module, version) = match arg.split_once('@') {
            Some((m, v)) => (m, Some(format!("== {v}"))),
            None => (arg, None),
        };
        let in_snapshot = self.snapshot.and_then(|s| s.find_module(module)).is_some();
        if !in_snapshot && self.requirements.get(module).is_none() {
            bail!("{module} is not found in cpanfile or cpanfile.snapshot\n");
        }
        self.check(module, true, version)
    }

    fn check_all(&mut self) -> Result<()> {
        let (mut checks, mut missing) = self.walk()?;
        // an artifact repository without the snapshot's builds (a fresh machine, another perl) stops the walk
        // at the cpanfile's own requirements, and the update would leave every other dist where the
        // snapshot has it: build the snapshot first, then walk the whole tree
        if let Some(s) = self.snapshot
            && missing.map.keys().any(|m| s.find_module(m).is_some())
        {
            self.app.install(self.requirements.clone(), self.snapshot)?;
            (checks, missing) = self.walk()?;
        }
        // caravan and carton: on the first install, a requirement core satisfies stays with core,
        // as it does on an install with a snapshot (Carton #125), rather than going to CPAN's
        // latest when that's newer than this perl's core; Carmel takes the latest. caravan's
        // update keeps on core what was on core before it: a requirement the
        // snapshot doesn't pin. One pinned from CPAN keeps updating, and naming it
        // (`caravan update Time::Local`) takes CPAN's release.
        let core = self.app.core();
        missing.map.retain(|m, want| {
            if self.snapshot.is_some_and(|s| s.find_module(m).is_some()) {
                return true;
            }
            let Some(v) = core.get(m) else { return true };
            !Requirement::parse(want).is_ok_and(|r| r.accepts_str(if v.is_empty() { "0" } else { v }))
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

    /// every dist the tree reaches through the artifact repository's builds, and the requirements
    /// nothing built provides yet
    fn walk(&mut self) -> Result<(Vec<String>, Requirements)> {
        let missing = std::cell::RefCell::new(self.requirements.clone());
        let mut checks: Vec<String> = vec![];
        let repo = self.app.repo();
        let mut root = self.requirements.clone();
        let mut resolver = self.app.resolver(&repo, self.snapshot);
        // the test-only pins are updated like the others
        if self.app.test_edges() {
            self.app.walk_test_edges(&mut resolver)?;
        }
        resolver.resolve(
            &mut root,
            &mut |a, _| {
                for pkg in a.provides().keys() {
                    missing.borrow_mut().map.remove(pkg);
                }
                // a package the dist provides that's pinned to an index: that index has
                // its releases, whichever package names them
                let pinned = self.app.index_set().and_then(|set| a.provides().keys().find(|p| set.pin(p).is_some()).cloned());
                checks.push(pinned.unwrap_or_else(|| a.package().to_string()));
            },
            &mut |m, v, _| missing.borrow_mut().add(m, v),
        )?;
        // a pin left to core on this perl is updated like any other: checked, and
        // re-picked against the floor when there's another release (`repick`)
        if let Some(s) = self.snapshot {
            for d in s.dists.iter().filter(|d| resolver.on_core.borrow().contains(&d.name)) {
                for pkg in d.provides.keys() {
                    missing.borrow_mut().map.remove(pkg);
                }
                let main = d.name.rsplit_once('-').map(|(n, _)| n.replace('-', "::")).filter(|m| d.provides.contains_key(m));
                if let Some(m) = main.or_else(|| d.provides.keys().next().cloned()) {
                    checks.push(m);
                }
            }
        }
        self.walked = root;
        Ok((checks, missing.into_inner()))
    }

    /// under a cooldown, when each release was released, asked all at once
    fn prefetch_dates(&self, checks: &[String]) {
        let lookups = self.app.lookups();
        let wanted = |m: &str, f: &crate::index::Found| self.app.ctx.settings.cooldown().applies(m, Some(&crate::cooldown::dist_name(&f.distfile)));
        let paths: std::collections::BTreeSet<String> = match self.app.index_set() {
            // the main CLI's indexes: each module's latest, from the index that has it
            Some(_) => checks.iter().filter_map(|m| lookups.latest(m).map(|(f, _)| f).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect(),
            // the mirrors: the first index that loads, for them all
            None => {
                let index = lookups.mirrors.iter().find_map(|m| lookups.mirror_index(m).ok());
                checks.iter().filter_map(|m| index.as_ref()?.lookup(m).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect()
            }
        };
        let paths: Vec<String> = paths.into_iter().collect();
        crate::cooldown::prefetch_dates(&self.app.http, &cache_dir(), &paths);
    }

    /// caravan update: a module whose lookup asks for another release than its pin
    fn repick(&self, module: &str, exact: bool) {
        self.app.repick.borrow_mut().get_or_insert_with(Vec::new).push(module.to_string());
        if !exact && self.snapshot.and_then(|s| s.find_module(module)).is_some() {
            self.app.repin.borrow_mut().insert(module.to_string());
        }
    }

    /// an update stays within the cpanfile's range rather than conflicting with it
    /// and within what the dependencies ask of the module: the newest release isn't a
    /// minimum where one of them rules it out (A needs Foo < 2, and CPAN has Foo 2)
    fn range(&self, module: &str) -> Option<String> {
        let mut both = Requirements::default();
        both.add(module, self.requirements.get(module).unwrap_or("0"));
        if let Some(w) = self.walked.get(module) {
            both.add(module, w);
        }
        both.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from)
    }

    /// Where `module` was looked for, for an error. mirror-only or --cached: CPAN wasn't asked, so
    /// it's not "on CPAN"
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

    /// Ask for `module`'s newest release that fits, or for `version`. `in_args`: the command names
    /// it.
    fn check(&mut self, module: &str, in_args: bool, version: Option<String>) -> Result<()> {
        if module == "perl" {
            return Ok(());
        }
        // the cpanfile's `dist`, `url` or `git` decides the release: CPAN's latest isn't a
        // floor on it (one the pinned build doesn't meet would fail the resolve)
        if version.is_none() {
            let repo = self.app.repo();
            if self.app.resolver(&repo, None).pin_for(module).is_some() {
                return Ok(());
            }
        }
        let range = if version.is_none() { self.range(module) } else { None };
        // the newest release on CPAN (or the project's mirror) that fits, and that the
        // cooldown allows: which perl it needs is its META's to say, once it's fetched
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
        // the index the module is pinned to: it owns the module's release, so a
        // package of that release is looked up there too, in a full update as well
        let pin = self.app.index_set().and_then(|set| set.pin(module)).cloned();
        if version.is_none() && (in_args || pin.is_some()) {
            // a named module the snapshot has at the newest release it can take: say so,
            // rather than finishing with no change listed (Carton #218)
            if pinned.is_some_and(|d| d.name == found_dist) {
                if in_args {
                    let within = range.as_deref().map(|r| format!(" the cpanfile's {r} allows")).unwrap_or_default();
                    crate::event::say(&format!("{module} is up to date: {found_dist} is the newest release{within}"));
                }
                return Ok(());
            }
            // a module with no version of its own (Data::Printer::Common): no requirement
            // on it rules the snapshot's release out, so require a package of the newer
            // release that has one, the dist's main package first (Carton #218)
            if found.version.as_deref().is_none_or(|v| v == "undef")
                && let Some(d) = pinned
            {
                return self.check_versionless(module, d, &found_dist, pin);
            }
        }
        // another package of the newest release that a requirement rules out (URI ==
        // 1.76, with URI::Escape reached through Plack: URI-5.40 is URI::Escape's newest):
        // no floor, which would ask for that release; the walk and the engine take the
        // release of the dist that fits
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
        // another release than the pin: re-picked against the floor, though core
        // satisfies it; the pinned one stays with core and isn't fetched
        if pinned.is_none_or(|d| d.name != found_dist) {
            self.repick(module, exact);
        }
        Ok(())
    }

    /// `module`, pinned to `d`, has no version in the newer release, `found_dist`: require another
    /// package of it. `pin`: the index `module` is pinned to.
    fn check_versionless(&mut self, module: &str, d: &SnapshotDist, found_dist: &str, pin: Option<crate::indexes::Index>) -> Result<()> {
        let main = d.name.rsplit_once('-').map(|(n, _)| n.replace('-', "::")).unwrap_or_default();
        let mut packages: Vec<&String> = d.provides.keys().filter(|p| **p != module).collect();
        packages.sort_by_key(|p| **p != main);
        let newer = packages.into_iter().find_map(|p| {
            let f = match &pin {
                // the release the pinned index lists, on that index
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
                // the pinned index owns the release: the package comes from it too
                if let Some(i) = pin {
                    self.app.update_pins.borrow_mut().entry(p).or_insert(i);
                }
            }
            None => crate::event::say(&format!("{module} stays at {}: it has no version, and no package of {found_dist} has one to update to", d.name)),
        }
        Ok(())
    }
}
