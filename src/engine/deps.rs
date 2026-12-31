//! A build's dependencies: read from its metadata, asked for, and waited on.

use super::*;

#[derive(Clone, Debug)]
pub struct Dep {
    pub module: String,
    pub version: String,
    pub original_version: Option<String>,
    pub typ: String, // requires / recommends / suggests
    /// cpanfile options: where to get it from
    pub dist: Option<String>,
    pub mirror: Option<String>,
    pub url: Option<String>,
    /// cpanfile `git => URL, ref => REF`
    pub git: Option<String>,
    pub git_ref: Option<String>,
    /// the phases that ask for it (`store::phase` bits)
    pub phases: u8,
}

impl Dep {
    pub(super) fn new(module: &str, version: &str, typ: &str) -> Dep {
        Dep { module: module.into(), version: version.into(), original_version: None, typ: typ.into(), dist: None, mirror: None, url: None, git: None, git_ref: None, phases: 0 }
    }
    pub(super) fn on(mut self, phase: u8) -> Dep {
        self.phases = phase;
        self
    }
    pub(super) fn is_requirement(&self) -> bool {
        self.typ == "requires"
    }
    pub(super) fn requires_version(&self) -> &str {
        self.original_version.as_deref().unwrap_or(&self.version)
    }
    /// Where it says the module comes from
    pub(super) fn origin(&self) -> Origin<'_> {
        Origin { dist: self.dist.as_deref(), mirror: self.mirror.as_deref(), url: self.url.as_deref(), git: self.git.as_deref(), git_ref: self.git_ref.as_deref() }
    }
    pub(super) fn merge_with(&mut self, reqs: &mut Requirements) {
        self.original_version = Some(self.version.clone());
        if reqs.try_add(&self.module, &self.version).is_err() {
            // a warning; CPAN::Meta::Check reports the real error later
            crate::event::warn(&format!("Can't merge requirements for {}: '{}' and '{}'", self.module, self.version, reqs.get(&self.module).unwrap_or("0")));
        }
        self.version = reqs.map.get(&self.module).cloned().unwrap_or_else(|| self.version.clone());
    }
}

/// The dependencies of these phases, of each relationship caravan installs (`types`: requires,
/// and recommends or suggests when asked; never conflicts), merged as cpanm's
/// merged_requirements: Err on a requirement two phases can't share, or one that doesn't
/// parse, for the caller to fail the dist with (cpanm croaks).
pub(super) fn deps_from_prereqs(prereqs: &Prereqs, phases: &[&str], types: &[String]) -> Result<Vec<Dep>, String> {
    let mut deps = vec![];
    for typ in types {
        for (module, ver) in prereqs.merged_requirements(phases, typ, None)?.map {
            let on = phases.iter().filter(|p| prereqs.get(p, typ).is_some_and(|m| m.contains_key(&module))).fold(0, |b, p| b | crate::store::phase::bit(p));
            deps.push(Dep::new(&module, &ver, typ).on(on));
        }
    }
    Ok(deps)
}

/// cpanm's bundle_deps: the modules listed in the `=head1 CONTENTS` POD of the bundle's .pm
/// (`Module [version] [- comment]` lines).
pub(super) fn bundle_deps(dir: &Path, module: &str) -> Vec<Dep> {
    fn pms(d: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if !p.file_name().is_some_and(|n| n == "blib" || n.to_string_lossy().starts_with('.')) {
                    pms(&p, out);
                }
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pm")) {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    pms(dir, &mut files);
    files.sort();
    let mut deps = vec![];
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        // Module::Metadata's name: the first package statement
        let name = text.lines().find_map(|l| l.trim_start().strip_prefix("package ").map(|r| r.trim().trim_end_matches(';').split_whitespace().next().unwrap_or("").to_string()));
        if name.as_deref() != Some(module) {
            continue;
        }
        let mut in_contents = false;
        for line in text.lines() {
            if line.starts_with("=head") && line[5..].trim_start_matches(|c: char| c.is_ascii_digit()).trim_start().starts_with("CONTENTS") {
                in_contents = true;
            } else if line.starts_with('=') {
                in_contents = false;
            } else if in_contents {
                let mut w = line.split_whitespace();
                if let Some(m) = w.next() {
                    let v = w.next().filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) || (v.starts_with('.') && v[1..].starts_with(|c: char| c.is_ascii_digit())));
                    deps.push(Dep::new(m, v.unwrap_or("0"), "requires").on(crate::store::phase::RUNTIME));
                }
            }
        }
    }
    deps
}

