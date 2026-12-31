//! Whether a project's install in `.caravan/` matches what it was made from.
//! env.json is written last, so a run never sees a half-built install.

use crate::project::PROJECT_STATE_DIR;
use crate::context::Ctx;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static NAMED: OnceLock<Option<PathBuf>> = OnceLock::new();
/// a script's or a tool's environment: its own cpanfile, not the one named
static IGNORE_NAMED: AtomicBool = AtomicBool::new(false);
static FROM_ENV: AtomicBool = AtomicBool::new(false);
static NOTICE: AtomicBool = AtomicBool::new(false);
/// decided before a command changes directory
static SHOWN: OnceLock<String> = OnceLock::new();
static ALIASED: AtomicBool = AtomicBool::new(false);

/// Its directory is resolved (`..` and links), its own name kept
fn absolute_cpanfile(p: &str) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => abs,
    }
}

pub(crate) fn env_cpanfile() -> Option<String> {
    std::env::var("CARAVAN_CPANFILE").ok().filter(|f| !f.is_empty())
}

/// Called once, before anything looks the project up. Err: it named a file that isn't there.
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

pub(crate) fn named_by_env() -> bool {
    FROM_ENV.load(Ordering::Relaxed) && named().is_some()
}

pub(crate) fn allow_notice() {
    NOTICE.store(true, Ordering::Relaxed);
}

/// The first time only, and only if `allow_notice` was called: an install that `caravan run`
/// starts says nothing
pub(crate) fn notice_cpanfile() -> Option<&'static str> {
    (NOTICE.swap(false, Ordering::Relaxed) && named_by_env()).then(|| SHOWN.get().map(String::as_str)).flatten()
}

pub(crate) fn set_aliased() {
    ALIASED.store(true, Ordering::Relaxed);
}

/// An alias runs: what it starts keeps CARAVAN_CPANFILE as the user set it
pub(crate) fn aliased() -> bool {
    ALIASED.load(Ordering::Relaxed)
}

pub(crate) fn named() -> Option<&'static Path> {
    if IGNORE_NAMED.load(Ordering::Relaxed) {
        return None;
    }
    NAMED.get().and_then(|n| n.as_deref())
}

pub(crate) fn ignore_named() {
    IGNORE_NAMED.store(true, Ordering::Relaxed);
}

pub(crate) struct Project {
    pub cpanfile: PathBuf,
    pub snapshot: PathBuf,
    /// `.caravan/` for the root's `cpanfile`, `.caravan/projects/<id>/` for another
    pub state: PathBuf,
    /// its path from the root ("cpanfile.dev"), or its absolute path when it's elsewhere
    pub name: String,
    pub default: bool,
}

/// `%` and `/` are escaped, so two cpanfiles never share one and the name says which it is
pub(crate) fn state_id(name: &str) -> String {
    name.replace('%', "%25").replace('/', "%2F")
}

impl Project {
    pub(crate) fn env_json(&self) -> PathBuf {
        self.state.join("env.json")
    }

    pub(crate) fn snapshot_name(&self) -> String {
        crate::paths::file_name(&self.snapshot)
    }

    pub(crate) fn flag(&self) -> String {
        if self.default { String::new() } else { format!(" --cpanfile {}", self.name) }
    }

}

fn sha(p: &Path) -> Option<String> {
    crate::hash::sha256_file(p).ok()
}

/// `snapshot`: the one `caravan install` is about to write; None: the one there
pub(crate) fn inputs_with(ctx: &Ctx, snapshot: Option<&[u8]>) -> serde_json::Value {
    let p = ctx.project();
    let snap = match snapshot {
        Some(b) => Some(crate::hash::sha256_hex(b)),
        None => sha(&p.snapshot),
    };
    serde_json::json!({"cpanfile": sha(&p.cpanfile), "snapshot": snap})
}

