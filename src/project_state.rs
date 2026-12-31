//! Whether a project's install in `.caravan/` matches what it was made from: `caravan run`
//! installs first when it doesn't; `caravan exec` only says so. `.caravan/env.json` records the
//! inputs (the cpanfile's and cpanfile.snapshot's sha256), the perl, the builds on @INC and
//! the feature selection; nothing else is kept. Installs take `.caravan/lock`, so concurrent
//! runs build once, and env.json is written last, so a run never sees a half-built install.
//!
//! A project may have several cpanfiles (`--cpanfile FILE`): each has
//! its own snapshot (FILE.snapshot) and its own installed state (`Project::state`), so switching
//! between them reinstalls nothing; the artifact repository is shared. `project()` is the one
//! place those paths come from.

use crate::project::PROJECT_STATE_DIR;
use crate::context::Ctx;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The cpanfile named for this run (`--cpanfile FILE`), made absolute against the directory
/// caravan was started in
static NAMED: OnceLock<Option<PathBuf>> = OnceLock::new();
/// a script's or a tool's environment: its own cpanfile, not the one named
static IGNORE_NAMED: AtomicBool = AtomicBool::new(false);
/// the cpanfile named came from CARAVAN_CPANFILE, not --cpanfile
static FROM_ENV: AtomicBool = AtomicBool::new(false);
/// the command typed says which cpanfile CARAVAN_CPANFILE named, once: `notice_cpanfile`
static NOTICE: AtomicBool = AtomicBool::new(false);
/// how the notice names the cpanfile CARAVAN_CPANFILE named: its file name if it's in the
/// directory caravan was started in, else its path (decided before a command changes directory)
static SHOWN: OnceLock<String> = OnceLock::new();
/// an alias (caravan carton, ...) runs: CARAVAN_CPANFILE is the user's, as it was
static ALIASED: AtomicBool = AtomicBool::new(false);

/// A named cpanfile's path, from the invocation directory: its directory resolved (`..` and
/// links), its own name kept
fn absolute_cpanfile(p: &str) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => abs,
    }
}

/// CARAVAN_CPANFILE, if it's set and not empty
pub(crate) fn env_cpanfile() -> Option<String> {
    std::env::var("CARAVAN_CPANFILE").ok().filter(|f| !f.is_empty())
}

/// Set the cpanfile `--cpanfile` named, else CARAVAN_CPANFILE (`from_env`), if any. Called
/// once, before anything looks the project up. Err: it named a file that isn't there.
pub(crate) fn set_named(arg: Option<&str>, from_env: bool) -> Result<(), String> {
    let what = |a: &str| if from_env { format!("CARAVAN_CPANFILE={a}") } else { format!("--cpanfile {a}") };
    let named = match arg {
        Some("") => return Err("--cpanfile needs a file".into()),
        Some(a) => {
            let p = absolute_cpanfile(a);
            if p.exists() && !p.is_file() {
                return Err(format!("{}: {}", what(a), crate::cpanfile::NOT_A_FILE));
            }
            if !p.is_file() {
                let hint = match from_env {
                    // a relative one is from the current directory: a cd into t/ loses it
                    true if std::path::Path::new(a).is_relative() => format!(". Unset CARAVAN_CPANFILE, or pass --cpanfile FILE. A relative path is from the current directory: to use it from a subdirectory, export an absolute one, such as CARAVAN_CPANFILE=\"$PWD/{a}\" in the project"),
                    true => ". Unset CARAVAN_CPANFILE, or pass --cpanfile FILE".to_string(),
                    false => String::new(),
                };
                return Err(format!("{}: there's no {}{hint}", what(a), p.display()));
            }
            Some(p)
        }
        None => None,
    };
    FROM_ENV.store(from_env && named.is_some(), Ordering::Relaxed);
    if from_env && let Some(p) = &named {
        let here = std::env::current_dir().ok().and_then(|d| std::fs::canonicalize(d).ok());
        let shown = match (p.parent(), p.file_name()) {
            (Some(dir), Some(name)) if here.as_deref() == Some(dir) => name.to_string_lossy().into_owned(),
            _ => p.display().to_string(),
        };
        let _ = SHOWN.set(shown);
    }
    let _ = NAMED.set(named);
    Ok(())
}

