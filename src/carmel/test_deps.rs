//! `bead test-deps`: the test suites of the resolved dependencies, run against exactly that set.

use super::*;

impl App {
    /// Run the test suites of the resolved dependency set against exactly that set.
    pub(super) fn cmd_test_deps(&self, args: &[String]) -> Result<()> {
        let mut jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let mut only: Vec<String> = vec![];
        let mut timeout = std::time::Duration::from_secs(30 * 60);
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--timeout" {
                let v = it.next().ok_or_else(|| usage_or(crate::UsageError::missing_value("--timeout <SECONDS>"), "--timeout needs seconds\n"))?;
                let secs: u64 = v.parse().map_err(|_| usage_or(crate::UsageError::invalid_value(v, "--timeout <SECONDS>", "it's a number of seconds"), "--timeout needs seconds\n"))?;
                timeout = std::time::Duration::from_secs(secs.max(1));
            } else if a == "-j" || a == "--jobs" {
                let v = it.next().ok_or_else(|| usage_or(crate::UsageError::missing_value("--jobs <JOBS>"), "-j needs a number\n"))?;
                jobs = v.parse().map_err(|_| usage_or(crate::UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"), "-j needs a number\n"))?;
            } else if let Some(v) = a.strip_prefix("-j") {
                jobs = v.parse().map_err(|_| usage_or(crate::UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"), &format!("bad -j {v}\n")))?;
            } else if is_main_cli() && a.starts_with('-') {
                return Err(anyhow::Error::new(crate::UsageError::unexpected(a, &["--jobs", "--timeout", "--cpanfile", "--quiet", "--verbose", "--help"], command_help("test-deps").unwrap_or_default())));
            } else {
                only.push(a.clone());
            }
        }

        let main = self.resolved()?;
        let snapshot = self.snapshot()?;
        let selected = |a: &Artifact| (only.is_empty() || only.iter().any(|o| a.provides_pkg(o) || &a.distname() == o)) && a.path.join("t").is_dir();

        // test requirements of the suites to run, resolved against the artifact repository (built if missing)
        let mut test_reqs = Requirements::default();
        {
            let repo = self.repo();
            for p in &main {
                if let Some(a) = repo.by_path(p)
                    && selected(a)
                    && let Some(meta) = a.meta()
                        && let Some(m) = meta.prereqs.get("test", "requires") {
                            for (module, r) in m {
                                test_reqs.add(module, r);
                            }
                        }
            }
        }
        let test_arts = self.resolve_and_build(test_reqs, snapshot.as_ref(), true)?.paths();
        // pin them: the snapshot gains the test requirements' dists, which installs then keep
        // (PER-75), so the next run tests against the same set
        if is_main_cli() && !self.frozen.get() {
            let repo = self.repo();
            let mut all: Vec<&Artifact> = main.iter().filter_map(|p| repo.by_path(p)).collect();
            for p in &test_arts {
                if let Some(a) = repo.by_path(p)
                    && !all.iter().any(|b| b.path == a.path)
                {
                    all.push(a);
                }
            }
            let before = snapshot_dist_keys(snapshot.as_ref());
            self.save_snapshot(&all)?;
            let after = snapshot_dist_keys(self.snapshot()?.as_ref());
            if before != after {
                println!("Pinned the test suites' requirements in cpanfile.snapshot:");
                if !crate::event::errors_only() {
                    for c in dist_changes(&before, &after, &HashSet::new()) {
                        println!("{}", c.line());
                    }
                }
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
        if is_main_cli() {
            let missing: Vec<&str> = only.iter().filter(|o| !targets.iter().any(|a| a.provides_pkg(o) || &a.distname() == *o)).map(|s| s.as_str()).collect();
            if !missing.is_empty() {
                bail!("No test suite for {} in the project's dependencies\n", missing.join(", "));
            }
        }
        if targets.is_empty() {
            println!("No test suites to run.");
            return Ok(());
        }
        let jobs = jobs.min(targets.len()).max(1);

        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let logdir = bead_home().join("work").join(format!("test-deps-{}.{}", now, std::process::id()));
        std::fs::create_dir_all(&logdir)?;
        if is_main_cli() {
            println!("Testing {} {} ({} at a time); logs in {}", targets.len(), if targets.len() == 1 { "dist" } else { "dists" }, jobs, logdir.display());
        } else {
            println!("---> Testing {} distributions ({} jobs), logs in {}", targets.len(), jobs, logdir.display());
        }

        let perl = self.perl().path.clone();
        let env_path = format!("{}{}", path.iter().map(|p| format!("{p}:")).collect::<String>(), std::env::var("PATH").unwrap_or_default());
        // bead's own: site_perl off @INC, as `bead exec` has it, so a suite only loads what
        // the project resolved (and perl's core library)
        let mut isolate = vec![];
        if is_main_cli() {
            let rt = exec_runtime("bead", BEAD_RUNTIME)?;
            let rt = rt.display().to_string();
            let perl = self.perl();
            let hide = perl.hidden_inc(self.core().keys());
            // -I in PERL5OPT too, unless the path has whitespace (perl splits PERL5OPT on it),
            // for a test that clears PERL5LIB
            let opt = if rt.contains(char::is_whitespace) { "-MBead::Isolate".to_string() } else { format!("-I{rt} -MBead::Isolate") };
            isolate = vec![("PERL5OPT".to_string(), opt), ("BEAD_HIDE_INC".to_string(), hide.join(":"))];
            inc.insert(0, rt);
        }
        let perl5lib = inc.join(":");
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
                    let ws = logdir.join(&name);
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
                            println!("Testing {name} ... OK ({secs:.1}s)");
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
            if is_main_cli() {
                println!("All {} passed", targets.len());
            } else {
                println!("---> All {} distributions passed.", targets.len());
            }
            Ok(())
        } else if is_main_cli() {
            bail!("{} of {} failed: {}\n", failed.len(), targets.len(), failed.join(", "));
        } else {
            bail!("---> {} of {} distributions failed: {}\n", failed.len(), targets.len(), failed.join(", "));
        }
    }
}

/// `isolate`: PERL5OPT and BEAD_HIDE_INC for Bead::Isolate; empty, the shell's PERL5OPT is
/// dropped and nothing set in its place
#[allow(clippy::too_many_arguments)]
pub(super) fn run_tests(perl: &Path, dir: &Path, files: &[String], perl5lib: &str, path: &str, isolate: &[(String, String)], log: &Path, timeout: std::time::Duration) -> crate::runner::Outcome {
    let Ok(logger) = crate::log::Logger::new(log, true, false, crate::event::Ui::Compat) else { return crate::runner::Outcome::Failed };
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
        env_remove: if isolate.is_empty() { vec!["PERL5OPT".into()] } else { vec![] },
    };
    crate::runner::run(&logger, &spec, Some(timeout))
}