/// M::B 0.38 and EUMM 6.58 for MYMETA, EU::Install 1.46 for local::lib
pub(super) fn upgrade_toolchain(deps: &mut Vec<Dep>) {
    let mut reqs = Requirements::default();
    reqs.add("Module::Build", "0.38");
    reqs.add("ExtUtils::MakeMaker", "6.58");
    reqs.add("ExtUtils::Install", "1.46");
    if let Some(d) = deps.iter_mut().find(|d| d.module == "ExtUtils::MakeMaker") {
        d.merge_with(&mut reqs);
    } else if deps.iter().any(|d| d.module == "Module::Build") {
        if let Some(d) = deps.iter_mut().find(|d| d.module == "Module::Build") {
            d.merge_with(&mut reqs);
        }
        if !deps.iter().any(|d| d.module == "ExtUtils::Install") {
            deps.push(Dep::new("ExtUtils::Install", "0", "requires").on(crate::store::phase::CONFIGURE));
        }
        if let Some(d) = deps.iter_mut().find(|d| d.module == "ExtUtils::Install") {
            d.merge_with(&mut reqs);
        }
    }
}

impl Engine {
    /// Install `deps` for the task, then go on with `then`, which finds in `deps_ok`
    /// whether they all installed (when not, the bailout is already said)
    pub(super) fn deps_await(&self, mut w: Box<Work>, target: &str, deps: Vec<Dep>, urgent: bool, then: Cont) -> Next {
        let dw = self.deps_begin(&mut w.job, w.id, w.depth, target, deps, urgent, then);
        w.wait = Some(dw);
        self.deps_poll(w)
    }

    /// The dependencies among `deps` that need installing (cpanm's install_deps), started:
    /// all at once, or the first of them with `-j1`. `urgent`: the dist can't configure
    /// without them, so they go first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn deps_begin(&self, job: &mut Job, id: TaskId, depth: usize, target: &str, deps: Vec<Dep>, urgent: bool, then: Cont) -> DepWait {
        let mut install: Vec<&Dep> = vec![];
        let mut seen = HashSet::new();
        let mut fail = vec![];
        for dep in &deps {
            if seen.contains(&dep.module) {
                continue;
            }
            if dep.module == "perl" {
                if dep.is_requirement() && !self.check_perl_version(&dep.version) {
                    job.diag(&format!("Needs perl {}, you have {}\n", dep.version, self.perl.version), false);
                    fail.push("perl".to_string());
                    self.failures.lock().unwrap().perl_needed.insert(target.to_string(), dep.version.clone());
                }
            } else if self.should_install(job, &dep.module, &dep.version) {
                install.push(dep);
                seen.insert(dep.module.clone());
            }
        }

        if !install.is_empty() {
            // cpanm prints this unless --quiet; caravan shows it with --verbose (the main CLI's -v), since
            // most dependencies come from the artifact repository and the line is mostly noise
            job.detail(&format!("==> Found dependencies: {}\n", install.iter().map(|d| d.module.as_str()).collect::<Vec<_>>().join(", ")));
        }

