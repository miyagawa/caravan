//! Whether a project's install in `.bead/` matches what it was made from (PER-136): `bead run`
//! installs first when it doesn't; `bead exec` only says so. `.bead/env.json` records the
//! inputs (the cpanfile's and cpanfile.snapshot's sha256), the perl, the builds on @INC and
//! the feature selection; nothing else is kept. Installs take `.bead/lock`, so concurrent
//! runs build once, and env.json is written last, so a run never sees a half-built install.

//!
//! A project may have several cpanfiles (`--cpanfile FILE`, or PERL_CARMEL_CPANFILE): each has
//! its own snapshot (FILE.snapshot) and its own installed state (`Project::state`), so switching
//! between them reinstalls nothing; the artifact repository is shared. `project()` is the one
//! place those paths come from.

use crate::carmel::{in_root, NATIVE_DIR};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// The cpanfile named for this run (`--cpanfile FILE`, else PERL_CARMEL_CPANFILE), made
/// absolute against the directory bead was started in, and whether `--cpanfile` named it
static NAMED: OnceLock<Option<(PathBuf, bool)>> = OnceLock::new();
/// a script's or a tool's environment: its own cpanfile, not the one named
static IGNORE_NAMED: AtomicBool = AtomicBool::new(false);

/// A named cpanfile's path, from the invocation directory: its directory resolved (`..` and
/// links), its own name kept
fn absolute_cpanfile(p: &str) -> PathBuf {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    match (abs.parent().and_then(|d| std::fs::canonicalize(d).ok()), abs.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => abs,
    }
}

/// Set the cpanfile `--cpanfile` named (None: PERL_CARMEL_CPANFILE's, if any). Called once,
/// before anything looks the project up. Err: `--cpanfile` named a file that isn't there.
pub(crate) fn set_named(arg: Option<&str>) -> Result<(), String> {
    let named = match arg {
        Some("") => return Err("--cpanfile needs a file".into()),
        Some(a) => {
            let p = absolute_cpanfile(a);
            if !p.is_file() {
                return Err(format!("--cpanfile {a}: there's no {}", p.display()));
            }
            Some((p, true))
        }
        None => from_env(),
    };
    let _ = NAMED.set(named);
    Ok(())
}

fn from_env() -> Option<(PathBuf, bool)> {
    std::env::var("PERL_CARMEL_CPANFILE").ok().filter(|p| !p.is_empty()).map(|p| (absolute_cpanfile(&p), false))
}

/// The cpanfile named for this run, if one was
pub(crate) fn named() -> Option<&'static Path> {
    if IGNORE_NAMED.load(Ordering::Relaxed) {
        return None;
    }
    NAMED.get_or_init(from_env).as_ref().map(|(p, _)| p.as_path())
}

/// Whether `--cpanfile` (not the environment) named the cpanfile
pub(crate) fn named_by_arg() -> bool {
    !IGNORE_NAMED.load(Ordering::Relaxed) && NAMED.get().and_then(|n| n.as_ref()).is_some_and(|(_, a)| *a)
}

/// A script's or a tool's environment: the cpanfile named for the run isn't its own
pub(crate) fn ignore_named() {
    IGNORE_NAMED.store(true, Ordering::Relaxed);
}

/// The project a native command acts on: its cpanfile, snapshot and installed state
pub(crate) struct Project {
    pub root: PathBuf,
    pub cpanfile: PathBuf,
    pub snapshot: PathBuf,
    /// what `bead install` writes for this cpanfile and `bead exec` reads: env.json and
    /// Bead/Setup.pm. `.bead/` for the root's `cpanfile`, `.bead/projects/<id>/` for another.
    pub state: PathBuf,
    /// the cpanfile as the project names it: its path from the root ("cpanfile.dev"), or its
    /// absolute path when it's elsewhere
    pub name: String,
    pub default: bool,
}

/// `<root>/.bead/projects/<id>`: the cpanfile's path from the root with `%` and `/` escaped,
/// so two cpanfiles never share one and the name says which it is
fn state_id(name: &str) -> String {
    name.replace('%', "%25").replace('/', "%2F")
}

pub(crate) fn project() -> Project {
    let root = crate::carmel::project_root();
    let cpanfile = named().map(Path::to_path_buf).unwrap_or_else(|| root.join("cpanfile"));
    let default = cpanfile.file_name().is_some_and(|n| n == "cpanfile") && cpanfile.parent() == Some(root.as_path());
    let name = match cpanfile.strip_prefix(&root) {
        Ok(rel) => rel.to_string_lossy().into_owned(),
        Err(_) => cpanfile.to_string_lossy().into_owned(),
    };
    let state = if default { root.join(NATIVE_DIR) } else { root.join(NATIVE_DIR).join("projects").join(state_id(&name)) };
    let snapshot = PathBuf::from(format!("{}.snapshot", cpanfile.display()));
    Project { root, cpanfile, snapshot, state, name, default }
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

    /// Who a rolled-out lib in `dir` belongs to, as `.bead-cpanfile` in it records: the
    /// cpanfile's name in the project when the lib is in it, else its absolute path
    pub(crate) fn owner_for(&self, dir: &Path) -> String {
        if dir.starts_with(&self.root) { self.name.clone() } else { self.cpanfile.display().to_string() }
    }
}

