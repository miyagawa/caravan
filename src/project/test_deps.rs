//! `bead test-deps` (the main CLI's; Carmel has none): the test suites of the project's dependencies, run with the project's versions.

use super::*;
use anyhow::Context as _;

impl App {
    /// Run the test suites of the selected features' dependencies with the project's
    /// versions, and the test requirements they need on top, resolved for the run.
    pub(super) fn cmd_test_deps(&self, args: &[String]) -> Result<()> {
        let mut jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mut only: Vec<String> = vec![];
        // a suite's time without output: bead.toml's test-timeout (BEAD_TEST_TIMEOUT), 30
        // minutes without one; 0 is no limit
        let mut timeout = Some(self.ctx.settings.timeouts().test).filter(|s| *s > 0).map(std::time::Duration::from_secs);
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--timeout" {
                let v = it.next().ok_or_else(|| crate::UsageError::missing_value("--timeout <SECONDS>"))?;
                let secs: u64 = v.parse().map_err(|_| crate::UsageError::invalid_value(v, "--timeout <SECONDS>", "it's a number of seconds"))?;
                timeout = Some(std::time::Duration::from_secs(secs.max(1)));
            } else if a == "-j" || a == "--jobs" {
                let v = it.next().ok_or_else(|| crate::UsageError::missing_value("--jobs <JOBS>"))?;
                jobs = v.parse().map_err(|_| crate::UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"))?;
            } else if let Some(v) = a.strip_prefix("-j") {
                jobs = v.parse().map_err(|_| crate::UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"))?;
            } else if a.starts_with('-') {
                return Err(anyhow::Error::new(crate::help::unexpected(a, &["test-deps"])));
            } else {
                only.push(a.clone());
            }
        }

        // the suites: the selected features' requirements and what they need to configure,
        // build or run. The other features' dists stay pinned, and aren't tested.
        let graph = self.graph()?;
        let chosen = self.selected_features()?;
        let left_out: Vec<String> = self.cpanfile()?.features.iter().map(|f| f.name.clone()).filter(|n| !chosen.contains(n)).collect();
        let reqs = self.requirements_without(&[], &left_out)?;
        let main = graph.dependency_closure(|m| reqs.map.contains_key(m));
        let snapshot = self.snapshot()?;
        let selected = |a: &Artifact| (only.is_empty() || only.iter().any(|o| a.provides_pkg(o) || &a.distname() == o)) && a.path.join("t").is_dir();

        // the test requirements of the suites to run, and whose tests ask for each
        let mut test_reqs = Requirements::default();
        let mut why: HashMap<String, Vec<String>> = HashMap::new();
        {
            let repo = self.repo();
            for a in main.iter().filter_map(|p| repo.by_path(p)).filter(|a| selected(a)) {
                for (module, r) in a.test_requirements().map {
                    test_reqs.add(&module, &r);
                    why.entry(module).or_default().push(a.distname());
                }
            }
        }
        let why: HashMap<String, String> = why.into_iter().map(|(m, dists)| (m, format!("the tests of {}", dists.join(", ")))).collect();
        // resolved for this run, against the project's versions, which they can't change:
        // one release of a module goes on @INC, and cpanfile.snapshot isn't written
        if let Some(s) = &snapshot {
            let name = self.snapshot_path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "cpanfile.snapshot".into());
            let mut lock = crate::context::Locked::new(s.clone(), format!("the project's {name}"), &name, vec![]);
            lock.held.hint = format!("bead test-deps runs the suites with the project's versions ({name}) and doesn't change them: `bead update {{module}}` takes a newer release, where the cpanfile allows one.");
            let _ = self.test_lock.set(lock);
        }
        let test_arts = self.resolve_and_build(test_reqs, snapshot.as_ref(), Some(&why))?.paths();
        // what the suites use that the project doesn't pin
        if !self.ctx.lock_test_deps() && !crate::event::errors_only() {
            let pinned = graph.paths();
            if test_arts.iter().any(|p| !pinned.contains(p)) {
                println!("Test requirements resolved for this run only; lock-test-deps = true in bead.toml pins them");
            }
        }

        let repo = self.repo();
        let find = |p: &PathBuf| repo.by_path(p);
        let mut inc: Vec<String> = vec![];
        let mut path: Vec<String> = vec![];
        for p in main.iter().chain(test_arts.iter()) {
            if let Some(a) = find(p) {
                for l in a.nonempty_libs() {
                    let l = l.display().to_string();
                    if !inc.contains(&l) {
                        inc.push(l);
                    }
                }
                for b in a.nonempty_paths() {
                    path.push(b.display().to_string());
                }
            }
        }

        let targets: Vec<&Artifact> = main
            .iter()
            .filter_map(find)
            .filter(|a| selected(a))
            .collect();
        {
            let missing: Vec<&str> = only.iter().filter(|o| !targets.iter().any(|a| a.provides_pkg(o) || &a.distname() == *o)).map(|s| s.as_str()).collect();
            if !missing.is_empty() {
                bail!("No test suite for {} in the project's dependencies\n", missing.join(", "));
            }
        }
        // -q: only the failures
        let quiet = crate::event::errors_only();
        if targets.is_empty() {
            if !quiet {
                println!("No test suites to run.");
            }
            return Ok(());
        }
        let jobs = jobs.min(targets.len()).max(1);

        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        // directories of this run's own, as an engine run's are
        let workdir = crate::engine::new_run_dir(&bead_home().join("work"), "test-deps-", now)?;
        // BEAD_LOG_DIR: the logs there, the suites' workspaces in the work directory
        let logdir = match crate::log_dir() {
            Some(d) => crate::engine::new_run_dir(&d, "test-deps-", now).with_context(|| format!("BEAD_LOG_DIR: can't make a directory in {}", d.display()))?,
            None => workdir.clone(),
        };
        if !quiet {
            println!("Testing {} {} ({} at a time); logs in {}", targets.len(), if targets.len() == 1 { "dist" } else { "dists" }, jobs, logdir.display());
        }

