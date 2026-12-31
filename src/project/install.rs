//! `caravan install` and `caravan prune`: resolve, build, and write the project's files.

use super::*;

/// A developer release, as CPAN::DistnameInfo's maturity reads the name: `-TRIAL`, or an
/// underscore in the version (Foo-1.23_01)
fn is_dev_release(distvname: &str) -> bool {
    distvname.contains("-TRIAL") || distvname.rsplit_once('-').is_some_and(|(_, v)| v.contains('_'))
}

/// The main CLI: a note for each exact `== V` requirement (the cpanfile's, `caravan add
/// Foo@V`'s and `caravan update Foo@V`'s, or a dist's) that resolved to a developer release
/// `new` says this run brought into the snapshot, once per module. MetaCPAN, as cpanm asks
/// it, counts them for `== V` (Time::Local 1.31 to 1.34 are TRIALs only); cpanm and Carmel
/// take one silently.
fn note_dev_releases(graph: &ResolvedGraph, new: impl Fn(&str) -> bool) {
    let mut seen = HashSet::new();
    for e in graph.rec.roots.iter().chain(graph.rec.edges.iter().flatten()) {
        let Some(i) = e.to else { continue };
        if !is_exact(&e.req) || !seen.insert(e.module.as_str()) {
            continue;
        }
        let a = graph.artifact(i);
        let name = a.distname();
        if is_dev_release(&name) && new(&name) {
            crate::event::say(&format!("{} {} is a developer release: using {name}", e.module, a.version_str_for(&e.module)));
        }
    }
}

/// `== V` alone, not part of a range
fn is_exact(req: &str) -> bool {
    req.trim().strip_prefix("==").is_some_and(|v| !v.contains(','))
}

impl App {
    pub(super) fn cmd_install(&self) -> Result<()> {
        self.state.prefer_latest.set(true);
        // read once: the resolver, the --frozen check and the integrity check share it
        let snapshot = self.snapshot()?;
        if self.state.frozen.get() && snapshot.is_none() {
            bail!("caravan install --frozen installs cpanfile.snapshot, and there's none here. Run `caravan install` first, and commit the snapshot\n");
        }

        match snapshot {
            Some(s) => self.update_dependencies(self.requirements()?, Some(&s)),
            None => {
                self.update_or_install(None, &[])
            }
        }
    }

    /// `caravan prune`: install at the snapshot's versions, as `caravan install` does, and write
    /// the snapshot without the old pins that only other machines' records and test-only
    /// leftovers kept (`prune`)
    pub(super) fn cmd_prune(&self) -> Result<()> {
        let snapshot = self.snapshot()?.ok_or_else(|| anyhow!("There's no {} to prune: run `caravan install` first\n", self.snapshot_name()))?;
        self.state.prune.set(true);
        self.state.prefer_latest.set(true);
        self.update_dependencies(self.requirements()?, Some(&snapshot))
    }

