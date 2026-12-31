//! `caravan exec`/`run` and `carmel exec`/`env`: the environment a command runs with (Carmel::Runner), and the perl runtime it loads.

use super::*;

/// What separates PATH's and PERL5LIB's entries
const SEP: &str = crate::platform::PATH_SEP;

/// `caravan exec`/`run`: say so when the perl they'd run (the pinned one, else PATH's) isn't the
/// version and archname the project was installed for, whose builds are on @INC
/// (Carton #98, #128, #213). Only a different path costs a (cached) perl probe.
pub(super) fn warn_other_perl(ctx: &Ctx, built: &serde_json::Value, requires: Option<Option<&str>>) {
    if let Some((version, arch, p, now)) = other_perl_given(ctx, built, requires) {
        eprintln!(
            "! This project was installed for perl {version} ({arch}), but this runs perl {} ({}) at {}; run `caravan install` to build its modules for this perl.",
            p.cfg("version"),
            p.archname,
            now.display()
        );
    }
}

/// The perl `caravan exec` would run, when it isn't the version and archname env.json's `perl`
/// says the project was installed for: (that version, that archname, this perl, its path).
pub(crate) fn other_perl(ctx: &Ctx, built: &serde_json::Value) -> Option<(String, String, crate::perl::Perl, PathBuf)> {
    other_perl_given(ctx, built, None)
}

/// `other_perl`, with the cpanfile's `requires 'perl'` as env.json recorded it (perls::pinned_bin_given)
pub(crate) fn other_perl_given(ctx: &Ctx, built: &serde_json::Value, requires: Option<Option<&str>>) -> Option<(String, String, crate::perl::Perl, PathBuf)> {
    let (Some(path), Some(version), Some(arch)) = (built["path"].as_str(), built["version"].as_str(), built["archname"].as_str()) else { return None };
    let now = match crate::perls::pinned_bin_given(Some(ctx), requires) {
        Some(bin) => bin.join("perl"),
        None => {
            let p = crate::perl::which("perl")?;
            crate::perl::resolve_plenv_shim(&p).unwrap_or(p)
        }
    };
    if now == Path::new(path) {
        return None;
    }
    let p = crate::perl::Perl::detect_cached(&now).ok()?;
    (p.cfg("version") != version || p.archname != arch).then(|| (version.to_string(), arch.to_string(), p, now))
}

pub(super) struct Runner {
    pub(super) path: Vec<String>,
    pub(super) inc: Vec<String>,
    pub(super) local: Option<String>,
    pub(super) runtime: PathBuf,
    /// the site dirs Caravan::Isolate takes off @INC
    pub(super) hide_inc: Vec<String>,
    /// the cpanfile's `requires 'perl'` env.json recorded, when env.json is current for the
    /// cpanfile (Some(None): it has none); None: the cpanfile is evaluated to pick the perl
    pub(super) requires_perl: Option<Option<String>>,
    /// the project
    pub(super) ctx: Ctx,
}

impl Runner {
    pub(super) fn new(ctx: &Ctx) -> Result<Runner> {
        // a bad CARAVAN_PERL or .perl-version fails here, not by running the perl on PATH
        crate::perls::check_pin(Some(ctx))?;
        Self::from_env_json(ctx)
    }

    fn from_env_json(ctx: &Ctx) -> Result<Runner> {
        // this cpanfile's install, never another's
        let project = ctx.project();
        let env = project.env_json();
        let text = std::fs::read_to_string(&env).map_err(|_| {
            let what = if project.default { "this project".to_string() } else { format!("{} in this project", project.name) };
            anyhow!("{what} isn't installed yet (no {}): run `caravan install{}` first\n", env.display(), project.flag())
        })?;
        let j: serde_json::Value = serde_json::from_str(&text).map_err(|e| anyhow!("reading {}: {e}\n", env.display()))?;
        let strs = |v: &serde_json::Value| -> Vec<String> { v.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect() };
        // where the project is now, not env.json's `base`: a copy of the project (a second
        // checkout, a container's COPY) has its own local/
        let local_dir = std::path::absolute(ctx.in_root("local")).unwrap_or_else(|_| ctx.in_root("local"));
        let inc = strs(&j["inc"]);
        let local = rolled_out_for(&project, &local_dir).then(|| local_dir.display().to_string());
        crate::project_state::warn_exec(ctx, &j);
        let requires_perl = crate::project_state::recorded_requires_perl(ctx, &j);
        // a pin the cpanfile's `requires 'perl'` rules out fails here, as the install does
        crate::perls::check_pin_requirement(Some(ctx), requires_perl.as_ref().map(|r| r.as_deref()))?;
        warn_other_perl(ctx, &j["perl"], requires_perl.as_ref().map(|r| r.as_deref()));
        Ok(Runner { path: strs(&j["path"]), inc, local, runtime: exec_runtime("caravan", CARAVAN_RUNTIME)?, hide_inc: strs(&j["hide_inc"]), requires_perl, ctx: ctx.clone() })
    }

