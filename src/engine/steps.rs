//! The commands a build runs: their environment (`spec`), the compiler probe, configure
//! (Makefile.PL / Build.PL), make or ./Build, the static build, the tests, and the dist's
//! own install command for `caravan lib install --use-install-command`.

use super::*;

pub(super) const QUIET_CC_FLAG: &str = "-Wno-compound-token-split-by-macro";

/// A path for PERL_MM_OPT, escaped as local::lib does (`_mm_escape_path`): MakeMaker splits
/// the variable into words, so a path with a space is quoted
pub(super) fn mm_escape_path(path: &str) -> String {
    let p = path.replace('\\', "\\\\");
    if p.contains(' ') { format!("\"{}\"", p.replace(' ', "\\ ")) } else { p }
}

/// A path for PERL_MB_OPT (local::lib's `_mb_escape_path`)
pub(super) fn mb_escape_path(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\"))
}

/// The names MakeMaker knows a GNU make by, `gmake` first: Debian and Ubuntu have that one, macOS
/// has gnumake
const GNU_MAKES: [&str; 2] = ["gmake", "gnumake"];

/// `make` and `GNU_MAKES`, each where a step's PATH has it
type Makes = [Option<PathBuf>; 3];

fn makes_in(path: &std::ffi::OsStr) -> Makes {
    ["make", GNU_MAKES[0], GNU_MAKES[1]].map(|name| std::env::split_paths(path).find_map(|dir| crate::platform::runnable_in(&dir, name.as_ref())))
}

/// The first of `GNU_MAKES` that is the same GNU make as `make`. Homebrew's gmake is newer than
/// macOS's `make`, so the two have to say the same for -v.
fn gnu_make_name(makes: &Makes) -> Option<&'static str> {
    let version = |make: &Path| {
        let out = std::process::Command::new(make).arg("-v").stdin(std::process::Stdio::null()).output().ok()?;
        (out.status.success() && out.stdout.starts_with(b"GNU Make ")).then_some(out.stdout)
    };
    let [make, others @ ..] = makes;
    if others.iter().all(Option::is_none) {
        return None;
    }
    let make = version(make.as_ref()?)?;
    GNU_MAKES.into_iter().zip(others).find(|(_, p)| p.as_ref().is_some_and(|p| version(p).as_ref() == Some(&make))).map(|(name, _)| name)
}