    pub(super) fn update_dependencies(&self, root: Requirements, snapshot: Option<&Snapshot>) -> Result<()> {
        // a lib the rollout would refuse to replace stops it before the build and before the
        // snapshot, checksums and env.json are written
        let local = std::path::absolute("local")?;
        if let Some(dir) = self.ctx.rollout_local.then_some(&local) {
            self.check_rollout_owner(dir)?;
            check_rollout_target(dir)?;
        }
        let graph = self.install(root.clone(), snapshot)?;
        crate::trace::mark(|| "resolved".into());
        let repo = self.repo();
        let arts: Vec<&Artifact> = graph.paths().iter().filter_map(|p| repo.by_path(p)).collect();
        // the main CLI's pure-Perl install: a build of it that compiled XS anyway, built now
        // or reused, is said, and installs as it is
        if self.ctx.pure_perl().on {
            crate::store::warn_compiled(&arts, self.perl().cfg("dlext"));
        }
        // the snapshot, its .sha256 and env.json are written once local/ is
        let mut publication = Publication::default();
        // --frozen lists no changes: the snapshot before is only needed without it
        let before_snapshot = if self.state.frozen.get() { None } else { self.snapshot().ok().flatten() };
        let before = snapshot_dist_keys(before_snapshot.as_ref());
        let after_snapshot = if self.state.frozen.get() {
            // the lock is the input; check it, don't rewrite it
            self.check_integrity_only(&arts, snapshot)?;
            None
        } else {
            Some(self.stage_snapshot(&arts, &mut publication)?)
        };
        // what goes on @INC and into local/: the walk over the snapshot as written, which
        // leaves to this perl's core the pins it has newer (the snapshot keeps them)
        let graph = match after_snapshot.as_ref().or(snapshot) {
            Some(s) => self.core_regraph(&graph, s, root)?.unwrap_or(graph),
            _ => graph,
        };
        {
            let perl = crate::perl::dotted(&self.perl().version);
            if let Some(s) = after_snapshot.as_ref().or(snapshot) {
                for d in s.dists.iter().filter(|d| self.state.on_core.borrow().contains(&d.name)) {
                    let (module, core_v) = self.core_in_place(d);
                    // core's the same version: nothing worth saying
                    let v = |s: &str| Version::parse(crate::version::or_zero(s)).unwrap_or_else(Version::zero);
                    let pinned = d.provides.get(&module).cloned().flatten().unwrap_or_default();
                    if v(&core_v) > v(&pinned) {
                        crate::event::say(&format!("Using core {module} {core_v} (perl {perl}) in place of the pinned {}", d.name));
                    }
                }
            }
        }
        // @INC gets only what's needed at run time; the snapshot pins everything
        let on_inc = self.runtime_set(&graph)?;
        let runtime: Vec<&Artifact> = on_inc.iter().filter_map(|p| repo.by_path(p)).collect();
        if !self.state.frozen.get() {
            // what this run adds to the snapshot, or moves to another release: a pin from
            // before stays quiet, so a no-op install doesn't repeat it
            let had: HashSet<&str> = before.iter().map(|(d, _)| d.as_str()).collect();
            note_dev_releases(&graph, |name| !had.contains(name));
        }
        // the main CLI's summary, said once the rollout into local/ and the snapshot
        // are done, so a failed rollout doesn't follow "Installed N dists"
        let summary = {
            // after the snapshot: env.json records its hash
            self.stage_env(&runtime, &mut publication)?;
            // what the snapshot now holds (test pins kept); --frozen leaves it as it
            // was, so there's no change to list (a dist the cpanfile dropped just isn't installed)
            let changes = if self.state.frozen.get() {
                vec![]
            } else {
                let mut after = snapshot_dist_keys(after_snapshot.as_ref());
                after.sort();
                // the dists of the cpanfile's own requirements, before and after
                let direct: HashSet<String> = self
                    .requirements()?
                    .map
                    .keys()
                    .flat_map(|m| [&before_snapshot, &after_snapshot].into_iter().flatten().filter_map(move |s| s.find_module(m).map(|d| d.name.clone())))
                    .collect();
                let mut changes = dist_changes(&before, &after, &direct);
                self.mark_unselected_features(&graph, &mut changes)?;
                changes
            };
            let built = self.built.get();
            Some((arts.len(), runtime.len(), built, changes))
        };
        *self.state.on_inc.borrow_mut() = on_inc;
        drop(repo);
        // the main CLI copies the runtime phase only, unless --with-test / --with-develop
        let runtime = self.deploy_set(&graph)?;
        // local/ was rolled out before, from this cpanfile (another cpanfile's stays as it is)
        let sync_local = {
            let p = self.ctx.project();
            p.default && Path::new("local/.carmel").exists() || rolled_out_for(&p, &local)
        };
        if self.ctx.rollout_local {
            self.rollout_into(local, &runtime, false)?;
        } else if sync_local {
            // local/ was rolled out before: keep it in sync (Carmel #93)
            self.rollout_into(local, &runtime, false)?;
        }
        publication.publish()?;
        crate::trace::mark(|| "snapshot and env.json written".into());
        if let Some((dists, runtime, built, changes)) = summary {
            // the rollout's time counts
            let secs = self.started.elapsed().as_secs_f64();
            let file = crate::paths::file_name(&self.snapshot_path());
            let prune = self.state.prune.get().then_some(file.as_str());
            crate::event::report(&crate::event::Event::Summary { dists, runtime, built, secs, changes: &changes, pure_perl: self.ctx.pure_perl().on, prune });
        }
        self.report_copied();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_releases() {
        assert!(is_dev_release("Time-Local-1.33-TRIAL"));
        assert!(is_dev_release("Foo-Bar-1.23_01"));
        assert!(!is_dev_release("Time-Local-1.35"));
        assert!(!is_dev_release("Foo_Bar-1.0"));
        assert!(is_exact("== 1.33"));
        assert!(is_exact("==1.33"));
        assert!(!is_exact(">= 1.33"));
        assert!(!is_exact("== 1.33, != 2"));
    }
}