/// The cpanfile named came from CARAVAN_CPANFILE, and nothing set it aside
pub(crate) fn named_by_env() -> bool {
    FROM_ENV.load(Ordering::Relaxed) && named().is_some()
}

/// The command typed may say which cpanfile CARAVAN_CPANFILE named (`notice_cpanfile`)
pub(crate) fn allow_notice() {
    NOTICE.store(true, Ordering::Relaxed);
}

/// How to name the cpanfile CARAVAN_CPANFILE named, the first time only, and only if
/// `allow_notice` was called: an install that `caravan run` starts, or a second one, says nothing
pub(crate) fn notice_cpanfile() -> Option<&'static str> {
    (NOTICE.swap(false, Ordering::Relaxed) && named_by_env()).then(|| SHOWN.get().map(String::as_str)).flatten()
}

/// An alias runs (caravan carton, carmel, cpm, cpanm)
pub(crate) fn set_aliased() {
    ALIASED.store(true, Ordering::Relaxed);
}

/// An alias runs: what it starts keeps CARAVAN_CPANFILE as the user set it
pub(crate) fn aliased() -> bool {
    ALIASED.load(Ordering::Relaxed)
}

/// The cpanfile named for this run, if one was
pub(crate) fn named() -> Option<&'static Path> {
    if IGNORE_NAMED.load(Ordering::Relaxed) {
        return None;
    }
    NAMED.get().and_then(|n| n.as_deref())
}

/// A script's or a tool's environment: the cpanfile named for the run isn't its own
pub(crate) fn ignore_named() {
    IGNORE_NAMED.store(true, Ordering::Relaxed);
}

/// The project a main CLI command acts on: its cpanfile, snapshot and installed state
pub(crate) struct Project {
    pub cpanfile: PathBuf,
    pub snapshot: PathBuf,
    /// what `caravan install` writes for this cpanfile and `caravan exec` reads: env.json and
    /// Caravan/Setup.pm. `.caravan/` for the root's `cpanfile`, `.caravan/projects/<id>/` for another.
    pub state: PathBuf,
    /// the cpanfile as the project names it: its path from the root ("cpanfile.dev"), or its
    /// absolute path when it's elsewhere
    pub name: String,
    pub default: bool,
}

/// `<root>/.caravan/projects/<id>`: the cpanfile's path from the root with `%` and `/` escaped,
/// so two cpanfiles never share one and the name says which it is
pub(crate) fn state_id(name: &str) -> String {
    name.replace('%', "%25").replace('/', "%2F")
}

impl Project {
    pub(crate) fn env_json(&self) -> PathBuf {
        self.state.join("env.json")
    }

    /// The snapshot's file name, for messages ("cpanfile.snapshot")
    pub(crate) fn snapshot_name(&self) -> String {
        self.snapshot.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// What a suggested command needs to act on this cpanfile: "" for the default
    pub(crate) fn flag(&self) -> String {
        if self.default { String::new() } else { format!(" --cpanfile {}", self.name) }
    }

}


fn sha(p: &Path) -> Option<String> {
    crate::perls::sha256_file(p).ok()
}

/// What env.json's `inputs` holds: the sha256 of the cpanfile and cpanfile.snapshot (null
/// for none) the install was made from: `snapshot`, the one `caravan install` is about to
/// write, or the one there.
pub(crate) fn inputs_with(ctx: &Ctx, snapshot: Option<&[u8]>) -> serde_json::Value {
    let p = ctx.project();
    use sha2::Digest;
    let snap = match snapshot {
        Some(b) => Some(sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>()),
        None => sha(&p.snapshot),
    };
    serde_json::json!({"cpanfile": sha(&p.cpanfile), "snapshot": snap})
}

/// env.json's `version`: raised when what it records for exec changes meaning, so an install
/// from an older caravan is installed again (`Stale::Older`). 2: `hide_inc` has the vendor dirs.
/// 3: a pin this perl's core has newer is left to core. 4: a module of an extension this perl
/// was built without (DB_File) isn't counted as core, so it's installed.
pub(crate) const ENV_VERSION: u64 = 4;

/// This cpanfile's env.json, parsed; None when there's none (or it isn't JSON)
pub(crate) fn read_env(ctx: &Ctx) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(ctx.project().env_json()).ok()?).ok()
}

