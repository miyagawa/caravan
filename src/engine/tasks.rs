//! Tasks: one per module or dist asked for, from the request to its outcome.

use super::*;

/// --scandeps: (task, parent task, distvname, pathname)
pub(super) type ScanNode = (TaskId, Option<TaskId>, String, Option<String>);

impl Engine {
    /// A task ended: record its outcome, and the tasks that waited for it go on
    pub(super) fn finish(&self, id: TaskId, outcome: DepOutcome) {
        // poisoned by a task that panicked holding it: the others still have to finish
        let mut st = crate::sync::lock(&self.state);
        st.done.insert(id, outcome);
        st.waits.remove(&id);
        // with the state locked: a task about to wait for this one sees it done, or is woken
        self.sched.wake(id);
        drop(st);
        // the run itself, waiting for its targets
        self.cv.notify_all();
    }

    /// Ask for a requirement on behalf of `parent` (cpanm's install_module, to where the
    /// module is known): the task that installs it is started, or found ("Already tried").
    /// Returns the task to wait for, or None when the requirement is ready (`DepReq::outcome`).
    /// Asked again once that task is done.
    pub(super) fn req_poll(&self, req: &mut DepReq, parent: Option<TaskId>, depth: usize, urgent: bool) -> Option<TaskId> {
        loop {
            let waited = match req.state {
                ReqState::Ready(_) => return None,
                ReqState::Waiting { other, recheck } => {
                    let mut st = crate::sync::lock(&self.state);
                    let Some(outcome) = st.done.get(&other).cloned() else { return Some(other) };
                    if let Some(me) = parent
                        && let Some(w) = st.waits.get_mut(&me)
                    {
                        w.remove(&other);
                    }
                    if !recheck {
                        req.state = ReqState::Ready(outcome);
                        return None;
                    }
                    // this requirement narrowed what's wanted while `other` was still
                    // resolving, so its pick may not fit: look again
                    true
                }
                ReqState::New { waited } => waited,
            };
            let module = req.module.as_str();
            let mut st = self.state.lock().unwrap();
            let narrowed = !waited && st.work.want(module, req.version.as_deref());
            if let Some(&other) = st.modules.get(module) {
                // a requirement that rules out what the module resolved to: resolve it again
                // (the resolver picks the artifact that satisfies everything)
                let stale = (narrowed || waited) && st.work.stale(module);
                if !stale {
                    if !waited {
                        if urgent {
                            self.urgent.lock().unwrap().insert(other);
                        }
                        Job::new(&self.log).chat(&format!("Already tried {module}. Skipping.\n"));
                    }
                    let recheck = !waited && narrowed;
                    if let Some(outcome) = st.done.get(&other).cloned() {
                        if recheck {
                            req.state = ReqState::New { waited: true };
                            continue;
                        }
                        req.state = ReqState::Ready(outcome);
                        return None;
                    }
                    if let Some(me) = parent {
                        // a cycle: proceed as cpanm does (the dependency check afterwards decides)
                        if me == other || st.reaches(other, me) {
                            req.state = ReqState::Ready(DepOutcome::Satisfied);
                            return None;
                        }
                        st.waits.entry(me).or_default().insert(other);
                    }
                    req.state = ReqState::Waiting { other, recheck };
                    return Some(other);
                }
                st.work.requeue(module);
            }
            let id = st.new_task();
            st.modules.insert(module.to_string(), id);
            if let Some(p) = parent {
                st.waits.entry(p).or_default().insert(id);
            }
            drop(st);
            self.start_task(id, parent, req, depth, urgent);
            req.state = ReqState::Waiting { other: id, recheck: false };
            return Some(id);
        }
    }

    fn start_task(&self, id: TaskId, parent: Option<TaskId>, req: &DepReq, depth: usize, urgent: bool) {
        if urgent {
            self.urgent.lock().unwrap().insert(id);
        }
        self.sched.spawn(Box::new(Work::new(Job::new(&self.log), id, parent, req, depth, urgent)), Engine::task_start);
    }

