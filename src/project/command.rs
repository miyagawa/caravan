//! The main CLI's project commands and their arguments, read before a command runs.

use super::{cwd, Ctx};
use crate::errors::UsageError;
use crate::event::Verbosity;
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};

pub(crate) enum ProjectCommand {
    Install { frozen: bool },
    Add(AddArgs),
    Remove { modules: Vec<String> },
    /// every module, when none is named
    Update { modules: Vec<String> },
    Prune,
    List,
    ListOutdated { dev: bool },
    Tree { module: Option<String>, invert: bool },
    Info(InfoArgs),
    Look { module: String },
    Package,
    Audit { json: bool, short: bool, offline: bool },
    AuditFix { force: bool },
    AuditAck { id: String, reason: String, until: Option<String>, offline: bool },
    Diff(DiffArgs),
    TestDeps(TestDepsArgs),
    Exec { argv: Vec<String> },
}

impl ProjectCommand {
    /// Whether it installs, so what it reads of the settings is traced up front
    pub(super) fn installs(&self) -> bool {
        matches!(self, Self::Install { .. } | Self::Add(_) | Self::Remove { .. } | Self::Update { .. } | Self::Prune | Self::AuditFix { .. })
    }

    /// Whether it reads the installed project, with the builds it was installed with
    pub(super) fn reads_install(&self) -> bool {
        matches!(self, Self::List | Self::ListOutdated { .. } | Self::Tree { .. } | Self::Info(_) | Self::Look { .. } | Self::Package | Self::TestDeps(_))
    }

    /// Whether it holds the project's lock: what writes the snapshot or caravan.toml, and
    /// test-deps, which must not read a half-written snapshot
    pub(super) fn locks(&self) -> bool {
        self.installs() || matches!(self, Self::TestDeps(_) | Self::AuditAck { .. })
    }
}

/// Reads the arguments of a command that parses its own
pub(crate) type ParseArgs = fn(&Ctx, &[String]) -> Result<ProjectCommand>;

/// -q, -v and -vv, taken out of the arguments of a command that parses its own
pub(crate) fn take_level(args: Vec<String>) -> (Vec<String>, Verbosity) {
    let (mut quiet, mut verbose) = (false, 0u8);
    let rest = args
        .into_iter()
        .filter(|a| {
            match a.as_str() {
                "-q" | "--quiet" => quiet = true,
                "-v" | "--verbose" => verbose = verbose.saturating_add(1),
                "-vv" => verbose = verbose.saturating_add(2),
                "--no-verbose" | "--noverbose" => {}
                _ => return true,
            }
            false
        })
        .collect();
    (rest, Verbosity::from_flags(quiet, verbose))
}

/// `caravan add`, `remove` or `update`'s error for an option it doesn't take, with the option
/// it most likely meant
fn unknown_option(cmd: &str, opt: &str) -> anyhow::Error {
    anyhow::Error::new(crate::help::unexpected(opt, &[cmd]))
}

/// `args` as module names, for a command with no options of its own left
fn modules(cmd: &str, args: &[String]) -> Result<Vec<String>> {
    match args.iter().find(|a| a.starts_with('-')) {
        Some(o) => Err(unknown_option(cmd, o)),
        None => Ok(args.to_vec()),
    }
}

pub(crate) fn parse_remove(_: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    let modules = modules("remove", args)?;
    if modules.is_empty() {
        return Err(crate::help::missing("<MODULE>...", &["remove"]).into());
    }
    Ok(ProjectCommand::Remove { modules })
}

pub(crate) fn parse_update(_: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    Ok(ProjectCommand::Update { modules: modules("update", args)? })
}

pub(crate) fn parse_prune(_: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    if !modules("prune", args)?.is_empty() {
        // a usage error, exit 2, as `caravan install Foo` is
        let usage = crate::help::usage(&["prune"]);
        return Err(UsageError(format!("error: caravan prune takes no modules: it rewrites the whole cpanfile.snapshot. Run `caravan prune` alone\n\n{}\n\nFor more information, try '--help'.\n", usage.lines().next().unwrap_or(&usage))).into());
    }
    Ok(ProjectCommand::Prune)
}

/// The cpanfile `caravan add` edits: the project's, else the one it makes here
pub(super) fn cpanfile_to_edit(ctx: &Ctx) -> PathBuf {
    Some(ctx.project().cpanfile).filter(|p| p.exists()).unwrap_or_else(|| cwd().join("cpanfile"))
}

/// `caravan add`'s arguments, read: the phase, and the requirements to write
pub(crate) struct AddArgs {
    pub(super) phase: String,
    pub(super) specs: Vec<crate::cpanfile_edit::Spec>,
}