fn cpanfile_path() -> PathBuf {
    project().cpanfile
}

fn snapshot_path() -> PathBuf {
    project().snapshot
}

fn sha(p: &Path) -> Option<String> {
    crate::perls::sha256_file(p).ok()
}

/// What env.json's `inputs` holds: the sha256 of the cpanfile and cpanfile.snapshot (null
/// for none) the install was made from: `snapshot`, the one `bead install` is about to
/// write, or the one there.
pub(crate) fn inputs_with(snapshot: Option<&[u8]>) -> serde_json::Value {
    use sha2::Digest;
    let snap = match snapshot {
        Some(b) => Some(sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect::<String>()),
        None => sha(&snapshot_path()),
    };
    serde_json::json!({"cpanfile": sha(&cpanfile_path()), "snapshot": snap})
}

/// This cpanfile's env.json, parsed; None when there's none (or it isn't JSON)
fn read_env() -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(project().env_json()).ok()?).ok()
}

/// Why the install doesn't match the project, if it doesn't.
#[derive(Debug, PartialEq)]
pub(crate) enum Stale {
    NotInstalled,
    /// env.json from a bead that didn't record its inputs
    Unrecorded,
    Cpanfile,
    /// the snapshot changed, or there's none now (false)
    Snapshot(bool),
    /// this perl (version, archname) isn't the one installed for (version, archname)
    Perl(String, String),
    /// a build on @INC or PATH is gone from the artifact repository
    Build(String),
    /// the install inherited its features, and bead.toml now selects others
    Features,
}

impl Stale {
    pub(crate) fn reason(&self) -> String {
        let snap = project().snapshot_name();
        match self {
            Stale::NotInstalled => "the project isn't installed yet".into(),
            Stale::Unrecorded => "its env.json is from an older bead".into(),
            Stale::Cpanfile => "the cpanfile changed since the last install".into(),
            Stale::Snapshot(true) => format!("{snap} changed since the last install"),
            Stale::Snapshot(false) => format!("there's no {snap}"),
            Stale::Perl(now, was) => format!("this is perl {now}, and the project was installed for perl {was}"),
            Stale::Build(p) => format!("a build it uses is gone ({p})"),
            Stale::Features => format!("{}'s features changed since the last install", crate::bead_toml::NAME),
        }
    }
}