    /// Start installing `dep` when nothing has yet, with no one waiting for it: a head start
    pub(super) fn start_ahead(&self, dep: &Dep, depth: usize, parent: Option<TaskId>, urgent: bool) {
        let mut st = self.state.lock().unwrap();
        if st.modules.contains_key(&dep.module) {
            return;
        }
        st.work.want(&dep.module, Some(&dep.version));
        let id = st.new_task();
        st.modules.insert(dep.module.clone(), id);
        if let Some(p) = parent {
            st.waits.entry(p).or_default().insert(id);
        }
        drop(st);
        self.start_task(id, parent, &DepReq::new(&dep.module, Some(&dep.version), Some(dep)), depth, urgent);
    }

    /// Ask for each of `reqs` (one after another when `sequential`); the tasks still to
    /// wait for, none when they're all ready
    pub(super) fn reqs_poll(&self, reqs: &mut [DepReq], parent: Option<TaskId>, depth: usize, urgent: bool, sequential: bool) -> Vec<TaskId> {
        let mut pending = vec![];
        for r in reqs.iter_mut() {
            if let Some(id) = self.req_poll(r, parent, depth, urgent) {
                pending.push(id);
                if sequential {
                    break;
                }
            }
        }
        pending
    }

    /// Install the run's targets, and wait for them: the one place a thread waits for tasks
    pub(super) fn await_targets(&self, targets: &[(String, Option<String>)], parallel: bool) -> Vec<DepOutcome> {
        let mut reqs: Vec<DepReq> = targets.iter().map(|(m, v)| DepReq::new(m, v.as_deref(), None)).collect();
        loop {
            let pending = self.reqs_poll(&mut reqs, None, 0, false, !parallel);
            if pending.is_empty() {
                return reqs.iter().map(DepReq::outcome).collect();
            }
            let mut st = crate::sync::lock(&self.state);
            while pending.iter().all(|i| !st.done.contains_key(i)) {
                st = self.cv.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }

    /// Wait for `other` on the task's behalf, and end with its outcome; as satisfied when
    /// waiting would close a cycle
    fn wait_one(&self, mut w: Box<Work>, other: TaskId) -> Next {
        let mut st = crate::sync::lock(&self.state);
        if let Some(o) = st.done.get(&other).cloned() {
            drop(st);
            return Next::Done(w, o);
        }
        if w.id == other || st.reaches(other, w.id) {
            drop(st);
            return Next::Done(w, DepOutcome::Satisfied);
        }
        st.waits.entry(w.id).or_default().insert(other);
        drop(st);
        w.waiting_on = Some(other);
        Next::Wait(w, vec![other], Engine::waited_one)
    }

    fn waited_one(&self, mut w: Box<Work>) -> Next {
        let outcome = w.waiting_on.take().and_then(|other| crate::sync::lock(&self.state).done.get(&other).cloned());
        Next::Done(w, outcome.unwrap_or(DepOutcome::Satisfied))
    }

    /// The task ends as the module it's installed as instead does
    fn redirect_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut r) = w.redirect.take() else { return Next::Done(w, DepOutcome::Failed) };
        match self.req_poll(&mut r, Some(w.id), w.depth, self.is_urgent()) {
            None => Next::Done(w, r.outcome()),
            Some(other) => {
                w.redirect = Some(r);
                Next::Wait(w, vec![other], Engine::redirect_poll)
            }
        }
    }

    /// A task's first step: the module is looked up, and what it resolves to fetched
    fn task_start(&self, mut w: Box<Work>) -> Next {
        if self.opts.scandeps
            && let Some(p) = w.parent
        {
            self.task_parents.lock().unwrap().insert(w.id, p);
        }
        // look up what every requirement seen so far allows, not just this one's
        if let Some(merged) = self.state.lock().unwrap().work.merged(&w.module) {
            w.version = Some(merged);
        }
        // a test hook: holds a module's lookup open, so another requirement on it arrives
        // while it resolves (tests/caravan/t/global_merge_inflight.t)
        if let Some(hold) = std::env::var_os("CARAVAN_TEST_HOLD_RESOLVE")
            && hold.to_str() == Some(w.module.as_str())
        {
            std::thread::sleep(Duration::from_secs(3));
        }
        // a test hook: a bug in a task (tests/caravan/t/task_panic.t)
        if std::env::var_os("CARAVAN_TEST_PANIC_INSTALL").is_some_and(|m| m.to_str() == Some(w.module.as_str())) {
            panic!("CARAVAN_TEST_PANIC_INSTALL {}", w.module);
        }
        self.module_start(w)
    }