        let perl = self.perl().path.clone();
        let env_path = format!("{}{}", path.iter().map(|p| format!("{p}{}", crate::platform::PATH_SEP)).collect::<String>(), std::env::var("PATH").unwrap_or_default());
        // bead's own: site_perl off @INC, as `bead exec` has it, so a suite only loads what
        // the project resolved (and perl's core library)
        let isolate = {
            let rt = exec_runtime("bead", BEAD_RUNTIME)?;
            let rt = rt.display().to_string();
            let perl = self.perl();
            let hide = perl.hidden_inc(self.core_names());
            // -I in PERL5OPT too, unless the path has whitespace (perl splits PERL5OPT on it),
            // for a test that clears PERL5LIB
            let opt = if rt.contains(char::is_whitespace) { "-MBead::Isolate".to_string() } else { format!("-I{rt} -MBead::Isolate") };
            inc.insert(0, rt);
            vec![("PERL5OPT".to_string(), opt), ("BEAD_HIDE_INC".to_string(), hide.join(crate::platform::PATH_SEP))]
        };
        let perl5lib = inc.join(crate::platform::PATH_SEP);
        let queue = std::sync::Mutex::new(targets.iter().map(|a| (a.distname(), a.path.clone())).collect::<Vec<_>>());
        let failed = std::sync::Mutex::new(vec![]);
        std::thread::scope(|s| {
            for _ in 0..jobs.max(1) {
                s.spawn(|| loop {
                    let Some((name, dir)) = queue.lock().unwrap().pop() else { break };
                    let files = crate::static_install::test_files(&dir, dir.join("Build.PL").exists());
                    if files.is_empty() {
                        continue;
                    }
                    let log = logdir.join(format!("{name}.log"));
                    let start = std::time::Instant::now();
                    // a disposable copy: suites write into their dist dir, and artifacts are immutable
                    let ws = workdir.join(&name);
                    let outcome = match crate::store::copy_tree(&dir, &ws) {
                        Ok(()) => run_tests(&perl, &ws, &files, &perl5lib, &env_path, &isolate, &log, timeout),
                        Err(e) => {
                            let _ = std::fs::write(&log, format!("! Couldn't copy {} to a workspace: {e:#}\n", dir.display()));
                            crate::runner::Outcome::Failed
                        }
                    };
                    let secs = start.elapsed().as_secs_f64();
                    match outcome {
                        crate::runner::Outcome::Ok => {
                            let _ = std::fs::remove_dir_all(&ws);
                            if !quiet {
                                println!("Testing {name} ... OK ({secs:.1}s)");
                            }
                        }
                        o => {
                            let how = if matches!(o, crate::runner::Outcome::TimedOut) { "TIMEOUT" } else { "FAIL" };
                            println!("Testing {} ... {} ({:.1}s) see {}", name, how, secs, log.display());
                            failed.lock().unwrap().push(name);
                        }
                    }
                });
            }
        });
        let failed = failed.into_inner().unwrap();
        if failed.is_empty() {
            if !quiet {
                println!("All {} passed", targets.len());
            }
            Ok(())
        } else {
            bail!("{} of {} failed: {}\n", failed.len(), targets.len(), failed.join(", "));
        }
    }
}

/// `isolate`: PERL5OPT and BEAD_HIDE_INC for Bead::Isolate, in place of the shell's PERL5OPT
#[allow(clippy::too_many_arguments)]
pub(super) fn run_tests(perl: &Path, dir: &Path, files: &[String], perl5lib: &str, path: &str, isolate: &[(String, String)], log: &Path, timeout: Option<std::time::Duration>) -> crate::runner::Outcome {
    // file only: a test runner emits no typed events, so it has nothing for BEAD_EVENTS
    let Ok(logger) = crate::log::Logger::file_only(log, false) else { return crate::runner::Outcome::Failed };
    let mut argv = vec![
        perl.display().to_string(),
        "-MExtUtils::Command::MM".into(),
        "-MTest::Harness".into(),
        "-e".into(),
        "undef *Test::Harness::Switches; test_harness(0, 'blib/lib', 'blib/arch')".into(),
    ];
    argv.extend(files.iter().cloned());
    let env = [("PERL5LIB", perl5lib), ("PATH", path), ("PERL_DL_NONLAZY", "1"), ("PERL_USE_UNSAFE_INC", "1"), ("NONINTERACTIVE_TESTING", "1"), ("PERL_MM_USE_DEFAULT", "1")];
    let spec = crate::runner::Spec {
        argv: crate::runner::Argv::List(argv),
        cwd: dir.to_path_buf(),
        env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).chain(isolate.iter().cloned()).collect(),
        env_remove: vec![],
        interactive: false,
        stdin: false,
    };
    crate::runner::run(&logger, &spec, timeout)
}