impl Engine {
    /// Find out in the background whether this perl can build XS, the way ExtUtils::CBuilder
    /// does (compile and link a loadable object), once per perl and compiler; when it can,
    /// configure steps get Caravan::HasCompiler, which answers ExtUtils::HasCompiler's plain
    /// question without compiling again (~200ms each for Moose, Package-Stash, ...).
    pub(super) fn start_cc_probe(&self, cache_dir: &Path) {
        const CC_PROBE: &str = "my $ok = ExtUtils::CBuilder->new(quiet => 1)->have_compiler ? 1 : 0; \
            open my $f, '>', $ARGV[0] or exit 2; print $f $ok; close $f; rename $ARGV[0], $ARGV[1]; exit !$ok";
        if self.opts.pure_perl || std::env::var_os("CARAVAN_NO_CC_CACHE").is_some() || self.opts.settings.disabled("cc-probe") {
            return;
        }
        let cell = self.cc_ok.clone();
        let perl = self.perl.path.clone();
        let mtime = std::fs::metadata(&perl).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        let key = format!("{}\n{}\n{}\n{}\n{}", perl.display(), mtime, self.perl.cfg("cc"), std::env::var("SDKROOT").unwrap_or_default(), std::env::var("DEVELOPER_DIR").unwrap_or_default());
        let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3));
        // absolute: the probe runs in its directory
        let cache = std::path::absolute(cache_dir).unwrap_or_else(|_| cache_dir.to_path_buf()).join(format!("cc-probe-{hash:016x}"));
        let runtime = || crate::project::runtime_lib("hascompiler", &[("Caravan/HasCompiler.pm", include_str!("../runtime/Caravan/HasCompiler.pm"))]).ok();
        if let Ok(v) = std::fs::read_to_string(&cache) {
            let _ = cell.set(if v.trim() == "1" { runtime() } else { None });
            return;
        }
        if let Some(d) = cache.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // the probe writes the cache itself, so a caravan that's done first (one small dist)
        // still leaves the answer for the next run
        let tmp = crate::atomic::temp_path(&cache);
        // have_compiler writes compilet-XXXX.c in its working directory: not caravan's, where
        // the Makefile.PL of `caravan lib install ./` would take it for the dist's C source
        let mut cmd = std::process::Command::new(&perl);
        if let Some(d) = cache.parent() {
            cmd.current_dir(d);
        }
        let child = cmd
            .args(["-MExtUtils::CBuilder", "-e", CC_PROBE])
            .arg(&tmp)
            .arg(&cache)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        std::thread::spawn(move || {
            let ok = child.and_then(|mut c| c.wait()).is_ok_and(|s| s.success());
            crate::trace::mark(|| format!("compiler probe: {ok}"));
            let _ = cell.set(if ok { runtime() } else { None });
        });
    }

    pub(super) fn spec(&self, job: &Job, dir: &Path, argv: Vec<String>, extra_env: Vec<(String, String)>, args: Option<&String>) -> Spec {
        let mut env = self.env.clone();
        if !job.closure.is_empty() {
            // the dependencies' blibs first, then whatever PERL5LIB/PATH the lib setup gave
            let mut libs = vec![];
            let mut bins = vec![];
            for a in &job.closure {
                // a pure-Perl build's blib/arch has only MakeMaker's .exists files: left off,
                // each perl the step runs has one directory fewer to look through
                if self.arch_has_files(a) {
                    libs.push(a.join("blib/arch").display().to_string());
                }
                libs.push(a.join("blib/lib").display().to_string());
                if a.join("blib/script").is_dir() {
                    bins.push(a.join("blib/script").display().to_string());
                }
            }
            if let Some(old) = self.env_get("PERL5LIB").filter(|s| !s.is_empty()) {
                libs.push(old);
            }
            env.push(("PERL5LIB".into(), libs.join(path_sep())));
            if !bins.is_empty() {
                if let Some(old) = self.env_get("PATH") {
                    bins.push(old);
                }
                env.push(("PATH".into(), bins.join(path_sep())));
            }
        }
        // the target perl first in PATH, so `perl` in Makefiles and tests is the same perl
        if let Some(bin) = self.perl.path.parent() {
            let path = env.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).or_else(|| self.env_get("PATH")).unwrap_or_default();
            env.push(("PATH".into(), format!("{}{}{}", bin.display(), path_sep(), path)));
        }
        env.extend(extra_env);
        env.extend(job.build_env.iter().cloned());
        let argv = match args {
            Some(a) if !a.is_empty() => Argv::Shell(format!("{} {}", argv.iter().map(|s| runner::shell_quote(s)).collect::<Vec<_>>().join(" "), a)),
            _ => Argv::List(argv),
        };
        Spec { argv, cwd: dir.to_path_buf(), env, env_remove: vec![], interactive: false, stdin: false, utility: self.makes_way() }
    }

    /// Whether a step starting now makes way for a long build (`efficiency-cores`): one is
    /// running, and it isn't this step's own
    fn makes_way(&self) -> bool {
        self.long_builds.load(std::sync::atomic::Ordering::SeqCst) > 0 && !super::IN_LONG_BUILD.get() && !self.opts.settings.disabled("efficiency-cores")
    }

    /// A step timed out: say why, where the step's failure alone wouldn't tell a timeout
    /// from a failure
    pub(super) fn timed_out(&self, job: &mut Job, secs: u64) {
        job.fail(&runner::timeout_message(secs), true);
    }

    /// Run a configure or test command (the step that runs it holds a build slot)
    pub(super) fn run_step(&self, spec: &Spec, timeout: u64) -> Outcome {
        let t = if timeout > 0 && !self.opts.verbose && !spec.interactive { Some(Duration::from_secs(timeout)) } else { None };
        runner::run(&self.log, spec, t)
    }

    pub(super) fn configure_this(&self, job: &mut Job, dist: &Dist, dir: &Path, meta: &Meta, depth: usize) -> ConfigureState {
        // a cpanfile is the project's in a directory (or a git checkout) named as the
        // target; one shipped in a release (a tarball, a CPAN name) is the author's, and its
        // Makefile.PL is what says what the release needs (cpanminus #300)
        if let Some(cf_path) = self.root_cpanfile(dir, depth)
            && dist.dir.is_some()
        {
            // `caravan lib installdeps`: a `file:` mirror is from the cpanfile's directory, as a
            // project install takes it
            let loaded = CpanFile::load(&cf_path, Some(&self.perl.path)).and_then(|mut cf| {
                if self.opts.installdeps {
                    cf.absolute_mirrors(&cf_path)?;
                }
                Ok(cf)
            });
            return match loaded {
                Ok(cf) => {
                    let _ = self.picker.cpanfile.set(cf.clone());
                    ConfigureState { configured: true, configured_ok: true, use_module_build: false, cpanfile: Some(cf), declined: None }
                }
                Err(e) => {
                    job.fail(&e.to_string(), true);
                    ConfigureState { configured: true, configured_ok: false, ..Default::default() }
                }
            };
        }
        if self.opts.scandeps && meta.dynamic_config == Some(false) {
            // Menlo: configured_ok => exists $dist->{meta}{prereqs}
            return ConfigureState { configured: true, configured_ok: meta.has_prereqs, use_module_build: false, cpanfile: None, declined: None };
        }
        let mut st = ConfigureState::default();
        let pid = std::process::id().to_string();
        let mut mm_opt = self.env_get("PERL_MM_OPT").unwrap_or_default();
        // MakeMaker otherwise starts a shell and a second perl to check that $^X is a perl
        // (find_perl); the path is $^X already. It goes first, so the user's PERL= wins.
        // MakeMaker splits PERL_MM_OPT as a shell would, so a path with whitespace, a quote or
        // a backslash (Windows) is left out: a stray quote would drop the whole variable
        let perl_path = self.perl.path.to_string_lossy();
        if !self.opts.settings.disabled("mm-perl") && !perl_path.contains(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '\\')) {
            mm_opt = format!("PERL={perl_path} {mm_opt}");
        }
        let mut mb_opt = self.env_get("PERL_MB_OPT").unwrap_or_default();
        // no man pages: a build is for the artifact repository, and nothing installs them
        mm_opt.push_str(" INSTALLMAN1DIR=none INSTALLMAN3DIR=none");
        mb_opt.push_str(" --config installman1dir= --config installsiteman1dir= --config installman3dir= --config installsiteman3dir=");
        if self.opts.pure_perl {
            mm_opt.push_str(" PUREPERL_ONLY=1");
            mb_opt.push_str(" --pureperl-only");
        }
        let unsafe_inc = self.use_unsafe_inc(job, meta);
        let env = vec![
            ("PERL5_CPAN_IS_RUNNING".to_string(), pid.clone()),
            ("PERL5_CPANPLUS_IS_RUNNING".to_string(), pid.clone()),
            ("PERL5_CPANM_IS_RUNNING".to_string(), pid),
            ("PERL_MM_USE_DEFAULT".to_string(), "1".into()),
            ("PERL_MM_OPT".to_string(), mm_opt),
            ("PERL_MB_OPT".to_string(), mb_opt),
            ("PERL_USE_UNSAFE_INC".to_string(), unsafe_inc),
        ];
        let mut env = env;
        if let Some(a) = &job.pref {
            env.extend(a.env_for("pl"));
        }
        // the cpanfile's configure_args for this dist (else its distroprefs' pl.args), then
        // the run's --configure-args
        let own = job.configure_args.clone().or_else(|| job.pref.as_ref().and_then(|a| a.args_for("pl").cloned()));
        let args = own.as_ref();
        let perl = self.perl.path.to_string_lossy().into_owned();

        if dir.join("Build.PL").exists() {
            job.chat("Running Build.PL\n");
            let spec = self.with_has_compiler(self.spec(job, dir, vec![perl.clone(), "Build.PL".into()], env.clone(), args));
            match self.run_step(&spec, self.opts.settings.timeouts().configure) {
                Outcome::Ok => st.configured_ok = dir.join("Build").is_file() || declined(&mut st, "Build.PL"),
                Outcome::TimedOut => self.timed_out(job, self.opts.settings.timeouts().configure),
                Outcome::Failed => {}
            }
            st.use_module_build = true;
            st.configured = true;
        }
        if !st.configured_ok && dir.join("Makefile.PL").exists() {
            st.declined = None;
            job.chat("Running Makefile.PL\n");
            let mut spec = self.with_has_compiler(self.spec(job, dir, vec![perl, "Makefile.PL".into()], env, args));
            self.name_gnu_make(&mut spec);
            match self.run_step(&spec, self.opts.settings.timeouts().configure) {
                Outcome::Ok => st.configured_ok = dir.join("Makefile").exists() || declined(&mut st, "Makefile.PL"),
                Outcome::TimedOut => self.timed_out(job, self.opts.settings.timeouts().configure),
                Outcome::Failed => {}
            }
            if st.configured_ok {
                st.use_module_build = false;
            }
            st.configured = true;
        }
        // a tail is a failure's only if the configure failed: a Build.PL that failed or
        // declined before a Makefile.PL that worked isn't one
        match &mut st.declined {
            Some(d) if !st.configured_ok && !d.tail.is_empty() => runner::set_last_failure(std::mem::take(&mut d.tail)),
            _ if st.configured_ok => {
                runner::take_last_failure();
            }
            _ => {}
        }
        st
    }

    /// MAKE=gmake (or gnumake) for a Makefile.PL (`mm-make`): MakeMaker knows a GNU make by
    /// that name, and for one called `make` runs `make -v` through a shell for each kind of
    /// make it asks about. The name goes into the Makefile, whose `$(MAKE)` lines then run it,
    /// so it has to be the same make on the step's PATH, which has the perl's directory first.
    /// A MAKE somebody set stays.
    fn name_gnu_make(&self, spec: &mut Spec) {
        if !cfg!(unix) || self.make != "make" || self.opts.settings.disabled("mm-make") {
            return;
        }
        if std::env::var_os("MAKE").is_some() || spec.env.iter().any(|(k, _)| k == "MAKE") {
            return;
        }
        let path = spec.env.iter().rev().find(|(k, _)| k == "PATH").map(|(_, v)| v.into()).or_else(|| std::env::var_os("PATH")).unwrap_or_default();
        let makes = makes_in(&path);
        // the lock is held while the makes run, so the steps that wait don't run them again
        let name = *self.gnu_makes.lock().unwrap().entry(makes).or_insert_with_key(gnu_make_name);
        if let Some(name) = name {
            spec.env.push(("MAKE".into(), name.into()));
        }
    }

    /// A configure step's spec with Caravan::HasCompiler loaded, once the probe found a compiler.
    /// Its runtime goes first on PERL5LIB, and as -I in PERL5OPT only when its path has no
    /// whitespace: perl splits PERL5OPT on it, which would break every Makefile.PL there. A ':' in
    /// it (PERL5LIB's separator) leaves the step without it: it only saves time.
    pub(super) fn with_has_compiler(&self, mut spec: Spec) -> Spec {
        let Some(Some(rt)) = self.cc_ok.get() else { return spec };
        let rt = rt.to_string_lossy();
        if rt.contains(path_sep()) {
            return spec;
        }
        let last = |env: &[(String, String)], key: &str| env.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).or_else(|| std::env::var(key).ok()).unwrap_or_default();
        // -I too when the path allows it (no whitespace), so a step that resets PERL5LIB still finds it
        let inc = if rt.contains(char::is_whitespace) { String::new() } else { format!(" -I{rt}") };
        let lib = last(&spec.env, "PERL5LIB");
        let opt = last(&spec.env, "PERL5OPT");
        spec.env.push(("PERL5LIB".into(), if lib.is_empty() { rt.into_owned() } else { format!("{rt}{}{lib}", path_sep()) }));
        spec.env.push(("PERL5OPT".into(), format!("{opt}{inc} -MCaravan::HasCompiler").trim_start().to_string()));
        spec
    }

    pub(super) fn base_env(&self, job: &mut Job, meta: &Meta, test: bool) -> Vec<(String, String)> {
        let mut env = vec![
            ("PERL_MM_USE_DEFAULT".to_string(), "1".into()),
            ("PERL_USE_UNSAFE_INC".to_string(), self.use_unsafe_inc(job, meta)),
        ];
        if test {
            env.push(("NONINTERACTIVE_TESTING".into(), "1".into()));
        } else {
            env.extend(installer_running_env());
        }
        env
    }

    pub(super) fn use_unsafe_inc(&self, job: &mut Job, meta: &Meta) -> String {
        if let Ok(v) = std::env::var("PERL_USE_UNSAFE_INC") {
            return v;
        }
        if let Some(v) = &meta.x_use_unsafe_inc {
            job.chat(&format!("Distribution opts in x_use_unsafe_inc: {v}\n"));
            return v.clone();
        }
        "1".into()
    }

    /// Whether an artifact's blib/arch has a file other than MakeMaker's `.exists` markers
    pub(super) fn arch_has_files(&self, artifact: &Path) -> bool {
        fn any_file(dir: &Path) -> bool {
            std::fs::read_dir(dir).is_ok_and(|rd| rd.flatten().any(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { any_file(&e.path()) } else { e.file_name() != ".exists" }))
        }
        if let Some(&b) = self.arch_files.lock().unwrap().get(artifact) {
            return b;
        }
        let b = any_file(&artifact.join("blib/arch"));
        self.arch_files.lock().unwrap().insert(artifact.to_path_buf(), b);
        b
    }

    /// `make`, with -jN when CPUs are idle: N takes the build slots free right now (they're
    /// held while it runs), so a big XS dist at the end of the tree (Moose: 1.9s -> 0.9s)
    /// uses the machine. Not every Makefile is parallel-safe: a failed parallel make is
    /// retried serially.
    pub(super) fn make_build(&self, job: &mut Job, dir: &Path, meta: &Meta) -> bool {
        // a make run in this process does what the shortcuts do, and more
        let macros = if self.caravan_make_on() { vec![] } else { self.makemaker_macros(job, dir) };
        if self.opts.jobs > 1 && !self.opts.settings.disabled("make-j") {
            let quiet = self.quiet_cc_for(dir);
            // the step holds its own slot; the free ones go on top
            let extra = self.sched.try_extra(7);
            // at least -j4 even when every slot is taken: the -j is fixed when make starts,
            // and a long XS build (Moose's make: 0.66s at -j8, 1.7s plain) that happens to
            // start in a busy moment shouldn't run serially after the others finish
            let j = (extra.1 + 1).max(4.min(self.opts.jobs));
            if j > 1 {
                let ok = self.build_held(job, dir, meta, self.make_cmd(&macros, Some(j)), quiet);
                drop(extra);
                if ok {
                    return true;
                }
                let _ = crate::runner::take_last_failure();
                job.chat("Parallel make failed; retrying with plain make\n");
                self.log.log("-> parallel make failed; retrying with plain make\n");
            }
        }
        self.build(job, dir, meta, self.make_cmd(&macros, None))
    }

    /// The macros `make` gets for a Makefile MakeMaker wrote, each a shortcut that leaves the
    /// same blib tree with fewer processes (a macro on make's command line reaches
    /// sub-makes too):
    ///   - `MKPATH=mkdir -p` (`mm-shell`): EUMM's MKPATH is `perl -MExtUtils::Command -e
    ///     mkpath` (File::Path::mkpath, mode 0777 under the umask, as mkdir -p), run once per
    ///     blib directory, ~10 perl start-ups per dist;
    ///   - `NOOP=` (`mm-noop`), when `$(NOOP)` is only ever a recipe line of its own: make
    ///     runs nothing for an empty recipe, where it ran `true` about ten times per dist.
    ///
    /// And with `mm-dirs` the blib directories are made here, before make, when the
    /// Makefile's rules for them are exactly MakeMaker's: mkdir, chmod and touch for each
    /// of eight directories otherwise. `engine/makemaker.rs` has the conditions. The last
    /// two only for a make that's run as caravan runs it: extra arguments or make's own
    /// environment variables (a distroprefs' `make: args`, MAKEFLAGS) may set anything.
    pub(super) fn makemaker_macros(&self, job: &Job, dir: &Path) -> Vec<String> {
        let off = |name: &str| self.opts.settings.disabled(name);
        let mut macros = vec![];
        // the shortcuts are Unix shell commands and modes; MakeMaker's Windows Makefile is
        // left as it is
        if !cfg!(unix) || off("mm-shell") {
            return macros;
        }
        let Ok(text) = std::fs::read_to_string(dir.join("Makefile")) else { return macros };
        if !makemaker::is_makemaker(&text) {
            return macros;
        }
        macros.push("MKPATH=mkdir -p".to_string());
        let args = self.step_args(job, "make");
        let pref_env = job.pref.as_ref().map(|a| a.env_for("make")).unwrap_or_default();
        let make_env = ["MAKEFLAGS", "GNUMAKEFLAGS", "MAKEFILES", "MFLAGS", "MAKEOVERRIDES"].iter().any(|key| {
            let set = |env: &[(String, String)]| env.iter().any(|(k, v)| k == key && !v.is_empty());
            self.env_get(key).is_some_and(|v| !v.is_empty()) || set(&pref_env) || set(&job.build_env)
        });
        if args.is_some_and(|a| !a.is_empty()) || make_env {
            return macros;
        }
        if !off("mm-dirs")
            && let Some((mode, dirs)) = makemaker::blib_dirs(&text)
        {
            makemaker::make_blib_dirs(dir, mode, &dirs);
        }
        if !off("mm-noop") && makemaker::noop_is_own_line(&text) && makemaker::sub_makefiles_keep_noop(dir) {
            macros.push("NOOP=".to_string());
        }
        macros
    }

    /// Whether `make` runs in this process (`caravan-make`, which is asked for with `enable`). MakeMaker's Windows Makefile is
    /// for another make and another shell.
    pub(super) fn caravan_make_on(&self) -> bool {
        cfg!(unix) && self.opts.settings.enabled("caravan-make")
    }

    /// Run a `make ...` step with the make that's part of Caravan (`crate::make`), in this
    /// process: the same targets and recipes, without starting make, and without starting a
    /// process for the recipe lines it does itself. None when the step isn't a plain make
    /// (extra arguments from distroprefs go through a shell) or when that make refuses the
    /// Makefile: the system make then runs it, and finds done whatever was done here. If
    /// there's no system make, the step fails and says what the Makefile needs.
    pub(super) fn make_in_process(&self, job: &mut Job, spec: &Spec, timeout: Option<Duration>) -> Option<Outcome> {
        let Argv::List(argv) = &spec.argv else { return None };
        if !self.caravan_make_on() || argv.first() != Some(&self.make) {
            return None;
        }
        let args: Vec<String> = argv[1..].to_vec();
        let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os().filter(|(k, _)| !spec.env_remove.iter().any(|r| k == r.as_str())).collect();
        for (k, v) in &spec.env {
            env.retain(|(name, _)| name != k.as_str());
            env.push((k.into(), v.into()));
        }
        // the make a Makefile's own `$(MAKE)` falls back to, when it isn't one for this make
        env.push(("CARAVAN_SYSTEM_MAKE".into(), (&self.make).into()));
        let mut named = spec.clone();
        named.argv = Argv::List(["caravan".to_string(), "make".to_string()].into_iter().chain(args.iter().cloned()).collect());
        let refused: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        let outcome = runner::run_session(&self.log, &named, timeout, &|session| {
            let host = std::sync::Arc::new(MakeHost { session: session.clone(), perl: self.perl.path.clone(), config: self.make_perl_config.get_or_init(|| {
                let mut config = self.perl.config.clone();
                config.insert("inc".into(), self.perl.inc.join("\n"));
                std::sync::Arc::new(config)
            }).clone(), others: Default::default() });
            let req = crate::make::Request { cwd: spec.cwd.clone(), args: args.clone(), env: env.clone(), host, slots: None };
            Ok(match crate::make::run(req) {
                crate::make::Outcome::Done(status) => status == 0,
                crate::make::Outcome::Refused { why, .. } => {
                    *refused.lock().unwrap() = Some(why);
                    false
                }
            })
        });
        let Some(why) = refused.into_inner().unwrap() else { return Some(outcome) };
        // the step's time ran out while the jobs still running ended: that's how it ended
        if matches!(outcome, Outcome::TimedOut) {
            return Some(outcome);
        }
        let _ = crate::runner::take_last_failure();
        if crate::perl::which(&self.make).is_some() {
            self.log.log(&format!("-> caravan make leaves this Makefile to {}: {why}\n", self.make));
            return None;
        }
        let dist = spec.cwd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        job.fail(&format!("{dist}'s Makefile needs a full make, and there's no {} on PATH: {why}", self.make), true);
        Some(Outcome::Failed)
    }

    /// `make [-jN]` and its macros
    pub(super) fn make_cmd(&self, macros: &[String], j: Option<usize>) -> Vec<String> {
        let mut cmd = vec![self.make.clone()];
        if let Some(j) = j {
            cmd.push(format!("-j{j}"));
        }
        cmd.extend(macros.iter().cloned());
        cmd
    }

    /// Whether build steps tell clang, through its driver's CCC_OVERRIDE_OPTIONS (a leading
    /// `#` keeps it silent), not to warn about compound tokens split by a macro. Perl's
    /// headers set it off (STMT_START/STMT_END as `({ ... })`, the hash macros), and clang
    /// takes a while to print them all: Moose's make, 851 warnings and a 1.6MB log, takes
    /// ~0.58s -> ~0.46s at -j8, and each smaller XS dist's 10-40ms less. Only for a compiler
    /// that takes the flag without a word (an older clang would warn about an unknown
    /// option, and fail with -Werror; gcc ignores the variable), and not over the user's own
    /// CCC_OVERRIDE_OPTIONS.
    pub(super) fn mute_token_split(&self) -> bool {
        *self.cc_quiet.get_or_init(|| {
            if self.opts.settings.disabled("quiet-cc") || std::env::var_os("CCC_OVERRIDE_OPTIONS").is_some() || self.opts.pure_perl {
                return false;
            }
            let cc = self.perl.cfg("cc");
            let mut words = cc.split_whitespace();
            let Some(prog) = words.next() else { return false };
            std::process::Command::new(prog)
                .args(words)
                .args(["-Werror", QUIET_CC_FLAG, "-fsyntax-only", "-x", "c", crate::platform::NULL_DEVICE])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        })
    }

    /// Whether this build step mutes clang's token-split warnings: only a build that may
    /// compile C asks (the answer is a compiler probe, run once, which `build_queue` gets
    /// out of the way before the step takes its slot, so it isn't timed as a build)
    pub(super) fn quiet_cc_for(&self, dir: &Path) -> bool {
        build_may_compile(dir) && self.mute_token_split()
    }

    /// The build command (`make`, `./Build`); the step that runs it holds a build slot
    pub(super) fn build(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>) -> bool {
        let quiet = self.quiet_cc_for(dir);
        self.build_held(job, dir, meta, cmd, quiet)
    }

    /// `quiet` is `quiet_cc_for`'s answer
    pub(super) fn build_held(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, quiet: bool) -> bool {
        let mut env = self.base_env(job, meta, false);
        if quiet {
            env.push(("CCC_OVERRIDE_OPTIONS".into(), format!("#+{QUIET_CC_FLAG}")));
        }
        let args = self.step_args(job, "make");
        if let Some(a) = &job.pref {
            env.extend(a.env_for("make"));
        }
        let spec = self.spec(job, dir, cmd, env, args.as_ref());
        let t = if self.opts.settings.timeouts().build > 0 && !self.opts.verbose { Some(Duration::from_secs(self.opts.settings.timeouts().build)) } else { None };
        match self.make_in_process(job, &spec, t).unwrap_or_else(|| runner::run(&self.log, &spec, t)) {
            Outcome::Ok => true,
            Outcome::TimedOut => {
                self.timed_out(job, self.opts.settings.timeouts().build);
                false
            }
            Outcome::Failed => false,
        }
    }

    /// Build blib for a dist that opts in to static install (x_static_install: 1)
    pub(super) fn static_build(&self, job: &mut Job, dir: &Path, meta: &Meta, distname: &str) -> bool {
        if let Err(e) = crate::static_install::build(dir, meta, &self.perl.path, &Some(self.perl.cfg("startperl").to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("#!{}", self.perl.path.display()))) {
            job.fail(&format!("Static build failed: {e}"), true);
            return false;
        }
        self.log.log("Built blib statically\n");
        let files = crate::static_install::test_files(dir, true);
        if !files.is_empty() {
            let mut cmd = vec![
                self.perl.path.to_string_lossy().into_owned(),
                "-MExtUtils::Command::MM".into(),
                "-MTest::Harness".into(),
                "-e".into(),
                "undef *Test::Harness::Switches; test_harness(0, 'blib/lib', 'blib/arch')".into(),
            ];
            cmd.extend(files);
            if !self.test(job, dir, meta, cmd, distname) {
                return false;
            }
        }
        true
    }

    /// A step's extra arguments: its distroprefs' `args` for the phase, then the run's own
    pub(super) fn step_args(&self, job: &Job, phase: &str) -> Option<String> {
        job.pref.as_ref().and_then(|a| a.args_for(phase)).cloned()
    }

    pub(super) fn test(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, distname: &str) -> bool {
        if self.opts.notest {
            return true;
        }
        if let Some(a) = job.pref.clone().filter(|a| a.skip_test) {
            job.chat(&format!("Skipping the tests of {distname}, as distroprefs {} says\n", a.label));
            return true;
        }
        let mut env = self.base_env(job, meta, true);
        let args = self.step_args(job, "test");
        if let Some(a) = &job.pref {
            env.extend(a.env_for("test"));
        }
        let spec = self.spec(job, dir, cmd, env, args.as_ref());
        let timeout = self.opts.settings.timeouts().test;
        let t = if timeout > 0 && !self.opts.verbose && !spec.interactive { Some(Duration::from_secs(timeout)) } else { None };
        match self.make_in_process(job, &spec, t).unwrap_or_else(|| self.run_step(&spec, timeout)) {
            Outcome::Ok => true,
            other => {
                if matches!(other, Outcome::TimedOut) {
                    self.timed_out(job, self.opts.settings.timeouts().test);
                }
                if self.opts.force {
                    job.fail(&format!("Testing {distname} failed but installing it anyway."), false);
                    true
                } else {
                    job.tests_failed = true;
                    job.fail("", false);
                    false
                }
            }
        }
    }

    /// cpanm's install step: `make install` / `./Build install` with the install env and args
    /// of the dist's distroprefs, under sudo with --sudo, one at a time
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_install(&self, job: &mut Job, dir: &Path, meta: &Meta, cmd: Vec<String>, extra_env: Vec<(String, String)>, env_remove: &[&str]) -> bool {
        let mut env = vec![("PERL_USE_UNSAFE_INC".to_string(), self.use_unsafe_inc(job, meta))];
        env.extend(installer_running_env());
        env.extend(extra_env);
        if let Some(a) = &job.pref {
            env.extend(a.env_for("install"));
        }
        let args = self.step_args(job, "install");
        let mut spec = self.spec(job, dir, cmd, env, args.as_ref());
        spec.env.retain(|(k, _)| !env_remove.contains(&k.as_str()));
        spec.env_remove.extend(env_remove.iter().map(|k| k.to_string()));
        matches!(self.make_in_process(job, &spec, None).unwrap_or_else(|| runner::run(&self.log, &spec, None)), Outcome::Ok)
    }

    /// `caravan lib install --use-install-command`: the dist's own `make install` / `./Build
    /// install`, run in its build in the artifact repository through cpanm's install step
    /// (run_install), into the install base `base` (INSTALL_BASE / --install_base, as cpanm's
    /// -l/-L pass it) or, with None, the perl's site library. The build was configured for
    /// caravan's staging lib, so the destination's directories go on the command line.
    /// Ok(false): the build has neither a Makefile nor a Build script (a static install).
    pub fn install_command(&self, artifact: &Path, base: Option<&Path>) -> std::result::Result<bool, String> {
        let mut job = Job::new(&self.log);
        let meta = crate::store::load_meta(artifact).unwrap_or_default();
        let perl = self.perl.path.to_string_lossy().into_owned();
        let mb = artifact.join("Build").is_file();
        if !mb && !artifact.join("Makefile").exists() {
            return Ok(false);
        }
        let mut cmd = if mb { vec![perl, "./Build".into(), "install".into()] } else { vec![self.make.clone(), "install".into()] };
        let (env, remove): (Vec<(String, String)>, &[&str]) = match base {
            Some(b) => {
                let b = b.display().to_string();
                if mb {
                    cmd.push(format!("--install_base={b}"));
                } else {
                    cmd.push(format!("INSTALL_BASE={b}"));
                    // the .packlist ExtUtils::Install merges into the new one is the base's,
                    // not the same dist's in the perl's site library (whose files the base's
                    // .packlist would list, for `caravan lib uninstall` to refuse)
                    let arch = format!("{b}/lib/perl5/{}", self.perl.archname);
                    cmd.extend([format!("SITEARCHEXP={arch}"), format!("VENDORARCHEXP={arch}")]);
                }
                (vec![("PERL_MM_OPT".into(), format!("INSTALL_BASE={}", mm_escape_path(&b))), ("PERL_MB_OPT".into(), format!("--install_base {}", mb_escape_path(&b)))], &[])
            }
            None if mb => {
                // Module::Build reads PERL_MB_OPT on every run: caravan's own names the staging lib
                cmd.push("--install_base=".into());
                (vec![], &["PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT"])
            }
            None => {
                cmd.push("INSTALL_BASE=".into());
                for fam in ["", "SITE", "VENDOR"] {
                    for what in ["LIB", "ARCH", "BIN", "SCRIPT", "MAN1DIR", "MAN3DIR"] {
                        let var = match (fam, what) {
                            ("", "LIB") => "INSTALLPRIVLIB".to_string(),
                            ("", "ARCH") => "INSTALLARCHLIB".to_string(),
                            _ => format!("INSTALL{fam}{what}"),
                        };
                        let v = self.perl.cfg(&var.to_lowercase());
                        cmd.push(format!("{var}={}", if v.is_empty() && what.starts_with("MAN") { "none" } else { v }));
                    }
                }
                (vec![], &["PERL_MM_OPT", "PERL_MB_OPT", "PERL_LOCAL_LIB_ROOT"])
            }
        };
        let ok = self.run_install(&mut job, artifact, &meta, cmd, env, remove);
        if ok { Ok(true) } else { Err(format!("{} install failed. See {} for details.", if mb { "./Build" } else { "make" }, self.log.current_path().display())) }
    }
}