    pub(super) fn env(&self) -> Vec<(String, String)> {
        self.env_for(false)
    }

    /// `env`, for a command caravan starts (`command`): with `past_shim`, the main CLI's PATH also
    /// has the perl a plenv shim on PATH would run, right before the shims, and PLENV_VERSION is
    /// its version, as `plenv exec` exports it (`plenv_bin`)
    fn env_for(&self, past_shim: bool) -> Vec<(String, String)> {
        let join = |sep: &str, var: &str, mut list: Vec<String>| {
            if let Ok(v) = std::env::var(var)
                && !v.is_empty() {
                    list.push(v);
                }
            list.join(sep)
        };
        // a rolled-out local/ comes first, then the artifacts, which also have the test and
        // develop requirements the rollout leaves out
        let mut path: Vec<String> = match &self.local {
            Some(l) => std::iter::once(format!("{l}/bin")).chain(self.path.iter().cloned()).collect(),
            None => self.path.clone(),
        };
        // the pinned perl's bin dir, after the artifacts' and ahead of the shell's PATH, so
        // `perl` is the one the artifacts were built with
        let mut plenv_version = None;
        let mut shell_path = None;
        if let Some(bin) = crate::perls::pinned_bin_given(Some(&self.ctx), self.requires_perl.as_ref().map(|r| r.as_deref())) {
            path.push(bin.display().to_string());
        } else if past_shim && let Some((bin, version, shims)) = self.plenv_bin() {
            // right before the shims in the shell's PATH, so what came before them still
            // does; after the project's dirs when the shims' entry isn't found as spelled
            let bin = bin.display().to_string();
            let shell = std::env::var("PATH").unwrap_or_default();
            let mut entries: Vec<&str> = shell.split(SEP).collect();
            match entries.iter().position(|e| Path::new(e) == shims) {
                Some(i) => {
                    entries.insert(i, &bin);
                    shell_path = Some(entries.join(SEP));
                }
                None => path.push(bin.clone()),
            }
            plenv_version = Some(version);
        }
        let path_var = |path: Vec<String>| match &shell_path {
            Some(shell) => path.into_iter().chain(std::iter::once(shell.clone())).collect::<Vec<_>>().join(SEP),
            None => join(SEP, "PATH", path),
        };
        // PERL5LIB too: perl runs PERL5OPT's -M after the command line's own -M switches, so
        // `caravan exec perl -MPlack -e ...` needs the closure on @INC without it. The runtime
        // (Caravan::Isolate) comes first there, only when CARAVAN_HOME has whitespace in it: perl
        // splits PERL5OPT on whitespace, so a -I in it would break every perl. Otherwise
        // PERL5OPT's -I has it, and the same directory three times on @INC (PERL5LIB,
        // PERL5OPT, the command line) is noise
        let rt_in_opt = !self.runtime.to_string_lossy().contains(char::is_whitespace);
        let mut lib = if rt_in_opt { vec![] } else { vec![self.runtime.display().to_string()] };
        if let Some(l) = &self.local {
            lib.push(format!("{l}/lib/perl5"));
        }
        lib.extend(self.inc.iter().cloned());
        // PERL5OPT also gets -I<runtime> when the path has no whitespace, so a program that
        // clears PERL5LIB but keeps PERL5OPT still loads the hook; with whitespace, PERL5LIB only
        let opt = |m: &str| {
            let rt = self.runtime.to_string_lossy();
            let mut v = vec![];
            if !rt.contains(char::is_whitespace) {
                v.push(format!("-I{rt}"));
            }
            v.push(m.to_string());
            join(" ", "PERL5OPT", v)
        };
        // the shell's PERL5LIB (a ~/perl5 local::lib, say) would let modules the cpanfile
        // doesn't declare load, as site_perl would: dropped unless kept (`Ctx::keep_perl5lib`)
        let keep = self.ctx.keep_perl5lib();
        let lib = if keep {
            join(SEP, "PERL5LIB", lib)
        } else {
            if let Some(old) = std::env::var_os("PERL5LIB").filter(|v| !v.is_empty()) {
                crate::trace::mark(|| format!("exec: dropped the shell's PERL5LIB={} (CARAVAN_KEEP_PERL5LIB=1 or caravan.toml's exec.keep-perl5lib keeps it)", old.to_string_lossy()));
            }
            lib.join(SEP)
        };
        let mut env = vec![
            ("PATH".into(), path_var(path)),
            ("PERL5LIB".into(), lib),
            // -I, not -Mlib: lib.pm loads Config.pm, about 1ms per perl
            ("PERL5OPT".into(), opt("-MCaravan::Isolate")),
            ("CARAVAN_HIDE_INC".into(), self.hide_inc.join(SEP)),
        ];
        env.extend(plenv_version.map(|v| ("PLENV_VERSION".to_string(), v)));
        env
    }

