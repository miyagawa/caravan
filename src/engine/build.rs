//! One dist's build, step by step: unpack, configure, dependencies, make, record.

use super::*;

#[derive(Default)]
pub(super) struct ConfigureState {
    pub(super) configured: bool,
    pub(super) configured_ok: bool,
    pub(super) use_module_build: bool,
    pub(super) cpanfile: Option<CpanFile>,
}

/// The line for a dist that didn't build or install. cpanm's wording, always with "Retry
/// with --force"; the main CLI's (`main_cli`) says when the tests failed, naming -f only
/// where the command takes it (`force_flag`), and leaves --force out of a configure or
/// build failure, which it can't help
fn failure_message(what: &str, log: &str, tests_failed: bool, force_flag: bool) -> String {
    if tests_failed {
        let force = if force_flag { " Retry with -f to install it anyway." } else { "" };
        return format!("{what}'s tests failed. See {log} for details.{force}");
    }
    format!("Installing {what} failed. See {log} for details.")
}

impl Engine {
    /// The dist is unpacked (cpanm's build_stuff). The requirements a static META declares
    /// (`dynamic_config: 0`, so they're exactly what MYMETA will say) start at once: they
    /// configure and build while this dist does, and a long build deep in the tree
    /// (Net-SSLeay under LWP-Protocol-https) starts before the dists above it have
    /// configured. The dependency step then finds them done or in progress
    /// ("Already tried").
    pub(super) fn build_start(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), id, depth) = (w.dir.clone(), w.id, w.depth) else { return Next::Done(w, DepOutcome::Failed) };
        let xs = compiles_c(&dir);
        // with long-first off, nothing is measured: C builds are estimated by the mean alone,
        // and none is long
        let c_kb = if xs && !self.opts.settings.disabled("long-first") { c_source_kb(&dir) } else { 0 };
        self.state.lock().unwrap().builds.insert(id, BuildNode { xs, c_kb, ..Default::default() });
        self.queue_requirements(&dir);
        let early = self.opts.notest
            && self.opts.jobs > 1
            && self.opts.cmd == Cmd::Install
            && !self.opts.scandeps
            && !self.opts.settings.disabled("static-early");
        let meta = if early { Meta::shipped(&dir).filter(|m| m.dynamic_config == Some(false)) } else { None };
        // one its requirements can't be merged for goes the usual way, which fails it once
        if let Some(meta) = meta
            && let Ok(mut deps) = meta.effective_prereqs(&self.features_for(&meta, depth)).and_then(|p| deps_from_prereqs(&p, &["build", "runtime"], &self.opts.install_types))
        {
            self.merge_with_cpanfile(&mut deps, false);
            let urgent = self.is_urgent();
            for dep in deps.iter().filter(|d| d.is_requirement() && d.module != "perl") {
                if self.should_install(&mut w.job, &dep.module, &dep.version) {
                    self.start_ahead(dep, depth + 1, Some(id), urgent);
                }
            }
        }
        self.build_prepare(w)
    }

    /// What the dist needs before it can configure
    fn build_prepare(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist)) = (w.dir.clone(), w.dist.clone()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let depth = w.depth;
        let job = &mut w.job;
        let build_opts = self.build_options(dist);
        if let Some(o) = build_opts {
            job.configure_args = o.configure_args.clone();
            job.build_env = o.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            job.chat(&format!("Building with the cpanfile's options: {}\n", o.build_options_json()));
        }
        job.pref = self.pref(dist);
        let (meta, has_meta) = match Meta::load_first(dir, &["META.json", "META.yml"]) {
            Some((file, m)) => {
                job.chat(&format!("Checking configure dependencies from {file}\n"));
                (m, true)
            }
            None => {
                let mut m = Meta::default();
                if !dist.dist.is_empty() && !dist.version.is_empty() {
                    job.chat("META.yml/json not found. Creating skeleton for it.\n");
                    m.name = dist.dist.clone();
                    m.version = dist.version.clone();
                }
                (m, false)
            }
        };

        let features = self.features_for(&meta, depth);

        let cpanfile_root = self.opts.scandeps && dir.join("cpanfile").exists();
        // configure_args go to a Makefile.PL, which a static install doesn't run
        let static_install = build_opts.is_none() && !job.pref.as_ref().is_some_and(|a| a.changes_build()) && !self.opts.settings.disabled("static") && has_meta && !cpanfile_root && !self.opts.scandeps && crate::platform::unsupported("static install").is_none() && crate::static_install::opts_in(dir, &meta);
        let mut config_deps = if has_meta {
            match meta.effective_prereqs(&features).and_then(|p| deps_from_prereqs(&p, &["configure"], &self.opts.install_types)) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
        } else {
            vec![]
        };
        if dir.join("Build.PL").exists() && config_deps.is_empty() {
            config_deps.push(Dep::new("Module::Build", "0.38", "requires").on(crate::store::phase::CONFIGURE));
        }
        if let Some(a) = &job.pref {
            for (_, m, v) in a.depends.iter().filter(|(p, _, _)| *p == "configure") {
                config_deps.retain(|d| &d.module != m);
                config_deps.push(Dep::new(m, v, "requires").on(crate::store::phase::CONFIGURE));
            }
        }
        self.merge_with_cpanfile(&mut config_deps, false);
        upgrade_toolchain(&mut config_deps);

        let target = if !meta.name.is_empty() { format!("{}-{}", meta.name, meta.version) } else { dir.display().to_string() };

        let no_dynamic = meta.dynamic_config == Some(false);
        let skip_configure = static_install || (no_dynamic && self.opts.scandeps);
        // a static install needs no configure deps, but a project's snapshot pins them (as
        // Carmel's does): build them into the artifact repository anyway, so the snapshot is the same
        // whether or not this dist happened to install statically. Nothing here needs
        // them: no one waits for them, and the run ends when they're done
        if static_install && self.opts.project {
            for d in config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl") {
                if self.should_install(job, &d.module, &d.version) {
                    self.start_ahead(d, 1, None, false);
                }
            }
        }
        w.build = Some(Box::new(Build {
            meta,
            static_install,
            skip_configure,
            config_deps: config_deps.clone(),
            target: target.clone(),
            state: ConfigureState::default(),
            provides: None,
            meta_name: String::new(),
            meta_version: String::new(),
            distname: String::new(),
            later_deps: vec![],
            later: None,
            built: None,
        }));
        if skip_configure {
            w.deps_ok = true;
            return self.build_configure(w);
        }
        // a dist waits on these before it can configure: they go first
        self.deps_await(w, &target, config_deps, true, Engine::build_configure)
    }

    /// The configure requirements are there: configure
    fn build_configure(&self, mut w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let (Some(dir), Some(b)) = (w.dir.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        crate::trace::mark(|| format!("configurable {}", crate::paths::file_name(&dir)));
        if !b.static_install {
            return Next::Cpu(w, StepKind::Configure, Engine::build_configure_run);
        }
        w.job.chat("Distribution opts in x_static_install: 1\n");
        w.job.start(Step::Configure(b.target.clone()));
        let ok = crate::static_install::write_mymeta(&dir);
        w.job.ok(if ok { "OK" } else { "N/A" });
        b.state = ConfigureState { configured: true, configured_ok: ok, use_module_build: false, cpanfile: None };
        self.build_deps(w)
    }

    /// Makefile.PL or Build.PL, holding a build slot
    fn build_configure_run(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        let job = &mut w.job;
        job.start(Step::Configure(b.target.clone()));
        let st = self.configure_this(job, &dist, &dir, &b.meta);
        if !st.configured_ok {
            job.record_failure(&format!("Configuring {}", b.target));
        }
        if st.configured_ok
            && let Some(a) = &job.pref
            && let Err(e) = crate::distroprefs::add_depends(a, &dir)
        {
            job.fail(&format!("Adding the depends of distroprefs {} to MYMETA.json failed: {e}", a.label), false);
        }
        job.ok(if st.configured_ok { "OK" } else { "N/A" });
        b.state = st;
        Next::Go(w, Engine::build_deps)
    }

    /// Configured: what MYMETA says the dist needs to build, test and run
    fn build_deps(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(mut b)) = (w.dir.clone(), w.dist.clone(), w.build.take()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let (id, depth) = (w.id, w.depth);
        let stuff = w.module.clone();
        let stuff = stuff.as_str();
        let job = &mut w.job;
        // provides, as cpanm does it: after configure, before the build generates files
        // (an artifact needs them whatever its source: they're how it's found again)
        b.provides = Some(self.provides_for(dir, &b.meta));

        // a dry run's plan (`--format plan`) has the test requirements only with tests on, as
        // the install would
        let want_phases: Vec<&str> = if self.opts.notest { vec!["build", "runtime"] } else { vec!["build", "test", "runtime"] };

        let mut deps = match &b.state.cpanfile {
            Some(cf) => {
                let feats = self.features_from(&cf.features, depth);
                // a conflict in the cpanfile, between a feature and the rest or between
                // phases, fails as CPAN::Meta::Requirements croaks in cpanm
                let prereqs = match cf.prereqs_with(&feats) {
                    Ok(p) => p,
                    Err(e) => {
                        job.fail(&format!("{e:#}"), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                };
                let reqs = match prereqs.merged_requirements(&want_phases, "requires", Some("the cpanfile")) {
                    Ok(r) => r,
                    Err(e) => {
                        job.fail(&e, true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                };
                *self.cpanfile_requirements.lock().unwrap() = Some(reqs);
                // the cpanfile's requires merged above; its recommends and suggests here
                match deps_from_prereqs(&prereqs, &want_phases, &self.opts.install_types) {
                    Ok(d) => d,
                    Err(e) => {
                        job.fail(&format!("the cpanfile: {e}"), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                }
            }
            // a dry run's dist whose configure failed: the plan is its META's requirements,
            // not a MYMETA the failed Makefile.PL may have left half written
            None if self.opts.scandeps && !b.state.configured_ok && !b.skip_configure => {
                let feats = self.features_for(&b.meta, depth);
                match b.meta.effective_prereqs(&feats).and_then(|p| deps_from_prereqs(&p, &want_phases, &self.opts.install_types)) {
                    Ok(d) => d,
                    Err(e) => {
                        job.fail(&format!("{}: {e}", dist.distvname), true);
                        return Next::Done(w, DepOutcome::Failed);
                    }
                }
            }
            None => match self.find_prereqs(job, dir, &b.meta, depth, &want_phases, true) {
                Ok(d) => d,
                Err(e) => {
                    job.fail(&format!("{}: {e}", dist.distvname), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            },
        };
        if stuff.len() > 8 && stuff.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("Bundle::")) {
            deps.extend(bundle_deps(dir, stuff));
        }
        self.merge_with_cpanfile(&mut deps, b.state.cpanfile.is_some());
        if b.static_install && !self.opts.notest {
            // the static test runner uses TAP::Harness (cpanm adds this dependency too)
            deps.push(Dep::new("TAP::Harness::Env", "0", "requires").on(crate::store::phase::TEST));
        }
        b.meta_name = b.meta.name.clone();
        b.meta_version = b.meta.version.clone();
        if let Some((_, m)) = Meta::load_first(dir, &["MYMETA.json", "MYMETA.yml"])
            && !m.name.is_empty()
        {
            b.meta_name = m.name;
            b.meta_version = m.version;
        }
        if b.state.cpanfile.is_none() {
            self.drop_own_packages(job, dir, &b, &mut deps);
        }

        b.distname = if !b.meta_name.is_empty() { format!("{}-{}", b.meta_name, b.meta_version) } else { stuff.to_string() };

        if self.opts.scandeps {
            let name = if dist.distvname.is_empty() { b.distname.clone() } else { dist.distvname.clone() };
            let parent = self.task_parents.lock().unwrap().get(&id).copied();
            self.scan_nodes.lock().unwrap().push((id, parent, name, dist.pathname.clone()));
            if self.opts.scan_requirements {
                let reqs = b.config_deps.iter().chain(deps.iter()).filter(|d| d.module != "perl").cloned().collect();
                self.scan_reqs.lock().unwrap().insert(id, reqs);
            }
            if !b.state.configured_ok && !b.skip_configure {
                self.scan_unconfigured.lock().unwrap().insert(id);
            }
        }

        // an artifact without tests needs only its build requires to run make; the runtime
        // ones install alongside the build and must be done before the artifact is saved
        // (Moose's make would otherwise wait on Class::Load::XS's chain, which it doesn't use)
        let split = self.opts.notest
            && self.opts.jobs > 1
            && b.state.cpanfile.is_none()
            && !self.opts.scandeps
            && std::env::var_os("CARAVAN_NO_SPLIT_DEPS").is_none()
            && !self.opts.settings.disabled("split-deps");
        let deps = if split {
            // its phases merged above; the build phase's alone can't fail (nor warn again)
            let mut build = self.find_prereqs(job, dir, &b.meta, depth, &["build"], false).unwrap_or_default();
            self.merge_with_cpanfile(&mut build, false);
            let names: HashSet<String> = build.iter().map(|d| d.module.clone()).collect();
            let (now, later): (Vec<Dep>, Vec<Dep>) = deps.into_iter().partition(|d| names.contains(&d.module) || d.module == "perl");
            b.later_deps = later;
            now
        } else {
            deps
        };
        let distname = b.distname.clone();
        w.build = Some(b);
        self.deps_await(w, &distname, deps, false, Engine::build_ready)
    }

    /// What the build needs is there: build, with the requirements it only needs at run
    /// time installing alongside
    fn build_ready(&self, mut w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.as_mut()) else { return Next::Done(w, DepOutcome::Failed) };
        let (id, depth) = (w.id, w.depth);
        let job = &mut w.job;
        crate::trace::mark(|| format!("buildable {}", crate::paths::file_name(&dir)));

        if self.opts.scandeps {
            if !b.state.configured_ok && !b.skip_configure {
                // a target's plan is only what its META says, and the run fails; a
                // dependency's is marked in the plan
                if depth == 0 {
                    job.fail(&format!("Configuring {} failed, so its plan is only what its META says. See {} for details.", b.distname, self.log.current_path().display()), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
            return Next::Done(w, DepOutcome::Satisfied);
        }

        // another process built it while this one let go of the lock for the dependencies
        if job.build_lock.is_some()
            && let Some(prebuilt) = self.prebuilt(&dist)
        {
            job.build_lock = None;
            return self.prebuilt_start(w, prebuilt);
        }

        let later = std::mem::take(&mut b.later_deps);
        if !later.is_empty() {
            let mut rj = Job::new(&self.log);
            let mut dw = self.deps_begin(&mut rj, id, depth, &b.distname, later, false, Engine::build_later_done);
            dw.job = Some(rj);
            dw.unlock = true;
            b.later = Some(dw);
        }
        self.build_queue(w)
    }

    /// The build step: on a build slot, unless it runs no command (a static install
    /// without tests copies files)
    pub(super) fn build_queue(&self, w: Box<Work>) -> Next {
        if w.build.as_ref().is_some_and(|b| b.static_install) && self.opts.notest {
            return self.build_run(w);
        }
        // the compiler probe, before the step waits for its slot
        if let Some(dir) = &w.dir {
            self.quiet_cc_for(dir);
        }
        Next::Cpu(w, StepKind::Build, Engine::build_run)
    }

    fn build_run(&self, mut w: Box<Work>) -> Next {
        let built = self.run_build(&mut w);
        match w.build.as_mut() {
            Some(b) => b.built = built,
            None => return Next::Done(w, DepOutcome::Failed),
        }
        Next::Go(w, Engine::build_after)
    }

    /// Built: wait for the requirements that were installing alongside
    fn build_after(&self, mut w: Box<Work>) -> Next {
        match w.build.as_mut().and_then(|b| b.later.take()) {
            Some(dw) => {
                w.wait = Some(dw);
                self.deps_poll(w)
            }
            None => self.build_done(w),
        }
    }

    fn build_later_done(&self, w: Box<Work>) -> Next {
        if !w.deps_ok {
            return Next::Done(w, DepOutcome::Failed);
        }
        // it may have needed a runtime requirement it didn't declare for the build: once
        // more, with all of them there
        if w.build.as_ref().is_some_and(|b| b.built == Some(false)) {
            self.log.log("-> building again with the runtime requirements on @INC\n");
            return self.build_queue_again(w);
        }
        self.build_done(w)
    }

    fn build_queue_again(&self, w: Box<Work>) -> Next {
        if w.build.as_ref().is_some_and(|b| b.static_install) && self.opts.notest {
            return self.build_again(w);
        }
        Next::Cpu(w, StepKind::Build, Engine::build_again)
    }

    fn build_again(&self, mut w: Box<Work>) -> Next {
        let built = self.run_build(&mut w);
        match w.build.as_mut() {
            Some(b) => b.built = built,
            None => return Next::Done(w, DepOutcome::Failed),
        }
        Next::Go(w, Engine::build_done)
    }

    /// make (or ./Build, or the static build) and test; None when the dist has nothing to
    /// build it with
    pub(super) fn run_build(&self, w: &mut Work) -> Option<bool> {
        let (Some(dir), Some(b)) = (w.dir.clone(), w.build.as_ref()) else { return None };
        // counted while this build runs, so that other steps make way for it (efficiency-cores)
        let _running = crate::sync::lock(&self.state).long_build(w.id).then(|| LongBuild::start(&self.long_builds));
        let dir = dir.as_path();
        let (job, meta, distname) = (&mut w.job, &b.meta, b.distname.as_str());
        let perl = self.perl.path.to_string_lossy().into_owned();
        let building = Step::Build { dist: distname.to_string(), test: !self.opts.notest };
        Some(if b.static_install {
            job.start(building);
            self.static_build(job, dir, meta, distname)
        } else if b.state.use_module_build && dir.join("Build").is_file() {
            job.start(building);
            self.build(job, dir, meta, vec![perl.clone(), "./Build".into()])
                && self.test(job, dir, meta, vec![perl.clone(), "./Build".into(), "test".into()], distname)
        } else if dir.join("Makefile").exists() {
            job.start(building);
            self.make_build(job, dir, meta)
                && self.test(job, dir, meta, vec![self.make.clone(), "test".into()], distname)
        } else {
            let why = if b.state.configured && !b.state.configured_ok {
                format!("Configure failed for {distname}.")
            } else {
                if dir.join(".git").exists() {
                    // caravan builds a git checkout as it would a release tarball; it doesn't run
                    // the author's release tool
                    let tool = if dir.join("dist.ini").exists() { " (it looks like a Dist::Zilla repository)" } else if dir.join("minil.toml").exists() { " (it looks like a Minilla repository)" } else { "" };
                    format!("This git checkout has no Makefile.PL or Build.PL{tool}. caravan builds git sources as released dists: point `ref` at a branch or tag with the built dist.")
                } else {
                    "The distribution doesn't have a proper Makefile.PL/Build.PL".to_string()
                }
            };
            job.fail(&format!("{} See {} for details.", why, self.log.current_path().display()), true);
            return None;
        })
    }

    /// The build is over: save its artifact
    fn build_done(&self, mut w: Box<Work>) -> Next {
        let (Some(dir), Some(dist), Some(b)) = (w.dir.clone(), w.dist.clone(), w.build.take()) else { return Next::Done(w, DepOutcome::Failed) };
        let (dir, dist) = (dir.as_path(), &dist);
        let stuff = w.module.clone();
        let stuff = stuff.as_str();
        let job = &mut w.job;
        let Build { config_deps, provides, meta_name, meta_version, distname, built, .. } = *b;
        let Some(installed) = built else {
            crate::trace::mark(|| format!("done {}", crate::paths::file_name(dir)));
            return Next::Done(w, DepOutcome::Failed);
        };
        // a named source that may have made the module in its build: did it?
        if installed && let Some(after) = w.provides_after.take() {
            let found: Vec<String> = provides.as_ref().map(|p| p.keys().cloned().collect()).unwrap_or_default();
            self.named_check(stuff, &after.1, found, vec![dir.join("blib/lib"), dir.join("blib/arch")]);
        }
        let outcome = if installed {
            let module_name = crate::pmfile::find_module_name(dir).unwrap_or_else(|| crate::module_name::from_dist(&meta_name));
            let configure: serde_json::Map<String, serde_json::Value> = config_deps.iter().filter(|d| d.is_requirement() && d.module != "perl").map(|d| (d.module.clone(), serde_json::Value::from(crate::version::or_zero(&d.version)))).collect();
            // said once it's stored (the artifact moved into the repository, its meta
            // written), so an interrupt can't lose a dist reported installed (Carmel #6)
            let saved = self.save_meta(stuff, dist, dir, provides.unwrap_or_default(), &module_name, &meta_name, &meta_version, configure);
            if saved.is_ok() {
                job.ok("");
                job.emit(&Event::Finished { dist: &distname, how: Done::Built });
                self.built_dists.fetch_add(1, Ordering::SeqCst);
            }
            match saved {
                Ok(Some((artifact, ours))) => {
                    if ours {
                        crate::store::fix_staging_paths(&artifact, &self.staging_arch, &job.closure);
                    }
                    self.record_closure(&artifact, job);
                    DepOutcome::Artifact(artifact)
                }
                Ok(None) => DepOutcome::Satisfied,
                Err(e) => {
                    job.fail(&format!("Saving the artifact for {distname} failed: {e}"), true);
                    DepOutcome::Failed
                }
            }
        } else {
            let msg = failure_message(stuff, &self.log.current_path().display().to_string(), job.tests_failed, self.opts.force_flag);
            job.fail(&msg, true);
            DepOutcome::Failed
        };
        job.build_lock = None;
        crate::trace::mark(|| format!("done {}", crate::paths::file_name(dir)));
        Next::Done(w, outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_message_names_force_only_for_tests() {
        // a build failure has no --force
        assert_eq!(failure_message("Foo", "/l", false, true), "Installing Foo failed. See /l for details.");
        // failed tests, with -f where the command takes it
        assert_eq!(failure_message("Foo", "/l", true, true), "Foo's tests failed. See /l for details. Retry with -f to install it anyway.");
        assert_eq!(failure_message("Foo", "/l", true, false), "Foo's tests failed. See /l for details.");
    }
}