/// What a make run in this process gets from its step: the step's output and timeout
/// (`runner::Session`), and the target perl's `%Config`
#[cfg_attr(not(unix), allow(dead_code))]
struct MakeHost {
    session: std::sync::Arc<runner::Session>,
    perl: PathBuf,
    config: std::sync::Arc<HashMap<String, String>>,
    /// another perl a Makefile names, asked once
    others: std::sync::Mutex<HashMap<PathBuf, Option<crate::make::PerlConfig>>>,
}

impl crate::make::Host for MakeHost {
    fn write(&self, err: bool, bytes: &[u8]) {
        self.session.write(err, bytes);
    }

    fn wait(&self, cmd: &mut std::process::Command) -> std::io::Result<i32> {
        self.session.wait(cmd).map(crate::make::exit_code)
    }

    fn cancelled(&self) -> bool {
        self.session.stopped()
    }

    fn prefix(&self) -> Option<&'static [&'static str]> {
        self.session.utility_prefix()
    }

    fn perl_config(&self, perl: &Path) -> Option<crate::make::PerlConfig> {
        // MakeMaker writes `$^X`, which may be the same perl by another name (perl5.42.3)
        let same = perl == self.perl || crate::platform::file_id(perl).is_some_and(|id| Some(id) == crate::platform::file_id(&self.perl));
        if same {
            return Some(self.config.clone());
        }
        self.others.lock().unwrap().entry(perl.to_path_buf()).or_insert_with(|| crate::make::read_perl_config(perl).map(std::sync::Arc::new)).clone()
    }
}