/// Read `caravan add`'s arguments.
/// Everything that can be wrong with them is found here, before anything is written.
pub(crate) fn parse_add(ctx: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    // the section, and the option that named it: two that disagree are an error
    let mut phase: Option<(String, String)> = None;
    let mut raw = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let named = match a.as_str() {
            "--test" => "test".to_string(),
            "--develop" | "--dev" => "develop".into(),
            "--build" => "build".into(),
            "--configure" => "configure".into(),
            "--phase" => it.next().ok_or_else(|| UsageError::missing_value("--phase <NAME>"))?.clone(),
            s if s.starts_with("--phase=") => s["--phase=".len()..].to_string(),
            s if s.starts_with('-') => return Err(unknown_option("add", s)),
            s => {
                raw.push(s.to_string());
                continue;
            }
        };
        match &phase {
            Some((p, by)) if *p != named => bail!("{by} and {a} name two sections: give one\n"),
            _ => phase = Some((named, a.split('=').next().unwrap_or(a).to_string())),
        }
    }
    let phase = phase.map(|(p, _)| p).unwrap_or_else(|| "runtime".into());
    if raw.is_empty() {
        return Err(crate::help::missing("<MODULE>...", &["add"]).into());
    }
    if !matches!(phase.as_str(), "runtime" | "test" | "develop" | "build" | "configure") {
        return Err(UsageError::invalid_value(&phase, "--phase <NAME>", "it's runtime, test, develop, build or configure").into());
    }
    let mut specs = vec![];
    for a in &raw {
        // what a local source given without a name most likely provides, for the error
        let hint = |s: &crate::target::Source| match s {
            crate::target::Source::File(p) | crate::target::Source::Dir(p) => local_main_module(p),
            _ => None,
        };
        let (target, source) = crate::target::parse_add(a, hint).map_err(|e| anyhow!("{e}\n"))?;
        let crate::target::Target::Module { name, version } = target else { unreachable!("caravan add's target is a module") };
        specs.push(match source {
            Some(source) => source_spec(&cpanfile_to_edit(ctx), name, source)?,
            None => crate::cpanfile_edit::Spec { module: name, version: version.filter(|v| !v.is_empty() && v != "0"), opts: vec![], keep_source: false },
        });
    }
    // one requirement per module: two would leave only the last
    for (i, s) in specs.iter().enumerate() {
        if specs[..i].iter().any(|o| o.module == s.module) {
            bail!("{} is given more than once: give one requirement for it, as in caravan add '{}>=1.0,<2'\n", s.module, s.module);
        }
    }
    Ok(ProjectCommand::Add(AddArgs { phase, specs }))
}