    pub(super) fn command(&self, cmd: &[String]) -> Option<std::process::Command> {
        let cmd = if cmd.first().map(|s| s.as_str()) == Some("--") { &cmd[1..] } else { cmd };
        let (prog, rest) = cmd.split_first()?;
        // perl's exec/system with a single string goes through the shell if it has metachars
        let mut c = if rest.is_empty() && prog.contains(|c: char| c.is_whitespace() || "$&*(){}[]'\";\\|?<>~`\n".contains(c)) {
            crate::platform::shell(crate::cli::arg_to_os(prog))
        } else {
            let mut c = std::process::Command::new(crate::cli::arg_to_os(prog));
            if is_perl(prog) {
                c.args(self.isolate_switches(rest));
            }
            c.args(rest.iter().map(|a| crate::cli::arg_to_os(a)));
            c
        };
        for (k, v) in self.env_for(true) {
            c.env(k, v);
        }
        // CARAVAN_CPANFILE, when the shell set it, as this run's cpanfile: absolute, so a
        // caravan the command runs after a cd finds it, and --cpanfile's file when the flag
        // overrode it. Unset, it stays unset: a caravan in a fixture project finds its own.
        if crate::project_state::env_cpanfile().is_some()
            && !crate::project_state::aliased()
            && let Some(p) = crate::project_state::named()
        {
            c.env("CARAVAN_CPANFILE", p);
        }
        Some(c)
    }

    /// The main CLI's, with no pinned perl: when `perl` on PATH is a plenv shim, the bin
    /// directory of the perl it would run, its version name, as plenv picks them
    /// (`perl::plenv_choice`), and the shims directory. The command's PATH has the
    /// directory right before the shims, so `perl` (and `prove`, and a script's own `perl`) runs
    /// without the shim's shell and `plenv exec`, about 40ms a run. None when plenv's choice
    /// doesn't resolve ("system", a version plenv lacks) or caravan can't be sure of it: the
    /// shim runs and decides. `CARAVAN_DISABLE=plenv-shim` keeps the shim.
    fn plenv_bin(&self) -> Option<(PathBuf, String, PathBuf)> {
        if self.ctx.settings.disabled("plenv-shim") {
            return None;
        }
        let shim = crate::perl::which("perl").filter(|p| crate::perl::is_plenv_shim(p))?;
        let (perl, version) = crate::perl::plenv_choice(&shim)?;
        crate::trace::mark(|| format!("exec: {} for the plenv shim {}", perl.display(), shim.display()));
        Some((perl.parent()?.to_path_buf(), version, shim.parent()?.to_path_buf()))
    }