    fn module_start(&self, mut w: Box<Work>) -> Next {
        let module = w.module.clone();
        let module = module.as_str();
        let version = w.version.clone();
        let version = version.as_deref();
        let dep = w.dep.clone();
        let dep = dep.as_ref();
        let depth = w.depth;
        let job = &mut w.job;
        // a project's requirement that's satisfied already (by core: its lib is
        // self-contained) is left alone, silently, unless forced. A git checkout's version
        // can't be compared, so it's built again
        let keep = self.opts.project && !self.opts.force && !self.picker.cpanfile.get().and_then(|cf| cf.options_for(module)).is_some_and(|o| o.git.is_some());
        if depth == 0 && keep {
            let (ok, local) = self.check_module(module, version.unwrap_or("0"));
            if ok {
                let installed = local.unwrap_or_default();
                job.emit(&Event::Satisfied { module, version: &installed, latest: false, quiet: true });
                job.chat(&format!("You have {module} ({installed})\n"));
                return Next::Done(w, DepOutcome::Satisfied);
            }
        }

        let _ = take_fetch_error();
        let ask = Ask { module, version, origin: dep.map(Dep::origin) };
        let mut errors = vec![];
        let dist = match self.picker.release(job, &ask) {
            Ok(Pick::Dist(d)) => Some(*d),
            Ok(Pick::Git { url, rev, commit }) => self.git_clone(job, &url, rev.as_deref(), commit.as_deref()),
            Err(miss) => {
                errors = miss.unreachable;
                None
            }
        };
        let Some(dist) = dist else {
            let what = match version {
                Some(v) => format!("{module} ({v})"),
                None => module.to_string(),
            };
            job.emit(&Event::ResolveFailed { module });
            // no source could be asked: the network, not CPAN, is why (the main CLI
            // says it in its error)
            if !errors.is_empty() {
                let list: String = errors.iter().map(|e| format!("\n!   {e}")).collect();
                job.diag(&format!("! Couldn't reach any source to look {module} up:{list}\n"), !self.opts.project);
                self.unreachable.lock().unwrap().insert(module.to_string(), errors);
            }
            // a git target that didn't clone: the clone's failure said why (cpanminus #447)
            if let Some(e) = take_fetch_error() {
                self.fetch_failed.lock().unwrap().insert(module.to_string(), e);
                return Next::Done(w, DepOutcome::Failed);
            }
            // the main CLI explains a missing module itself
            job.fail(&format!("Couldn't find module or a distribution {what}"), !self.opts.project);
            return Next::Done(w, DepOutcome::Failed);
        };
        // a module the cpanfile takes from a url or git has no CPAN name: cpm names it by that
        let is_package = !module.is_empty() && module.split("::").all(|w| w.chars().next().is_some_and(|c| !c.is_ascii_digit()) && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let uri = (dist.distvname.is_empty() && is_package).then(|| dist.git.as_deref().or(dist.uris.first().map(String::as_str))).flatten();
        job.emit(&Event::Resolved { module, dist: &dist.distvname, pathname: dist.pathname.as_deref(), uri });
        // another package of a dist the cpanfile takes from git, a url or a dist path
        // (XML::SAX::DocumentLocator, with XML::SAX pinned to a repo): the pinned build, not
        // CPAN's, which would be built too and shadow it in the snapshot
        if dist.source == crate::dist::Source::Cpan
            && dep.is_none_or(|d| d.git.is_none() && d.url.is_none() && d.dist.is_none())
            && let Some(pinned) = self.picker.cpanfile.get().and_then(|cf| {
                cf.options.iter().find(|(m, o)| m.as_str() != module && (o.git.is_some() || o.url.is_some() || o.dist.is_some()) && crate::module_name::to_dist(m) == dist.dist).map(|(m, _)| m.clone())
            })
        {
            job.chat(&format!("{module} is in {}, which the cpanfile takes from elsewhere for {pinned}\n", dist.dist));
            w.redirect = Some(DepReq::new(&pinned, None, None));
            return self.redirect_poll(w);
        }
        // another package of a dist whose main module is asked for at a version this release
        // isn't (Test::Deep::NoTest, with Test::Deep@1.130 asked for): the release that
        // satisfies that, when it has the package at a version that fits, not a second
        // release of the dist whose files would go into the same lib (cpm #228, #265)
        let main = crate::module_name::from_dist(&dist.dist);
        let wanted = || self.state.lock().unwrap().work.merged(&main);
        if dist.source == crate::dist::Source::Cpan
            && dep.is_none_or(|d| d.git.is_none() && d.url.is_none() && d.dist.is_none())
            && main != module
            && let Some(req) = wanted()
            && !satisfy_version(&dist.version, &req)
        {
            job.chat(&format!("{module} is in {}, and {main} is wanted at {req}: trying that release first\n", dist.dist));
            w.redirect = Some(DepReq::new(&main, Some(&req), None));
            w.dist = Some(dist);
            return self.covered_poll(w);
        }
        w.dist = Some(dist);
        self.release_step(w)
    }

    /// Waits for the release the dist's main module is wanted at (`module_start`); done if
    /// it has the task's module at a version that fits, else the task's own pick is built
    fn covered_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut r) = w.redirect.take() else { return Next::Done(w, DepOutcome::Failed) };
        let outcome = match self.req_poll(&mut r, Some(w.id), w.depth, self.is_urgent()) {
            None => r.outcome(),
            Some(other) => {
                w.redirect = Some(r);
                return Next::Wait(w, vec![other], Engine::covered_poll);
            }
        };
        let want = w.version.clone().unwrap_or_default();
        let covered = match &outcome {
            DepOutcome::Artifact(dir) => crate::store::Artifact::load(dir).is_ok_and(|a| a.provides().get(&w.module).is_some_and(|v| satisfy_version(v.as_deref().unwrap_or("0"), &want))),
            DepOutcome::Satisfied => self.check_module(&w.module, &want).0,
            DepOutcome::Failed => false,
        };
        if covered {
            w.job.chat(&format!("{} is in {}'s release\n", w.module, r.module));
            return Next::Done(w, outcome);
        }
        self.release_step(w)
    }

    /// The release picked for the task's module: its build in the artifact repository is
    /// used, or it's fetched and built. Run again for an older release when this one needs
    /// a newer perl, and after waiting for another process that's building it.
    fn release_step(&self, mut w: Box<Work>) -> Next {
        let module = w.module.clone();
        let module = module.as_str();
        let version = w.version.clone();
        let version = version.as_deref();
        let id = w.id;
        let Some(mut dist) = w.dist.take() else { return Next::Done(w, DepOutcome::Failed) };
        let dir = {
            if let Some(v) = dist.module_version.clone().or_else(|| (!dist.version.is_empty()).then(|| dist.version.clone())) {
                self.state.lock().unwrap().work.choose(module, v);
            }

            // a dist with no CPAN name by what it's built from: two targets naming the same
            // archive (a path and a file: url) build it once
            let key = if dist.distvname.is_empty() { source_key(&dist) } else { Some(dist.distvname.clone()) };
            if let Some(key) = key {
                let mut st = self.state.lock().unwrap();
                match st.dists.get(&key) {
                    Some(&other) if other != id => {
                        drop(st);
                        // a second name for the same source: checked against what it has
                        if self.pinned(module) {
                            self.named_wait(module, &key);
                        }
                        w.job.chat(&format!("Already tried {}. Skipping.\n", if dist.distvname.is_empty() { module } else { &dist.distvname }));
                        return self.wait_one(w, other);
                    }
                    _ => {
                        st.dists.insert(key, id);
                    }
                }
            }

            if let Some(dmod) = dist.module.clone() {
                let mv = dist.module_version.clone().unwrap_or_default();
                if !satisfy_version(&mv, version.unwrap_or("0")) {
                    w.job.diag(&format!("Found {} {} which doesn't satisfy {}.\n", dmod, mv, version.unwrap_or("")), !self.opts.project);
                    return Next::Done(w, DepOutcome::Failed);
                }
                // up to date: the installed version is at least the release found, and (with a
                // version or range) satisfies it too. cpanm wants exactly the release found
                // there, which installs CPAN's Carp 1.50 over a core 1.52 for `Carp>=1.0`; an
                // older release goes in only when the range asks for it (`Foo@1.0`)
                let found = match &dist.module_version {
                    Some(v) if !v.is_empty() => v.as_str(),
                    _ => "0",
                };
                let (ok, local) = match version.filter(|v| !v.is_empty() && *v != "0") {
                    Some(want) => match self.check_module(&dmod, want) {
                        (true, local) => (satisfy_version(local.as_deref().unwrap_or("0"), found), local),
                        no => no,
                    },
                    None => self.check_module(&dmod, found),
                };
                if self.opts.skip_installed && ok {
                    let installed = local.unwrap_or_default();
                    w.job.emit(&Event::Satisfied { module: &dmod, version: &installed, latest: true, quiet: self.opts.project });
                    let msg = format!("{dmod} is up to date. ({installed})\n");
                    if self.opts.project {
                        w.job.chat(&msg);
                    } else {
                        w.job.diag(&msg, true);
                    }
                    return Next::Done(w, DepOutcome::Satisfied);
                }
            }

            if dist.dist == "perl" {
                w.job.diag(&format!("skipping {}\n", dist.pathname.clone().unwrap_or_default()), false);
                return Next::Done(w, DepOutcome::Satisfied);
            }

            // a release that needs a newer perl than the cpanfile's requires 'perl' fails, by
            // its build's MYMETA here, else by the archive's META once it's fetched
            if let Some(p) = self.prebuilt(&dist)
                && !self.picker.check_perl(&mut w.job, module, &dist, crate::store::load_meta(&p).as_ref())
            {
                return Next::Done(w, DepOutcome::Failed);
            }

            let pref = self.pref(&dist);
            if let Some(a) = pref.as_deref().filter(|a| a.disabled) {
                w.job.fail(&format!("{} is disabled by distroprefs {}", dist.distvname, a.label), true);
                return Next::Done(w, DepOutcome::Failed);
            }
            // not built yet: another process sharing the artifact repository may be building
            // it, so wait for that one and look again
            if self.prebuilt(&dist).is_none() {
                match self.lock_build(&dist) {
                    Ok(lock) => w.job.build_lock = lock,
                    Err(name) => {
                        if !std::mem::replace(&mut w.lock_announced, true) {
                            w.job.emit(&Event::WaitingForBuild { dist: &name });
                        }
                        w.dist = Some(dist);
                        return Next::Later(w, sched::LOCK_POLL, Engine::release_step);
                    }
                }
            }
            if let Some(prebuilt) = self.prebuilt(&dist) {
                w.job.build_lock = None;
                if self.any_named() {
                    let provides = crate::store::Artifact::load(&prebuilt).map(|a| a.provides().keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
                    self.named_check(module, &dist, provides, vec![prebuilt.join("blib/lib"), prebuilt.join("blib/arch")]);
                }
                if let Some(a) = &pref {
                    self.announce_pref(&mut w.job, &dist, a);
                }
                w.dist = Some(dist);
                return self.prebuilt_start(w, prebuilt);
            }

            if !std::mem::replace(&mut w.working, true) {
                w.job.emit(&Event::Working { module });
            }
            // its fetch, configure, build and tests go into its own log
            self.open_dist_log(&mut w.job, &dist, &dist.distvname);

            let dir = match dist.dir.clone() {
                // a pure-Perl build of a directory of the user's: in a clean copy of it, as a
                // compiled build there left blib/arch with its extension in it
                Some(d) if self.opts.pure_perl && !d.starts_with(&self.base) && !self.opts.scandeps => {
                    let copy = self.base.join(format!(".pure-perl-{}", sanitize(&d.to_string_lossy())));
                    match crate::store::clean_source_copy(&d, &copy) {
                        Ok(()) => Some(copy),
                        Err(e) => {
                            w.job.fail(&format!("Copying {} to build it pure-Perl failed: {e:#}", d.display()), true);
                            return Next::Done(w, DepOutcome::Failed);
                        }
                    }
                }
                // a dry run (`caravan lib install -n .`) configures the user's directory to read
                // its requirements: in a clean copy, so the checkout is left as it was
                Some(d) if self.opts.scandeps && !d.starts_with(&self.base) => {
                    let copy = self.base.join(format!(".plan-{}", sanitize(&d.to_string_lossy()))).join(d.file_name().unwrap_or(std::ffi::OsStr::new("dist")));
                    match crate::store::clean_source_copy(&d, &copy) {
                        Ok(()) => Some(copy),
                        Err(e) => {
                            w.job.fail(&format!("Copying {} to read its requirements failed: {e:#}", d.display()), true);
                            return Next::Done(w, DepOutcome::Failed);
                        }
                    }
                }
                Some(d) => Some(d),
                None => self.fetch_module(&mut w.job, &mut dist),
            };
            let Some(dir) = dir else {
                // refused, not failed: the job said why already
                if let Some(why) = take_refusal() {
                    let _ = take_fetch_error();
                    self.fetch_failed.lock().unwrap().insert(module.to_string(), format!("{REFUSED}{why}"));
                    return Next::Done(w, DepOutcome::Failed);
                }
                let why = take_fetch_error().unwrap_or_default();
                let name = if dist.distvname.is_empty() { dist.uris.first().map(|u| crate::log::redact_uri(u)).unwrap_or_default() } else { dist.distvname.clone() };
                // a url target's one cause names the url the message already does
                let why = why.strip_prefix(&format!("{name}: ")).filter(|w| !w.contains("; ")).map(str::to_string).unwrap_or(why);
                // the main CLI: a project command's error says why, once (`App::explain_missing`),
                // and -v and build.log have each url's own "Failed to download" line: this one
                // only marks the step, there
                let explained = self.opts.project;
                let shown = if why.is_empty() || explained { String::new() } else { format!(": {why}") };
                w.job.fail(&format!("Failed to fetch distribution {name}{shown}"), !explained);
                self.fetch_failed.lock().unwrap().insert(module.to_string(), why);
                return Next::Done(w, DepOutcome::Failed);
            };
            if !self.picker.check_perl(&mut w.job, module, &dist, Meta::shipped(&dir).as_ref()) {
                return Next::Done(w, DepOutcome::Failed);
            }
            dir
        };
        // a source named for the module: what it has (META's provides, else its packages,
        // or the module's file, indexed or not), before it's built or looked at. One that
        // may make the module in its build (a .pm.PL, no lib/) is checked after the build.
        // Each source is recorded, named or not, for the other names it's given
        if self.any_named() {
            let meta = Meta::shipped(&dir).unwrap_or_default();
            let provides: Vec<String> = self.provides_for(&dir, &meta).into_keys().collect();
            let has = has_module_file(&dir.join("lib"), module) || has_module_file(&dir, module);
            if self.opts.cmd != Cmd::Look && (!self.pinned(module) || !has && !provides.iter().any(|p| p == module)) && may_generate_modules(&dir) {
                w.provides_after = Some(Box::new((provides, dist.clone())));
            } else {
                self.named_check(module, &dist, provides, vec![dir.join("lib"), dir.clone()]);
            }
        }
        // a git repository or a directory: named once it's there
        let name = if dist.distvname.is_empty() { crate::paths::file_name(&dir) } else { dist.distvname.clone() };
        let source = Dist { dir: dist.dir.clone().or_else(|| Some(dir.clone())), ..dist.clone() };
        self.open_dist_log(&mut w.job, if dist.dir.is_some() || dist.git.is_some() || dist.pathname.is_some() || !dist.uris.is_empty() { &dist } else { &source }, &name);
        let job = &mut w.job;
        if let Some(a) = self.pref(&dist) {
            self.announce_pref(job, &dist, &a);
            if !a.patches.is_empty() {
                job.chat(&format!("Applying {} patch(es) from distroprefs {}\n", a.patches.len(), a.label));
                if let Err(e) = crate::distroprefs::apply_patches(&a, &dir, &|s| self.log.log(s)) {
                    job.fail(&format!("{e} to {} (distroprefs {}). See {} for details.", dist.distvname, a.label, self.log.current_path().display()), true);
                    return Next::Done(w, DepOutcome::Failed);
                }
            }
        }
        job.chat(&format!("Entering {}\n", dir.display()));

        // cpanm --look: a shell in the unpacked distribution
        if self.opts.cmd == Cmd::Look {
            let Some(shell) = crate::platform::user_shell() else {
                job.fail("Can't look: SHELL isn't set", true);
                return Next::Done(w, DepOutcome::Failed);
            };
            job.diag(&format!("Entering {} with {shell}\n", dir.display()), true);
            crate::event::stop_live_line();
            let ok = crate::platform::run_interactive(std::process::Command::new(&shell).current_dir(&dir)).is_ok_and(|s| s.success());
            return Next::Done(w, if ok { DepOutcome::Satisfied } else { DepOutcome::Failed });
        }

        w.dist = Some(dist);
        w.dir = Some(dir);
        self.build_start(w)
    }
}