/// A local dist's main module, from its META (a directory, or an archive unpacked into a
/// temporary directory): the package named after the dist, if META's name is a dist name.
pub(crate) fn local_main_module(path: &Path) -> Option<String> {
    let meta = if path.is_dir() {
        crate::meta::Meta::load_first(path, &["META.json", "META.yml", "MYMETA.json"]).map(|(_, m)| m)
    } else {
        let tmp = std::env::temp_dir().join(format!("caravan-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).ok()?;
        let m = crate::unpack::unpack(path, &tmp, &crate::settings::Settings::env()).ok().and_then(|d| crate::meta::Meta::load_first(&d, &["META.json", "META.yml"]).map(|(_, m)| m));
        let _ = std::fs::remove_dir_all(&tmp);
        m
    }?;
    let m = meta.name.replace('-', "::");
    (crate::module_name::is_package(&m) && (meta.provides.is_empty() || meta.provides.contains_key(&m))).then_some(m)
}

/// The cpanfile line for `caravan add MODULE@SOURCE`. A local archive or directory is written as a
/// `file:` URL relative to the cpanfile, so the project can move.
fn source_spec(cpanfile: &Path, module: String, source: crate::target::Source) -> Result<crate::cpanfile_edit::Spec> {
    use crate::target::Source;
    let opts: Vec<(String, String)> = match source {
        Source::Url(u) => vec![("url".into(), u)],
        Source::Dist(d) => vec![("dist".into(), d)],
        Source::Git { url, git_ref } => {
            let mut opts = vec![("git".to_string(), url)];
            opts.extend(git_ref.map(|r| ("ref".to_string(), r)));
            opts
        }
        Source::File(abs) | Source::Dir(abs) => {
            // relative to the directory of the cpanfile's real path, which is where
            // `file:rel` is read from. The source's own directory is resolved too, so the
            // two compare (a symlinked file stays the link)
            let real = std::fs::canonicalize(cpanfile).or_else(|_| std::path::absolute(cpanfile))?;
            let base = real.parent().map(Path::to_path_buf).unwrap_or_else(cwd);
            let abs = match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
                (Some(d), Some(f)) => d.join(f),
                _ => abs,
            };
            // `file:patches/x.tar.gz`, relative, as URI::file reads it (`file://patches/x`
            // would name a host); outside the project, `file:///abs/path`; %-encoded
            let rel = match abs.strip_prefix(&base) {
                Ok(r) => format!("file:{}", crate::http::encode_path(r)),
                Err(_) => crate::http::file_url(&abs),
            };
            vec![("url".into(), rel)]
        }
    };
    Ok(crate::cpanfile_edit::Spec { module, version: None, opts, keep_source: false })
}

/// `caravan diff`'s arguments
pub(crate) struct DiffArgs {
    pub(super) no_changes: bool,
    /// --code: the code diff of these modules' dists, or with none of all of them
    pub(super) code: Option<Vec<String>>,
    pub(super) what: DiffOf,
}

/// The two snapshots `caravan diff` compares
pub(crate) enum DiffOf {
    /// the project's, against a commit's
    Rev(String),
    Files(PathBuf, PathBuf),
}

pub(crate) fn parse_diff(args: &[String]) -> Result<ProjectCommand> {
    let mut no_changes = false;
    let mut code = None;
    let mut refs = vec![];
    for a in args {
        match a.as_str() {
            "--no-changes" => no_changes = true,
            "--code" => code = Some(vec![]),
            s if s.starts_with("--code=") => code = Some(s["--code=".len()..].split(',').filter(|m| !m.is_empty()).map(String::from).collect()),
            // taken, and ignored
            "-v" | "--verbose" | "--no-verbose" | "--noverbose" => {}
            s if s.starts_with('-') => return Err(unknown_option("diff", s)),
            s => refs.push(s),
        }
    }
    let what = match refs.as_slice() {
        [] => DiffOf::Rev("HEAD".to_string()),
        [r] => DiffOf::Rev(r.to_string()),
        [a, b] => DiffOf::Files(a.into(), b.into()),
        _ => bail!("Usage: caravan diff [REF | OLD.snapshot NEW.snapshot] [--no-changes] [--code[=MODULE,...]]\n"),
    };
    Ok(ProjectCommand::Diff(DiffArgs { no_changes, code, what }))
}

/// `caravan test-deps`' arguments
pub(crate) struct TestDepsArgs {
    pub(super) jobs: usize,
    /// the modules or dists to test; empty: all
    pub(super) only: Vec<String>,
    pub(super) frozen: bool,
    /// a suite's time without output; None: no limit
    pub(super) timeout: Option<std::time::Duration>,
}

/// Err: a usage error. Read before anything is installed, so a mistyped option
/// changes nothing.
pub(crate) fn parse_test_deps(ctx: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    let mut jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let mut only: Vec<String> = vec![];
    let mut frozen = false;
    // a suite's time without output: caravan.toml's test-timeout (CARAVAN_TEST_TIMEOUT), 30
    // minutes without one; 0 is no limit
    let mut timeout = Some(ctx.settings.timeouts().test).filter(|s| *s > 0).map(std::time::Duration::from_secs);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--timeout" {
            let v = it.next().ok_or_else(|| UsageError::missing_value("--timeout <SECONDS>"))?;
            let secs: u64 = v.parse().map_err(|_| UsageError::invalid_value(v, "--timeout <SECONDS>", "it's a number of seconds"))?;
            timeout = Some(secs).filter(|s| *s > 0).map(std::time::Duration::from_secs);
        } else if a == "-j" || a == "--jobs" {
            let v = it.next().ok_or_else(|| UsageError::missing_value("--jobs <JOBS>"))?;
            jobs = v.parse().map_err(|_| UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"))?;
        } else if let Some(v) = a.strip_prefix("-j") {
            jobs = v.parse().map_err(|_| UsageError::invalid_value(v, "--jobs <JOBS>", "it's a number"))?;
        } else if a == "--frozen" {
            frozen = true;
        } else if a.starts_with('-') {
            return Err(unknown_option("test-deps", a));
        } else {
            only.push(a.clone());
        }
    }
    if frozen && !ctx.lock_test_deps() {
        return Err(anyhow::Error::new(UsageError::message("caravan test-deps --frozen needs lock-test-deps = true in caravan.toml: test requirements aren't pinned otherwise")));
    }
    Ok(ProjectCommand::TestDeps(TestDepsArgs { jobs, only, frozen, timeout }))
}

/// `caravan info`'s arguments
pub(crate) struct InfoArgs {
    pub(crate) module: String,
    pub(crate) all: bool,
    pub(crate) outdated: bool,
    pub(crate) dev: bool,
    pub(crate) path: bool,
    pub(crate) json: bool,
}