/// Why the install doesn't match the project, if it doesn't.
#[derive(Debug, PartialEq)]
pub(crate) enum Stale {
    NotInstalled,
    /// env.json from a caravan that didn't record its inputs
    Unrecorded,
    /// env.json from a caravan whose @INC isolation was another (`ENV_VERSION`): its `hide_inc`
    /// may leave dirs on @INC that this one takes off
    Older,
    Cpanfile,
    /// the snapshot changed, or there's none now (false)
    Snapshot(bool),
    /// this perl (version, archname) isn't the one installed for (version, archname)
    Perl(String, String),
    /// a build on @INC or PATH is gone from the artifact repository
    Build(String),
    /// the install inherited its features, and caravan.toml now selects others
    Features,
    /// the install inherited pure-Perl builds or compiled ones, and the shell, CARAVAN_PURE_PERL
    /// or caravan.toml now asks for the other (true: pure-Perl now; and what asks)
    PurePerl(bool, &'static str),
    /// lock-test-deps isn't what the last install had (true: on now)
    LockTestDeps(bool),
}

impl Stale {
    pub(crate) fn reason(&self, ctx: &Ctx) -> String {
        let snap = ctx.project().snapshot_name();
        match self {
            Stale::NotInstalled => "the project isn't installed yet".into(),
            Stale::Unrecorded | Stale::Older => "its env.json is from an older caravan".into(),
            Stale::Cpanfile => "the cpanfile changed since the last install".into(),
            Stale::Snapshot(true) => format!("{snap} changed since the last install"),
            Stale::Snapshot(false) => format!("there's no {snap}"),
            Stale::Perl(now, was) => format!("this is perl {now}, and the project was installed for perl {was}"),
            Stale::Build(p) => format!("a build it uses is gone ({p})"),
            Stale::Features => format!("{} changed since the last install", ctx.features_source()),
            Stale::PurePerl(true, from) => format!("{} asks for pure-Perl builds, and the last install has compiled ones", crate::context::pure_perl_source(from)),
            Stale::PurePerl(false, "default") => "the last install has pure-Perl builds, and nothing asks for them now".into(),
            Stale::PurePerl(false, from) => format!("{} turns pure-Perl builds off since the last install", crate::context::pure_perl_source(from)),
            Stale::LockTestDeps(true) => "lock-test-deps is on, and the last install didn't pin test requirements".into(),
            Stale::LockTestDeps(false) => "lock-test-deps is off since the last install".into(),
        }
    }
}

/// Whether env.json matches the cpanfile, the snapshot, the perl that would run (`perl`;
/// exec has its own warning for that) and the artifact repository. Cheap enough for every
/// `caravan exec`: two file hashes and a stat per build; the perl is probed only when its path
/// changed, and the cpanfile is never evaluated (env.json records its `requires 'perl'`).
pub(crate) fn check(ctx: &Ctx, env: Option<&serde_json::Value>, perl: bool) -> Option<Stale> {
    let p = ctx.project();
    let Some(env) = env else { return Some(Stale::NotInstalled) };
    let recorded = &env["inputs"];
    if !recorded.is_object() {
        return Some(Stale::Unrecorded);
    }
    if env["version"].as_u64().is_none_or(|v| v < ENV_VERSION) {
        return Some(Stale::Older);
    }
    if recorded["cpanfile"].as_str() != sha(&p.cpanfile).as_deref() {
        return Some(Stale::Cpanfile);
    }
    let snap = sha(&p.snapshot);
    if recorded["snapshot"].as_str() != snap.as_deref() {
        return Some(Stale::Snapshot(snap.is_some()));
    }
    if inherited_features_changed(ctx, env) {
        return Some(Stale::Features);
    }
    // a choice made on the command line stays; an inherited one follows what it came from
    let pp = crate::context::recorded_pure_perl(env);
    if pp.from != crate::context::PURE_PERL_EXPLICIT {
        let (now, from) = ctx.inherited_pure_perl();
        if now != pp.on {
            return Some(Stale::PurePerl(now, from));
        }
    }
    // an env.json without it is from an install that didn't pin test requirements
    let locks = ctx.lock_test_deps();
    if env["lock_test_deps"].as_bool().unwrap_or(false) != locks {
        return Some(Stale::LockTestDeps(locks));
    }
    // the cpanfile is as installed, so its `requires 'perl'` is as env.json recorded it
    if perl && let Some((version, arch, p, _)) = crate::project::other_perl_given(ctx, &env["perl"], requires_in(env)) {
        return Some(Stale::Perl(format!("{} ({})", p.cfg("version"), p.archname), format!("{version} ({arch})")));
    }
    let dirs = ["inc", "path"].into_iter().flat_map(|k| env[k].as_array().into_iter().flatten()).filter_map(|v| v.as_str());
    for d in dirs {
        if !Path::new(d).exists() {
            return Some(Stale::Build(d.to_string()));
        }
    }
    None
}

/// env.json's record of the cpanfile's `requires 'perl'`: Some(None) for none; None from a
/// caravan that didn't record it
fn requires_in(env: &serde_json::Value) -> Option<Option<&str>> {
    let r = env["perl"].get("requires")?;
    if r.is_null() { Some(None) } else { r.as_str().map(Some) }
}

/// The cpanfile's `requires 'perl'` as env.json recorded it, when env.json is from this
/// cpanfile as it is now (its sha256 matches): exec and run pick the perl from it without
/// evaluating the cpanfile. None: the cpanfile changed, or env.json didn't record it.
pub(crate) fn recorded_requires_perl(ctx: &Ctx, env: &serde_json::Value) -> Option<Option<String>> {
    let recorded = env["inputs"]["cpanfile"].as_str()?;
    if Some(recorded) != sha(&ctx.project().cpanfile).as_deref() {
        return None;
    }
    requires_in(env).map(|r| r.map(String::from))
}

/// Whether env.json's features were inherited (from caravan.toml, or none by default) and
/// caravan.toml now selects others; an explicit selection stays as chosen
fn inherited_features_changed(ctx: &Ctx, env: &serde_json::Value) -> bool {
    let (mut had, explicit) = crate::project::recorded_features(env);
    if explicit {
        return false;
    }
    let mut now: Vec<String> = ctx.inherited_features().0;
    had.sort();
    now.sort();
    now.dedup();
    had != now
}

/// `caravan exec`: what it says when the install doesn't match (it never installs). The perl
/// has its own warning (warn_other_perl); an env.json without inputs says nothing.
pub(crate) fn warn_exec(ctx: &Ctx, env: &serde_json::Value) {
    if ctx.prepared {
        return;
    }
    let p = ctx.project();
    let what = match check(ctx, Some(env), false) {
        Some(Stale::Cpanfile) => format!("{} has changed", p.name),
        Some(Stale::Snapshot(_)) => format!("{} has changed", p.snapshot_name()),
        Some(Stale::Build(_)) => "a build this project uses is gone".into(),
        Some(Stale::Features) => format!("{} have changed", ctx.features_source()),
        Some(Stale::Older) => {
            let flag = p.flag();
            eprintln!("! {} is from an older caravan, which may have left more of the system perl's dirs on @INC or counted as core a module this perl was built without; run `caravan install{flag}` (or `caravan run{flag}`, which installs first) to update it.", p.env_json().strip_prefix(ctx.root()).map_or_else(|_| p.env_json(), Path::to_path_buf).display());
            return;
        }
        Some(Stale::PurePerl(true, from)) => format!("{} asks for pure-Perl builds", crate::context::pure_perl_source(from)),
        Some(Stale::PurePerl(false, _)) => "pure-Perl builds are no longer asked for".into(),
        Some(Stale::LockTestDeps(true)) => "lock-test-deps has been turned on".into(),
        Some(Stale::LockTestDeps(false)) => "lock-test-deps has been turned off".into(),
        _ => return,
    };
    let flag = p.flag();
    eprintln!("! {what} since the last `caravan install{flag}`; run it (or `caravan run{flag}`, which installs first) to pick up the changes.");
}

/// `caravan run` in a project: install first, as `caravan install` does (the snapshot's versions,
/// the last feature selection), when the install doesn't match the project. `frozen`: the
/// snapshot must be there and stay as it is (`caravan install --frozen`); builds still run.
pub fn prepare_run(ctx: &Ctx, frozen: bool) -> Result<(), ExitCode> {
    install_if_stale(ctx, frozen, "caravan run")
}

/// Install the project first when the install doesn't match it, for `cmd` (`caravan run`, and
/// `caravan test-deps` with lock-test-deps), which says why
pub(crate) fn install_if_stale(ctx: &Ctx, frozen: bool, cmd: &str) -> Result<(), ExitCode> {
    if check(ctx, read_env(ctx).as_ref(), true).is_none() {
        return Ok(());
    }
    let _lock = lock(ctx).map_err(|e| {
        crate::errors::print_error(format!("{}: {e}", ctx.in_root(PROJECT_STATE_DIR).join("lock").display()));
        ExitCode::from(1)
    })?;
    // another run may have installed it while this one waited
    let env = read_env(ctx);
    let Some(stale) = check(ctx, env.as_ref(), true) else { return Ok(()) };
    let p = ctx.project();
    let (snap, flag) = (p.snapshot_name(), p.flag());
    let has_snapshot = p.snapshot.exists();
    if frozen && !has_snapshot {
        eprintln!("error: {cmd} --frozen installs {snap}'s versions, and there's none here. Run `caravan install{flag}` first, and commit the snapshot");
        return Err(ExitCode::from(1));
    }
    // the last explicit selection, else what caravan.toml selects now
    let features = match env.as_ref().map(crate::project::recorded_features) {
        Some((f, true)) => f,
        _ => ctx.inherited_features().0,
    };
    let features = if features.is_empty() { "none".to_string() } else { features.join(", ") };
    let pp = if ctx.pure_perl().on { ", pure-Perl" } else { "" };
    // before anything builds: CPAN builds run code
    eprintln!(
        "{cmd}: {}; installing the project first, {} (features: {features}{pp})",
        stale.reason(ctx),
        if has_snapshot { format!("with {snap}'s versions") } else { format!("writing {snap}") }
    );
    let mut args = vec!["install".to_string()];
    if frozen {
        args.push("--frozen".into());
    }
    let code = crate::script::install_quietly(ctx.clone(), args);
    if code != ExitCode::SUCCESS {
        return Err(code);
    }
    Ok(())
}

/// Each project's `.caravan/lock` this process holds: the file, and how many hold it. flock(2)
/// locks belong to an open file, so a second open in the same process would wait on itself.
/// A process can hold more than one project's (`caravan run --with`'s environment, inside the
/// project's install).
static LOCKS: Mutex<Vec<(PathBuf, crate::atomic::FileLock, usize)>> = Mutex::new(Vec::new());

/// Holds a project's lock until dropped.
pub(crate) struct Guard(PathBuf);

/// Take the project's `.caravan/lock` (made if needed), waiting for another caravan's install to finish.
pub(crate) fn lock(ctx: &Ctx) -> std::io::Result<Guard> {
    let dir = ctx.in_root(PROJECT_STATE_DIR);
    let path = std::path::absolute(dir.join("lock")).unwrap_or_else(|_| dir.join("lock"));
    let mut held = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, n)) = held.iter_mut().find(|(p, _, _)| *p == path) {
        *n += 1;
        return Ok(Guard(path));
    }
    std::fs::create_dir_all(&dir)?;
    let f = crate::atomic::FileLock::take_or(&path, || eprintln!("caravan: waiting for another caravan to finish installing this project"))?;
    held.push((path.clone(), f, 1));
    Ok(Guard(path))
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut held = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = held.iter().position(|(p, _, _)| *p == self.0) {
            held[i].2 -= 1;
            if held[i].2 == 0 {
                // dropping it releases the flock
                held.remove(i);
            }
        }
    }
}