/// The variables that tell Module::AutoInstall an installer is running, for make and `make
/// install` (their `all` target reaches `config`). Its Makefile runs `Makefile.PL
/// --installdeps` from `config`, and that installs missing prereqs with CPAN.pm unless
/// PERL5_CPANPLUS_IS_RUNNING is set. With split-deps, make runs while the runtime prereqs
/// are still installing, so they can be missing then.
fn installer_running_env() -> [(String, String); 2] {
    let pid = std::process::id().to_string();
    [("PERL5_CPAN_IS_RUNNING".to_string(), pid.clone()), ("PERL5_CPANPLUS_IS_RUNNING".to_string(), pid)]
}

/// `script` exited 0 but wrote no build script: by the CPAN "N/A" convention, the dist
/// declined to configure on this system (a C library it needs is missing, say). Its output's
/// tail is kept for the failed step, and its last lines say why. Returns false.
fn declined(st: &mut ConfigureState, script: &'static str) -> bool {
    let tail = runner::take_last_output().unwrap_or_default();
    let mut said: Vec<String> = tail.lines().skip(1).map(str::trim_end).filter(|l| !l.trim().is_empty()).map(String::from).collect();
    said.drain(..said.len().saturating_sub(DECLINED_LINES));
    st.declined = Some(Declined { script, said, tail });
    false
}