        // this job's build lock isn't held while it waits for others (one of them may be
        // waiting for it, in another process)
        let held = if install.is_empty() { None } else { job.build_lock.take().map(|l| l.release()) };
        let mut reqs: Vec<DepReq> = install.iter().map(|d| DepReq::new(&d.module, Some(&d.version), Some(d))).collect();
        let sequential = reqs.len() == 1 || self.opts.jobs == 1;
        let urgent = !self.opts.settings.disabled("config-first") && (urgent || self.is_urgent());
        self.reqs_poll(&mut reqs, Some(id), depth + 1, urgent, sequential);
        DepWait { reqs, fail, sequential, urgent, held, announced: false, unlock: false, job: None, target: target.to_string(), then }
    }

    /// The task's dependencies are done, or some are: wait for the rest, then take the
    /// build lock again and go on
    pub(super) fn deps_poll(&self, mut w: Box<Work>) -> Next {
        let Some(mut dw) = w.wait.take() else { return Next::Done(w, DepOutcome::Failed) };
        let pending = self.reqs_poll(&mut dw.reqs, Some(w.id), w.depth + 1, dw.urgent, dw.sequential);
        if !pending.is_empty() {
            if dw.unlock {
                w.job.build_lock = None;
            }
            w.wait = Some(dw);
            return Next::Wait(w, pending, Engine::deps_poll);
        }
        if let Some((path, name)) = dw.held.take() {
            match self.take_build_lock(&path, &name) {
                Ok(lock) => w.job.build_lock = lock,
                // another process took it meanwhile: it's building the dist
                Err(_) => {
                    if !std::mem::replace(&mut dw.announced, true) {
                        w.job.emit(&Event::WaitingForBuild { dist: &name });
                    }
                    dw.held = Some((path, name));
                    w.wait = Some(dw);
                    return Next::Later(w, sched::LOCK_POLL, Engine::deps_poll);
                }
            }
        }
        let mut own = dw.job.take();
        let job = own.as_mut().unwrap_or(&mut w.job);
        let (ok, fail) = self.deps_finish(job, &dw);
        if !ok {
            job.fail(&format!("Installing the dependencies failed: {}", fail.join(", ")), true);
            job.fail(&format!("Bailing out the installation for {}.", dw.target), true);
            self.failures.lock().unwrap().bailed.insert(dw.target.clone(), fail);
        }
        // what was installed for another job of the task (the requirements that install
        // alongside its build) is the task's
        if let Some(own) = own {
            for p in own.closure {
                if !w.job.closure.contains(&p) {
                    w.job.closure.push(p);
                }
            }
            w.job.providers.extend(own.providers);
        }
        w.deps_ok = ok;
        (dw.then)(self, w)
    }

    /// Whether the dependencies installed, and what didn't
    fn deps_finish(&self, job: &mut Job, dw: &DepWait) -> (bool, Vec<String>) {
        let mut fail = dw.fail.clone();
        if self.opts.scandeps {
            // `caravan lib install --dry-run` fails as the install would: a required module that
            // can't be found, or the perl a dist needs (nothing installed, so the outcomes decide)
            for r in &dw.reqs {
                if let Some(dep) = &r.dep
                    && dep.is_requirement()
                    && !r.outcome().ok()
                {
                    fail.push(format!("{} failed", dep.module));
                }
            }
            return (fail.is_empty(), fail);
        }
        // nothing was installed anywhere: the outcomes are the answer
        let closures = self.closures.lock().unwrap();
        for r in &dw.reqs {
            if let DepOutcome::Artifact(p) = r.outcome() {
                for a in closures.get(&p).map(|c| c.as_slice()).unwrap_or(std::slice::from_ref(&p)) {
                    if !job.closure.contains(a) {
                        job.closure.push(a.clone());
                    }
                }
            }
        }
        drop(closures);
        for r in &dw.reqs {
            let Some(dep) = &r.dep else { continue };
            let o = r.outcome();
            let to = match &o {
                DepOutcome::Artifact(p) => Some(Some(p.clone())),
                DepOutcome::Satisfied => Some(None),
                DepOutcome::Failed => None,
            };
            if let Some(to) = to {
                job.providers.push(crate::resolve::Resolved { module: dep.module.clone(), req: dep.requires_version().to_string(), phases: dep.phases, to });
            }
            if dep.is_requirement() && !o.ok() {
                fail.push(format!("{} failed", dep.module));
            }
        }
        (fail.is_empty(), fail)
    }

    pub(super) fn features_for(&self, meta: &Meta, depth: usize) -> Vec<String> {
        self.features_from(&meta.features, depth)
    }

    pub(super) fn features_from(&self, features: &[crate::meta::Feature], depth: usize) -> Vec<String> {
        features
            .iter()
            .filter(|f| {
                if depth == 0 {
                    if let Some(v) = self.opts.features.get(&f.name) {
                        return *v;
                    }
                    if self.opts.features.get("__all").copied().unwrap_or(false) {
                        return true;
                    }
                }
                false
            })
            .map(|f| f.name.clone())
            .collect()
    }

    /// Menlo's merge_with_cpanfile: the root cpanfile's requirements and options apply to
    /// every dependency found later.
    pub(super) fn merge_with_cpanfile(&self, deps: &mut [Dep], is_cpanfile: bool) {
        if !is_cpanfile
            && let Some(reqs) = self.cpanfile_requirements.lock().unwrap().as_mut() {
                for d in deps.iter_mut() {
                    d.merge_with(reqs);
                }
            }
        if let Some(cf) = self.picker.cpanfile.get() {
            for d in deps.iter_mut() {
                if let Some(o) = cf.options_for(&d.module) {
                    if o.dist.is_some() {
                        d.dist = o.dist.clone();
                    }
                    if o.mirror.is_some() {
                        d.mirror = o.mirror.clone();
                    }
                    if o.url.is_some() {
                        d.url = o.url.clone();
                    }
                    if o.git.is_some() {
                        d.git = o.git.clone();
                        d.git_ref = o.git_ref.clone();
                    }
                }
            }
        }
    }

    /// A dist that lists its own packages as prereqs (Bundle::CPAN does) can't have them
    /// installed first: they're dropped, as cpanminus PR #503 does, when the dist has the
    /// package's own .pm file
    pub(super) fn drop_own_packages(&self, job: &mut Job, dir: &Path, b: &Build, deps: &mut Vec<Dep>) {
        // a .pm file that could hold the package, before reading packages (a perl run)
        let files = || crate::pmfile::list_files(dir);
        let own = match &b.provides {
            Some(p) => p.clone(),
            None => {
                let files = files();
                let maybe = deps.iter().any(|d| {
                    let path = crate::module_name::to_file(&d.module);
                    let leaf = d.module.rsplit("::").next().map(|l| format!("{l}.pm")).unwrap_or_default();
                    files.iter().any(|f| *f == path || f.ends_with(&format!("/{path}")) || *f == leaf)
                });
                if !maybe {
                    return;
                }
                self.provides_for(dir, &b.meta)
            }
        };
        // its own: the package's .pm is in the dist (Foo/Bar.pm, or Bar.pm at the top). A
        // package the dist declares in some other file (AppConfig-MyFile's MyFile.pm adds a
        // method to `package AppConfig`) belongs to another dist, which is still needed
        let is_own = |d: &Dep| {
            own.get(&d.module).is_some_and(|p| {
                let path = crate::module_name::to_file(&d.module);
                let leaf = path.rsplit('/').next().unwrap_or(&path);
                p.file == path || p.file.ends_with(&format!("/{path}")) || p.file == leaf
            })
        };
        let mut mine: Vec<String> = deps.iter().filter(|d| d.module != "perl" && is_own(d)).map(|d| d.module.clone()).collect();
        if mine.is_empty() {
            return;
        }
        mine.sort();
        mine.dedup();
        deps.retain(|d| !mine.contains(&d.module));
        let name = if b.meta_name.is_empty() { b.target.clone() } else { crate::module_name::from_dist(&b.meta_name) };
        job.chat(&format!("! {name} specifies its own modules as dependencies.\n! Omitting the following module(s) from the list of dependencies to be installed: {}.\n", mine.join(", ")));
    }

    /// cpanm's extract_meta_prereqs: the first of MYMETA.json, MYMETA.yml (then META.json,
    /// META.yml for a static META) that exists; if that one doesn't load, no deps. Features
    /// are chosen from that file's own (a Makefile.PL may add some to MYMETA).
    /// The dist's requirements in `phases`; `warn`: say so when configure wrote no MYMETA
    pub(super) fn find_prereqs(&self, job: &mut Job, dir: &Path, meta: &Meta, depth: usize, phases: &[&str], warn: bool) -> Result<Vec<Dep>, String> {
        let mut names = vec!["MYMETA.json", "MYMETA.yml"];
        if meta.dynamic_config == Some(false) {
            names.extend(["META.json", "META.yml"]);
        }
        if let Some(n) = names.into_iter().find(|n| dir.join(n).is_file()) {
            let p = dir.join(n);
            {
                job.chat(&format!("Checking dependencies from {n} ...\n"));
                if let Ok(mymeta) = Meta::load(&p) {
                    let feats = self.features_for(&mymeta, depth);
                    let mut prereqs = mymeta.effective_prereqs(&feats)?;
                    // Module::Install 1.04 bogus EUMM build requirement (cpanm #463)
                    if dir.join("inc/Module/Install.pm").exists() {
                        for phase in ["build", "test", "runtime"] {
                            if let Some(m) = prereqs.map.get_mut(&(phase.to_string(), "requires".to_string()))
                                && m.contains_key("ExtUtils::MakeMaker") {
                                    m.insert("ExtUtils::MakeMaker".into(), "0".into());
                                }
                        }
                    }
                    return deps_from_prereqs(&prereqs, phases, &self.opts.install_types);
                }
            }
        }
        // (with no build script at all, the caller says that instead)
        // always, naming the dist, as its dependencies are then left out
        if warn && (dir.join("Makefile.PL").exists() || dir.join("Build.PL").exists()) {
            let name = crate::paths::file_name(dir);
            job.fail(&format!("{name}: No MYMETA file is found after configure, so its dependencies aren't installed. Its toolchain is too old?"), true);
        }
        Ok(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deps_from_prereqs_merges_what_it_installs() {
        let mut p = Prereqs::default();
        p.add("runtime", "requires", "Bar", "== 1.0");
        p.add("test", "requires", "Bar", "2");
        p.add("runtime", "conflicts", "Gone", "== 1.0");
        p.add("build", "conflicts", "Gone", "< 0.5");
        p.add("runtime", "requires", "Net::HTTP", ">= 0, != 6.04");
        p.add("build", "requires", "Net::HTTP", "6");
        let all = ["requires".to_string(), "recommends".to_string(), "suggests".to_string()];
        // a dist's `conflicts` that can't merge fail nothing: they aren't merged
        let deps = deps_from_prereqs(&p, &["build", "runtime"], &all).unwrap();
        assert_eq!(deps.iter().map(|d| (d.module.as_str(), d.version.as_str())).collect::<Vec<_>>(), [("Bar", "== 1.0"), ("Net::HTTP", ">= 6, != 6.04")]);
        assert!(deps.iter().all(|d| d.module != "Gone"));
        assert_eq!(
            deps_from_prereqs(&p, &["build", "test", "runtime"], &all).unwrap_err(),
            "conflicting requirements for Bar: test requires >= 2, and runtime requires == 1.0 (exact specification 1.0 outside of range '2')"
        );
    }
}