    /// Switches for a perl caravan starts itself, put before the command's own: perl
    /// runs PERL5OPT's -M after the command line's, so `perl -MFoo` would load Foo from
    /// site_perl before Caravan::Isolate hid it. Under taint (-T or -t, on the command line or
    /// the script's #! line) perl ignores PERL5OPT and PERL5LIB, so the project's libs come
    /// as -I too, the runtime's included, and a #! -T the command line lacks is added, as
    /// the kernel would.
    pub(super) fn isolate_switches(&self, rest: &[String]) -> Vec<String> {
        let mut out = vec!["-MCaravan::Isolate".to_string()];
        let line = PerlCmdline::parse(rest);
        let mut taint = line.taint.is_some();
        if !taint
            && !line.x
            && let Some(t) = line.script.and_then(|s| shebang_taint(Path::new(s)))
        {
            out.push(format!("-{t}"));
            taint = true;
        }
        // perl reads PERL5OPT's -I (or PERL5LIB) before it runs any -M, so the runtime needs
        // a -I here only when it ignores both
        if taint {
            out.insert(0, format!("-I{}", self.runtime.display()));
            let env = self.env();
            let lib = env.iter().find(|(k, _)| k == "PERL5LIB").map(|(_, v)| v.as_str()).unwrap_or("");
            let rt = self.runtime.to_string_lossy();
            out.extend(lib.split(SEP).filter(|d| !d.is_empty() && *d != rt).map(|d| format!("-I{d}")));
        }
        out
    }

    pub(super) fn execute(&self, cmd: &[String]) -> Result<u8> {
        let Some(mut c) = self.command(cmd) else { return Ok(127) };
        let err = crate::platform::exec(&mut c);
        let msg = format!("Can't exec \"{}\": {}", cmd.iter().find(|s| s.as_str() != "--").cloned().unwrap_or_default(), err);
        crate::errors::print_error(msg);
        Ok(127)
    }
}

/// Whether a command is a perl: `perl`, `perl5`, `perl5.34.1`, by name or path.
pub(super) fn is_perl(prog: &str) -> bool {
    let name = prog.rsplit('/').next().unwrap_or(prog);
    name.strip_prefix("perl").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// What a perl command line says about taint and the program, as perl reads its switches.
#[derive(Debug, Default, PartialEq)]
pub(super) struct PerlCmdline<'a> {
    /// 'T' or 't', when a switch turns taint mode on
    pub(super) taint: Option<char>,
    /// -x: the program's #! line is further down
    pub(super) x: bool,
    /// the program file, when it isn't -e/-E code or stdin
    pub(super) script: Option<&'a str>,
}

impl<'a> PerlCmdline<'a> {
    pub(super) fn parse(args: &'a [String]) -> PerlCmdline<'a> {
        let mut line = PerlCmdline::default();
        let mut code = false;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--" => {
                    line.script = it.next().map(|s| s.as_str()).filter(|_| !code);
                    break;
                }
                "-" => break,
                s if s.starts_with('-') => match switch_cluster(&s[1..], &mut line) {
                    Cluster::Done => {}
                    Cluster::NextIsArg => {
                        it.next();
                    }
                    Cluster::NextIsCode => {
                        code = true;
                        it.next();
                    }
                    Cluster::Code => code = true,
                },
                s => {
                    line.script = (!code).then_some(s);
                    break;
                }
            }
        }
        line
    }
}

pub(super) enum Cluster {
    Done,
    /// -I DIR: the next argument is the switch's
    NextIsArg,
    /// -e CODE
    NextIsCode,
    /// -eCODE
    Code,
}

/// One switch cluster (`wT`, `Mstrict`, `l0`), after its dash
pub(super) fn switch_cluster(s: &str, line: &mut PerlCmdline) -> Cluster {
    for (i, c) in s.char_indices() {
        let rest = &s[i + c.len_utf8()..];
        match c {
            'T' | 't' => {
                line.taint.get_or_insert(c);
            }
            'e' | 'E' => return if rest.is_empty() { Cluster::NextIsCode } else { Cluster::Code },
            'I' => return if rest.is_empty() { Cluster::NextIsArg } else { Cluster::Done },
            'x' => {
                line.x = true;
                return Cluster::Done;
            }
            // the rest of the cluster is the switch's argument
            'M' | 'm' | 'd' | 'D' | 'i' | 'l' | '0' | 'C' | 'F' | 'V' => return Cluster::Done,
            _ => {}
        }
    }
    Cluster::Done
}

/// 'T' or 't' when the script's #! line names perl with a taint switch.
pub(super) fn shebang_taint(path: &Path) -> Option<char> {
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let first = text.strip_prefix("#!")?.lines().next()?;
    let mut words = first.split_whitespace().skip_while(|w| !w.contains("perl"));
    words.next()?;
    let mut line = PerlCmdline::default();
    for w in words {
        let Some(s) = w.strip_prefix('-') else { break };
        if s.is_empty() || s.starts_with('-') {
            break;
        }
        switch_cluster(s, &mut line);
    }
    line.taint
}