/// Raised when what env.json records for exec changes meaning, so an older caravan's install is
/// installed again. 2: `hide_inc` has the vendor dirs. 3: a pin this perl's core has newer is left
/// to core. 4: a module of an extension this perl was built without (DB_File) isn't core.
pub(crate) const ENV_VERSION: u64 = 4;

pub(crate) fn read_env(ctx: &Ctx) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(ctx.project().env_json()).ok()?).ok()
}

#[derive(Debug, PartialEq)]
pub(crate) enum Stale {
    NotInstalled,
    /// env.json from a caravan that didn't record its inputs
    Unrecorded,
    Older,
    Cpanfile,
    /// the snapshot changed, or there's none now (false)
    Snapshot(bool),
    /// this perl (version, archname) isn't the one installed for (version, archname)
    Perl(String, String),
    Build(String),
    Features,
    /// (true: pure-Perl now; and what asks)
    PurePerl(bool, &'static str),
    /// (true: on now)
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

/// Cheap enough for every `caravan exec`: two file hashes and a stat per build. The perl is probed
/// only when its path changed, and the cpanfile is never evaluated.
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
    let pp = crate::context::recorded_pure_perl(env);
    if pp.from != crate::context::PURE_PERL_EXPLICIT {
        let (now, from) = ctx.inherited_pure_perl();
        if now != pp.on {
            return Some(Stale::PurePerl(now, from));
        }
    }
    let locks = ctx.lock_test_deps();
    if env["lock_test_deps"].as_bool().unwrap_or(false) != locks {
        return Some(Stale::LockTestDeps(locks));
    }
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

/// Some(None): the cpanfile has none; None: an env.json that didn't record it
fn requires_in(env: &serde_json::Value) -> Option<Option<&str>> {
    let r = env["perl"].get("requires")?;
    if r.is_null() { Some(None) } else { r.as_str().map(Some) }
}

/// None: the cpanfile changed, or env.json didn't record it
pub(crate) fn recorded_requires_perl(ctx: &Ctx, env: &serde_json::Value) -> Option<Option<String>> {
    let recorded = env["inputs"]["cpanfile"].as_str()?;
    if Some(recorded) != sha(&ctx.project().cpanfile).as_deref() {
        return None;
    }
    requires_in(env).map(|r| r.map(String::from))
}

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

/// The perl has its own warning (warn_other_perl)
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

/// `frozen`: the snapshot must be there and stay as it is; builds still run
pub fn prepare_run(ctx: &Ctx, frozen: bool) -> Result<(), ExitCode> {
    install_if_stale(ctx, frozen, "caravan run")
}

pub(crate) fn install_if_stale(ctx: &Ctx, frozen: bool, cmd: &str) -> Result<(), ExitCode> {
    if check(ctx, read_env(ctx).as_ref(), true).is_none() {
        return Ok(());
    }
    let _lock = lock(ctx).map_err(|e| {
        crate::errors::exit_with(1, format!("{}: {e}", ctx.in_root(PROJECT_STATE_DIR).join("lock").display()))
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
    let code = crate::script::install_quietly(ctx.clone(), crate::script::run_level(), frozen);
    if code != ExitCode::SUCCESS {
        return Err(code);
    }
    Ok(())
}

/// Each lock this process holds, with how many hold it. flock(2) locks belong to an open file, so
/// a second open in the same process would wait on itself.
static LOCKS: Mutex<Vec<(PathBuf, crate::atomic::FileLock, usize)>> = Mutex::new(Vec::new());

pub(crate) struct Guard(PathBuf);

pub(crate) fn lock(ctx: &Ctx) -> std::io::Result<Guard> {
    let dir = ctx.in_root(PROJECT_STATE_DIR);
    let path = std::path::absolute(dir.join("lock")).unwrap_or_else(|_| dir.join("lock"));
    let mut held = crate::sync::lock(&LOCKS);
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
        let mut held = crate::sync::lock(&LOCKS);
        if let Some(i) = held.iter().position(|(p, _, _)| *p == self.0) {
            held[i].2 -= 1;
            if held[i].2 == 0 {
                held.remove(i);
            }
        }
    }
}