/// How many of a declining configure's last lines its message shows
const DECLINED_LINES: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn gnu_make_is_the_steps_make() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("caravan-gnu-make-{}", std::process::id()));
        let make = |dir: &str, name: &str, version: &str| {
            let p = root.join(dir).join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        make("new", "make", "GNU Make 4.4.1");
        make("new", "gmake", "GNU Make 4.4.1");
        make("old", "make", "GNU Make 3.81");
        make("old", "gnumake", "GNU Make 3.81");
        make("bsd", "make", "a make");
        make("bsd", "gmake", "a make");
        make("plain", "make", "GNU Make 3.81");
        let name = |dirs: &[&str]| gnu_make_name(&makes_in(&std::env::join_paths(dirs.iter().map(|d| root.join(d))).unwrap()));
        assert_eq!(name(&["new", "old"]), Some("gmake"));
        // `make` is the old one: gmake, further along, isn't the same make
        assert_eq!(name(&["old", "new"]), Some("gnumake"));
        assert_eq!(name(&["plain", "new"]), None);
        assert_eq!(name(&["bsd"]), None);
        assert_eq!(name(&["plain"]), None);
        assert_eq!(name(&[]), None);
        std::fs::remove_dir_all(&root).unwrap();
    }


    #[test]
    fn install_base_escaped_as_local_lib_does() {
        assert_eq!(mm_escape_path("/x/local"), "/x/local");
        assert_eq!(mm_escape_path("/x/my lib"), r#""/x/my\ lib""#);
        assert_eq!(mb_escape_path("/x/my lib"), r#""/x/my lib""#);
    }
}