/// Whether env.json matches the cpanfile, the snapshot, the perl that would run (`perl`;
/// exec has its own warning for that) and the artifact repository. Cheap enough for every
/// `bead exec`: two file hashes and a stat per build; the perl is probed only when its path
/// changed, and the cpanfile is never evaluated (env.json records its `requires 'perl'`).
pub(crate) fn check(env: Option<&serde_json::Value>, perl: bool) -> Option<Stale> {
    let Some(env) = env else { return Some(Stale::NotInstalled) };
    let recorded = &env["inputs"];
    if !recorded.is_object() {
        return Some(Stale::Unrecorded);
    }
    if recorded["cpanfile"].as_str() != sha(&cpanfile_path()).as_deref() {
        return Some(Stale::Cpanfile);
    }
    let snap = sha(&snapshot_path());
    if recorded["snapshot"].as_str() != snap.as_deref() {
        return Some(Stale::Snapshot(snap.is_some()));
    }
    if inherited_features_changed(env) {
        return Some(Stale::Features);
    }
    // the cpanfile is as installed, so its `requires 'perl'` is as env.json recorded it
    if perl && let Some((version, arch, p, _)) = crate::carmel::other_perl_given(&env["perl"], requires_in(env)) {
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
/// bead that didn't record it
fn requires_in(env: &serde_json::Value) -> Option<Option<&str>> {
    let r = env["perl"].get("requires")?;
    if r.is_null() { Some(None) } else { r.as_str().map(Some) }
}

/// The cpanfile's `requires 'perl'` as env.json recorded it, when env.json is from this
/// cpanfile as it is now (its sha256 matches): exec and run pick the perl from it without
/// evaluating the cpanfile. None: the cpanfile changed, or env.json didn't record it.
pub(crate) fn recorded_requires_perl(env: &serde_json::Value) -> Option<Option<String>> {
    let recorded = env["inputs"]["cpanfile"].as_str()?;
    if Some(recorded) != sha(&cpanfile_path()).as_deref() {
        return None;
    }
    requires_in(env).map(|r| r.map(String::from))
}

/// Whether env.json's features were inherited (from bead.toml, or none by default) and
/// bead.toml now selects others; an explicit selection stays as chosen
fn inherited_features_changed(env: &serde_json::Value) -> bool {
    let (mut had, explicit) = crate::carmel::recorded_features(env);
    if explicit {
        return false;
    }
    let mut now: Vec<String> = crate::bead_toml::get().and_then(|c| c.features.as_ref()).map(|f| f.value.clone()).unwrap_or_default();
    had.sort();
    now.sort();
    now.dedup();
    had != now
}

/// `bead exec`: what it says when the install doesn't match (it never installs). The perl
/// has its own warning (warn_other_perl); an env.json without inputs says nothing.
pub(crate) fn warn_exec(env: &serde_json::Value) {
    if PREPARED.load(Ordering::Relaxed) {
        return;
    }
    let p = project();
    let what = match check(Some(env), false) {
        Some(Stale::Cpanfile) => format!("{} has changed", p.name),
        Some(Stale::Snapshot(_)) => format!("{} has changed", p.snapshot_name()),
        Some(Stale::Build(_)) => "a build this project uses is gone".into(),
        Some(Stale::Features) => format!("{}'s features have changed", crate::bead_toml::NAME),
        _ => return,
    };
    let flag = p.flag();
    eprintln!("! {what} since the last `bead install{flag}`; run it (or `bead run{flag}`, which installs first) to pick up the changes.");
}

/// `bead run` checked (and installed) already: exec needn't check again
static PREPARED: AtomicBool = AtomicBool::new(false);

/// `bead run` in a project: install first, as `bead install` does (the snapshot's versions,
/// the last feature selection), when the install doesn't match the project. `frozen`: the
/// snapshot must be there and stay as it is (`bead install --frozen`); builds still run.
pub fn prepare_run(root: &Path, frozen: bool) -> Result<(), ExitCode> {
    PREPARED.store(true, Ordering::Relaxed);
    if check(read_env().as_ref(), true).is_none() {
        return Ok(());
    }
    let _lock = lock().map_err(|e| {
        eprintln!("! {}: {e}", in_root(NATIVE_DIR).join("lock").display());
        ExitCode::from(1)
    })?;
    // another run may have installed it while this one waited
    let env = read_env();
    let Some(stale) = check(env.as_ref(), true) else { return Ok(()) };
    let p = project();
    let (snap, flag) = (p.snapshot_name(), p.flag());
    let has_snapshot = p.snapshot.exists();
    if frozen && !has_snapshot {
        eprintln!("error: bead run --frozen installs {snap}'s versions, and there's none here. Run `bead install{flag}` first, and commit the snapshot.");
        return Err(ExitCode::from(1));
    }
    // the last explicit selection, else what bead.toml selects now
    let features = match env.as_ref().map(crate::carmel::recorded_features) {
        Some((f, true)) => f,
        _ => crate::bead_toml::get().and_then(|c| c.features.as_ref()).map(|f| f.value.clone()).unwrap_or_default(),
    };
    let features = if features.is_empty() { "none".to_string() } else { features.join(", ") };
    // before anything builds: CPAN builds run code
    eprintln!(
        "bead run: {}; installing the project first, {} (features: {features})",
        stale.reason(),
        if has_snapshot { format!("with {snap}'s versions") } else { format!("writing {snap}") }
    );
    let mut args = vec!["install".to_string()];
    if frozen {
        args.push("--frozen".into());
    }
    let code = crate::script::install_quietly(root, args);
    if code != ExitCode::SUCCESS {
        return Err(code);
    }
    Ok(())
}

/// The project's `.bead/lock`, held by this process: (the file, how many hold it). flock(2)
/// locks belong to an open file, so a second open in the same process would wait on itself.
static LOCK: Mutex<Option<(std::fs::File, usize)>> = Mutex::new(None);

/// Holds the project's lock until dropped.
pub(crate) struct Guard;

/// Take `.bead/lock` (made if needed), waiting for another bead's install to finish.
pub(crate) fn lock() -> std::io::Result<Guard> {
    use std::os::fd::AsRawFd;
    let mut held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, n)) = held.as_mut() {
        *n += 1;
        return Ok(Guard);
    }
    let dir = in_root(NATIVE_DIR);
    std::fs::create_dir_all(&dir)?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock"))?;
    // SAFETY: flock on an fd this File owns
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        eprintln!("bead: waiting for another bead to finish installing this project");
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    *held = Some((f, 1));
    Ok(Guard)
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, n)) = held.as_mut() {
            *n -= 1;
            if *n == 0 {
                // closing the file releases the flock
                *held = None;
            }
        }
    }
}
