//! A project command the main CLI runs, with its arguments read.

use super::*;
use crate::event::Verbosity;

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

/// How a command uses the project
#[derive(Default)]
pub(super) struct Access {
    /// it installs the project, and writes the snapshot unless it's --frozen. (test-deps, which
    /// installs only with lock-test-deps, isn't one: see `main_cli::run_at`.)
    pub(super) installs: bool,
    /// it reads the installed project: the builds it was installed with
    pub(super) as_installed: bool,
    /// it takes the project's lock: one at a time per project (`caravan run` takes it too, when it
    /// has to install)
    pub(super) locks: bool,
}

impl ProjectCommand {
    pub(super) fn access(&self) -> Access {
        match self {
            Self::Install { .. } | Self::Add(_) | Self::Remove { .. } | Self::Update { .. } | Self::Prune | Self::AuditFix { .. } => Access { installs: true, locks: true, ..Default::default() },
            // it reads the snapshot and builds what the suites need, so it never reads a
            // half-written one
            Self::TestDeps(_) => Access { as_installed: true, locks: true, ..Default::default() },
            // it edits caravan.toml, which caravan add -i may put back
            Self::AuditAck { .. } => Access { locks: true, ..Default::default() },
            Self::List | Self::ListOutdated { .. } | Self::Tree { .. } | Self::Info(_) | Self::Look { .. } | Self::Package => Access { as_installed: true, ..Default::default() },
            Self::Audit { .. } | Self::Diff(_) | Self::Exec { .. } => Access::default(),
        }
    }
}

/// The main CLI's -q, -v and -vv, taken out of a command's arguments, and the output level
/// they ask for. One after `--` is taken too, as no module has such a name, and asks for
/// nothing; neither does --no-verbose.
pub(crate) fn take_level(args: Vec<String>) -> (Vec<String>, Verbosity) {
    let (mut quiet, mut verbose, mut ended) = (false, 0u8, false);
    let mut rest = vec![];
    for a in args {
        let (q, v) = match a.as_str() {
            "-q" | "--quiet" => (true, 0),
            "-v" | "--verbose" => (false, 1),
            "-vv" => (false, 2),
            "--no-verbose" | "--noverbose" => (false, 0),
            _ => {
                ended |= a == "--";
                rest.push(a);
                continue;
            }
        };
        if !ended {
            quiet |= q;
            verbose = verbose.saturating_add(v);
        }
    }
    (rest, Verbosity::from_flags(quiet, verbose))
}

/// The modules `caravan remove`, `update` or `prune` names: it takes no options of its own
fn modules(cmd: &str, args: &[String]) -> Result<Vec<String>> {
    match args.iter().find(|a| a.starts_with('-')) {
        Some(o) => Err(unknown_option(cmd, o)),
        None => Ok(args.to_vec()),
    }
}

pub(crate) fn parse_remove(args: &[String]) -> Result<ProjectCommand> {
    let modules = modules("remove", args)?;
    if modules.is_empty() {
        return Err(crate::help::missing("<MODULE>...", &["remove"]).into());
    }
    Ok(ProjectCommand::Remove { modules })
}

pub(crate) fn parse_update(args: &[String]) -> Result<ProjectCommand> {
    Ok(ProjectCommand::Update { modules: modules("update", args)? })
}

pub(crate) fn parse_prune(args: &[String]) -> Result<ProjectCommand> {
    if !modules("prune", args)?.is_empty() {
        // a usage error, exit 2, as `caravan install Foo` is
        let usage = crate::help::usage(&["prune"]);
        return Err(crate::UsageError(format!("error: caravan prune takes no modules: it rewrites the whole cpanfile.snapshot. Run `caravan prune` alone\n\n{}\n\nFor more information, try '--help'.\n", usage.lines().next().unwrap_or(&usage))).into());
    }
    Ok(ProjectCommand::Prune)
}

/// `ctx`: the project whose cpanfile is edited, which relative SOURCE paths are written from
pub(crate) fn parse_add(ctx: &Ctx, args: &[String]) -> Result<ProjectCommand> {
    let path = ctx.project().cpanfile;
    let path = if path.exists() { path } else { cwd().join("cpanfile") };
    Ok(ProjectCommand::Add(AddArgs::parse(args, &path)?))
}