/// caravan's own, for `caravan exec`: in a directory of its own, so only it is on @INC
pub(super) const CARAVAN_RUNTIME: &[(&str, &str)] = &[("Caravan/Isolate.pm", include_str!("../runtime/Caravan/Isolate.pm"))];

/// Write a runtime's perl files once (per caravan version and contents) and return the dir.
/// The runtime exec and run put first on PERL5LIB, which perl splits on ':', so a
/// CARAVAN_HOME with a colon in its path can't work there: refused, with what to do.
pub(super) fn exec_runtime(name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
    let dir = runtime_lib(name, files)?;
    if dir.to_string_lossy().contains(SEP) {
        bail!(
            "caravan's runtime directory {} has a '{SEP}' in its path, and perl's PERL5LIB can't hold it ('{SEP}' separates its entries)\nSet CARAVAN_HOME to a directory without one.\n",
            dir.display()
        );
    }
    Ok(dir)
}

pub(crate) fn runtime_lib(name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
    // FNV-1a over the files, so changed contents get a new directory even within a version
    let hash = files.iter().flat_map(|(n, b)| n.bytes().chain(b.bytes())).fold(0xcbf29ce484222325u64, |h, c| (h ^ c as u64).wrapping_mul(0x100000001b3));
    let dir = caravan_home().join("runtime").join(format!("{}-{name}-{:08x}", env!("CARGO_PKG_VERSION"), hash as u32));
    if dir.join(".complete").exists() {
        return Ok(dir);
    }
    // one per call, not per process: parallel builds write the same runtime at once
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = dir.with_extension(format!("tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    for (name, body) in files {
        let p = tmp.join(name);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, body)?;
    }
    std::fs::write(tmp.join(".complete"), "")?;
    if dir.join(".complete").exists() {
        // another call finished first, and may be using it: keep that one
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(dir);
    }
    let _ = std::fs::remove_dir_all(&dir); // a leftover without .complete
    std::fs::create_dir_all(dir.parent().unwrap())?;
    if crate::platform::rename(&tmp, &dir).is_err() {
        let _ = std::fs::remove_dir_all(&tmp); // someone else won the race
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perl_commands() {
        for p in ["perl", "/usr/bin/perl", "perl5", "perl5.34.1", "/opt/perl/bin/perl5.40"] {
            assert!(is_perl(p), "{p}");
        }
        for p in ["perldoc", "perlbrew", "prove", "/usr/bin/perl-x", "sh"] {
            assert!(!is_perl(p), "{p}");
        }
    }

    #[test]
    fn perl_cmdlines() {
        let parse = |a: &[&str]| {
            let v: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            let l = PerlCmdline::parse(&v);
            (l.taint, l.x, l.script.map(String::from))
        };
        assert_eq!(parse(&["-MFoo", "-e", "1"]), (None, false, None));
        assert_eq!(parse(&["-wT", "app.pl", "-T"]), (Some('T'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-t", "-Ilib", "app.pl"]), (Some('t'), false, Some("app.pl".into())));
        assert_eq!(parse(&["-I", "-T", "app.pl"]), (None, false, Some("app.pl".into())), "-I's dir");
        assert_eq!(parse(&["-Mstrict", "-d", "app.pl"]), (None, false, Some("app.pl".into())), "-Mstrict isn't -t");
        assert_eq!(parse(&["-eprint 1", "x.pl"]), (None, false, None), "after -e, arguments");
        assert_eq!(parse(&["-x", "--", "app"]), (None, true, Some("app".into())));
        assert_eq!(parse(&["-", "app.pl"]), (None, false, None), "stdin");
    }

    #[test]
    fn shebang_taints() {
        let dir = crate::testutil::TempDir::new("shebang");
        let check = |text: &str| {
            let f = dir.join("s");
            std::fs::write(&f, text).unwrap();
            shebang_taint(&f)
        };
        assert_eq!(check("#!/usr/bin/perl -wT\n1;\n"), Some('T'));
        assert_eq!(check("#!/usr/bin/env perl -t\n"), Some('t'));
        assert_eq!(check("#!/usr/bin/perl -Mstrict\n"), None);
        assert_eq!(check("#!/usr/bin/perl\n# -T\n"), None);
        assert_eq!(check("#!/bin/sh -T\n"), None);
        assert_eq!(check("print 1;\n"), None);
    }
}
