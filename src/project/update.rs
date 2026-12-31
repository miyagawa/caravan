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

/// `caravan update`: what its lookups found to move
#[derive(Default)]
pub(super) struct UpdatePicks {
    /// the modules it re-picks, whose pins aren't left to core while it resolves, so it
    /// takes the release the floor perl would; the install then leaves the new pin to core
    /// if core is newer (`core_regraph`). Only the ones whose lookup asks for another release
    /// than the pinned one: an unchanged pin stays with core.
    pub(super) repick: RefCell<Vec<String>>,
    /// of `repick`, the pinned modules named without a version: the walk takes a release for
    /// them though core satisfies the update's new minimum (`Resolver::repin`), so the pin
    /// moves forward instead of going to core
    pub(super) repin: RefCell<HashSet<String>>,
    /// a package of a pinned module's release, required so the release moves on (the pinned
    /// module has no version), and pinned to the same index for the run
    pub(super) index_pins: RefCell<BTreeMap<String, crate::indexes::Index>>,
}

impl App {
    pub(super) fn cmd_update(&self, modules: &[String]) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to update yet: run `caravan install` first\n", self.snapshot_name()))?;
        // a module whose lookup asks for another release than its pin is re-picked against
        // the floor, though this perl's core satisfies it (`repick`, set as update_or_install
        // looks it up): an update gives the same snapshot on every perl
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
        // an update asks the git sources it updates for their ref's commit again
        if snapshot.is_some() {
            *self.state.git.refresh.borrow_mut() = if args.is_empty() {
                GitRefresh::All
            } else {
                let mut names: HashSet<String> = HashSet::new();
                for a in args {
                    let m = a.split_once('@').map_or(a.as_str(), |(m, _)| m);
                    names.insert(m.to_string());
                    if let Some(d) = snapshot.and_then(|s| s.find_module(m)) {
                        names.insert(d.name.clone());
                    }
                }
                GitRefresh::Named(names)
            };
        }
        // the mode in effect before any lookup, the cooldown's prefetch included
        let _ = self.sources();
        let mut requirements = self.requirements()?;

        // caravan update: a module whose lookup asks for another release than its pin
        let repick = |module: &str, exact: bool| {
            self.state.update.repick.borrow_mut().push(module.to_string());
            if !exact && snapshot.and_then(|s| s.find_module(module)).is_some() {
                self.state.update.repin.borrow_mut().insert(module.to_string());
            }
        };
        // what the walk over the builds ended up asking of each module: the cpanfile's
        // requirement merged with the dependencies' (and their tests', with lock-test-deps)
        let walked = std::cell::RefCell::new(Requirements::default());
        let check = |requirements: &mut Requirements, module: &str, in_args: bool, version: Option<String>| -> Result<()> {
            if module == "perl" {
                return Ok(());
            }
            // the cpanfile's `dist`, `url` or `git` decides the release: CPAN's latest isn't a
            // floor on it (one the pinned build doesn't meet would fail the resolve)
            if version.is_none() {
                let repo = self.repo();
                if self.resolver(&repo, None).pin_for(module).is_some() {
                    return Ok(());
                }
            }
            // an update stays within the cpanfile's range rather than conflicting with it
            // and within what the dependencies ask of the module: the newest release isn't a
            // minimum where one of them rules it out (A needs Foo < 2, and CPAN has Foo 2)
            let range = match &version {
                None => {
                    let mut both = Requirements::default();
                    both.add(module, requirements.get(module).unwrap_or("0"));
                    if let Some(w) = walked.borrow().get(module) {
                        both.add(module, w);
                    }
                    both.get(module).filter(|r| *r != "0" && !r.is_empty()).map(String::from)
                }
                _ => None,
            };
            // the newest release on CPAN (or the project's mirror) that fits, and that the
            // cooldown allows: which perl it needs is its META's to say, once it's fetched
            let found = self.lookups().newest(module, version.as_deref().or(range.as_deref()), &mut |line| crate::event::say(line));
            let Ok(found) = found else {
                // mirror-only or --cached: CPAN wasn't asked, so it's not "on CPAN"
                let sources = self.sources();
                let place = match (self.index_set().is_some(), self.mirror().filter(|_| sources.mode != crate::sources::Mode::Normal)) {
                    (true, _) => match self.owning_index(module) {
                        Some(name) => format!("on the index {name}, which lists {module}, so no later index or CPAN is asked for it"),
                        None => format!("on {}", self.looked_in(module)),
                    },
                    (false, Some(m)) => format!("on the mirror {}, and {}: CPAN wasn't asked", crate::log::redact_uri(&m), sources.why()),
                    (false, None) => "on CPAN".to_string(),
                };
                if let Err(crate::resolve::picker::Unfit::Unreachable(e)) = &found {
                    bail!("Can't look {module} up: {e}\n");
                }
                if let Some(v) = version {
                    bail!("Can't find {module} ({v}) {place}\n");
                }
                return Ok(());
            };
            let distvname = |distfile: &str| crate::dist::DistnameInfo::new(&crate::dist::expand_pause_path(distfile)).distvname;
            let found_dist = distvname(&found.distfile);
            if is_perl_dist(&found_dist) {
                return Ok(());
            }
            let pinned = snapshot.and_then(|s| s.find_module(module));
            // the index the module is pinned to: it owns the module's release, so a
            // package of that release is looked up there too, in a full update as well
            let pin = self.index_set().and_then(|set| set.pin(module)).cloned();
            let pin_url = pin.as_ref().map(|i| i.url.clone());
            if version.is_none() && (in_args || pin_url.is_some()) {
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
                    let main = d.name.rsplit_once('-').map(|(n, _)| crate::module_name::from_dist(n)).unwrap_or_default();
                    let mut packages: Vec<&String> = d.provides.keys().filter(|p| **p != module).collect();
                    packages.sort_by_key(|p| **p != main);
                    let newer = packages.into_iter().find_map(|p| {
                        let f = match &pin_url {
                            // the release the pinned index lists, on that index
                            Some(u) => self.lookups().index(u).ok()?.lookup(p)?,
                            None => self.lookups().newest(p, None, &mut |_| {}).ok()?,
                        };
                        let v = f.version.filter(|v| v != "undef" && distvname(&f.distfile) == found_dist)?;
                        Some((p.clone(), v))
                    });
                    match newer {
                        Some((p, v)) => {
                            requirements.try_add(&p, &v).map_err(|e| anyhow!("The update for {module} ({found_dist}) conflicts with version required in cpanfile for {p}: {}\n", strip_illegal(&e)))?;
                            repick(module, false);
                            // the pinned index owns the release: the package comes from it too
                            if let Some(i) = pin {
                                self.state.update.index_pins.borrow_mut().entry(p).or_insert(i);
                            }
                        }
                        None => crate::event::say(&format!("{module} stays at {}: it has no version, and no package of {found_dist} has one to update to", d.name)),

                    }
                    return Ok(());
                }
            }
            // another package of the newest release that a requirement rules out (URI ==
            // 1.76, with URI::Escape reached through Plack: URI-5.40 is URI::Escape's newest):
            // no floor, which would ask for that release; the walk and the engine take the
            // release of the dist that fits
            if version.is_none()
                && requirements.map.iter().any(|(p, want)| {
                    p != module
                        && !want.is_empty()
                        && want != "0"
                        && self.lookups().latest(p).is_some_and(|(f, _)| f.distfile == found.distfile && f.version.as_deref().is_some_and(|v| v != "undef" && !requirements.accepts_module(p, v)))
                })
            {
                return Ok(());
            }
            let dist_version = found.version.unwrap_or_else(|| "0".into());
            let old = requirements.get(module).unwrap_or("0").to_string();
            let exact = version.is_some();
            match version {
                Some(v) => requirements.try_add(module, &v).map_err(|e| {
                    anyhow!("Requested version for {} '{}' conflicts with version required in cpanfile '{}': {}\n", module, v, old, strip_illegal(&e))
                })?,
                None => match requirements.try_add(module, &dist_version) {
                    Err(e) if in_args => bail!("The update for {} '{}' conflicts with version required in cpanfile '{}' {}\n", module, dist_version, old, strip_illegal(&e)),
                    Err(_) => return Ok(()),
                    Ok(()) => {}
                },
            }
            // another release than the pin: re-picked against the floor, though core
            // satisfies it; the pinned one stays with core and isn't fetched
            if pinned.is_none_or(|d| d.name != found_dist) {
                repick(module, exact);
            }
            Ok(())
        };

        if !args.is_empty() {
            for arg in args {
                let (module, version) = match arg.split_once('@') {
                    Some((m, v)) => (m.to_string(), Some(format!("== {v}"))),
                    None => (arg.clone(), None),
                };
                let in_snapshot = snapshot.and_then(|s| s.find_module(&module)).is_some();
                if in_snapshot || requirements.get(&module).is_some() {
                    check(&mut requirements, &module, true, version)?;
                } else {
                    bail!("{module} is not found in cpanfile or cpanfile.snapshot\n");
                }
            }
        } else {
            // every dist the tree reaches through the artifact repository's builds, and the requirements
            // nothing built provides yet
            let walk = |requirements: &Requirements| -> Result<(Vec<String>, Requirements)> {
                let missing = std::cell::RefCell::new(requirements.clone());
                let mut checks: Vec<String> = vec![];
                let repo = self.repo();
                let mut root = requirements.clone();
                let mut resolver = self.resolver(&repo, snapshot);
                // the test-only pins are updated like the others
                if self.test_edges() {
                    self.walk_test_edges(&mut resolver)?;
                }
                resolver.resolve(
                    &mut root,
                    &mut |a, _| {
                        for pkg in a.provides().keys() {
                            missing.borrow_mut().map.remove(pkg);
                        }
                        // a package the dist provides that's pinned to an index: that index has
                        // its releases, whichever package names them
                        let pinned = self.index_set().and_then(|set| a.provides().keys().find(|p| set.pin(p).is_some()).cloned());
                        checks.push(pinned.unwrap_or_else(|| a.package().to_string()));
                    },
                    &mut |m, v, _| missing.borrow_mut().add(m, v),
                )?;
                // a pin left to core on this perl is updated like any other: checked, and
                // re-picked against the floor when there's another release (`repick`)
                if let Some(s) = snapshot {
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
                *walked.borrow_mut() = root;
                Ok((checks, missing.into_inner()))
            };
            let (mut checks, mut missing) = walk(&requirements)?;
            // an artifact repository without the snapshot's builds (a fresh machine, another perl) stops the walk
            // at the cpanfile's own requirements, and the update would leave every other dist where the
            // snapshot has it: build the snapshot first, then walk the whole tree
            if let Some(s) = snapshot
                && missing.map.keys().any(|m| s.find_module(m).is_some())
            {
                self.install(requirements.clone(), snapshot)?;
                (checks, missing) = walk(&requirements)?;
            }
            // caravan and carton: on the first install, a requirement core satisfies stays with core,
            // as it does on an install with a snapshot (Carton #125), rather than going to CPAN's
            // latest when that's newer than this perl's core; Carmel takes the latest. caravan's
            // update keeps on core what was on core before it: a requirement the
            // snapshot doesn't pin. One pinned from CPAN keeps updating, and naming it
            // (`caravan update Time::Local`) takes CPAN's release.
            {
                let core = self.core();
                missing.map.retain(|m, want| {
                    if snapshot.is_some_and(|s| s.find_module(m).is_some()) {
                        return true;
                    }
                    let Some(v) = core.get(m) else { return true };
                    !Requirement::parse(want).is_ok_and(|r| r.accepts_str(crate::version::or_zero(v)))
                });
            }
            checks.extend(missing.map.keys().cloned());
            // under a cooldown, when each release was released, asked all at once
            if self.ctx.settings.cooldown().active() {
                let lookups = self.lookups();
                let wanted = |m: &str, f: &crate::index::Found| self.ctx.settings.cooldown().applies(m, Some(&crate::cooldown::dist_name(&f.distfile)));
                let paths: std::collections::BTreeSet<String> = match self.index_set() {
                    // the main CLI's indexes: each module's latest, from the index that has it
                    Some(_) => checks.iter().filter_map(|m| lookups.latest(m).map(|(f, _)| f).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect(),
                    // the mirrors: the first index that loads, for them all
                    None => {
                        let index = lookups.mirrors.iter().find_map(|m| lookups.mirror_index(m).ok());
                        checks.iter().filter_map(|m| index.as_ref()?.lookup(m).filter(|f| wanted(m, f))).map(|f| crate::dist::expand_pause_path(&f.distfile)).collect()
                    }
                };
                let paths: Vec<String> = paths.into_iter().collect();
                crate::cooldown::prefetch_dates(&self.http, &cache_dir(), &paths);
            }
            for m in checks {
                check(&mut requirements, &m, false, None)?;
            }
        }

        self.update_dependencies(requirements, snapshot)
    }
}
