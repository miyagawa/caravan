//! Whether a project's install in `.bead/` matches what it was made from (PER-136): `bead run`
//! installs first when it doesn't; `bead exec` only says so. `.bead/env.json` records the
//! inputs (the cpanfile's and cpanfile.snapshot's sha256), the perl, the builds on @INC and
//! the feature selection; nothing else is kept. Installs take `.bead/lock`, so concurrent
//! runs build once, and env.json is written last, so a run never sees a half-built install.

use crate::carmel::{in_root, NATIVE_DIR};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The project's cpanfile (PERL_CARMEL_CPANFILE names another)
fn cpanfile_path() -> PathBuf {
    match std::env::var("PERL_CARMEL_CPANFILE") {
        Ok(p) if !p.is_empty() => std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p)),
        _ => in_root("cpanfile"),
    }
}

fn snapshot_path() -> PathBuf {
    PathBuf::from(format!("{}.snapshot", cpanfile_path().display()))
}

fn sha(p: &Path) -> Option<String> {
    crate::perls::sha256_file(p).ok()
}

/// What env.json's `inputs` holds: the sha256 of the cpanfile and cpanfile.snapshot (null
/// for none) the install was made from. `bead install` calls it once the snapshot is written.
pub(crate) fn inputs() -> serde_json::Value {
    serde_json::json!({"cpanfile": sha(&cpanfile_path()), "snapshot": sha(&snapshot_path())})
}

/// .bead/env.json, parsed; None when there's none (or it isn't JSON)
fn read_env() -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(in_root(NATIVE_DIR).join("env.json")).ok()?).ok()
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
}

impl Stale {
    fn reason(&self) -> String {
        match self {
            Stale::NotInstalled => "the project isn't installed yet".into(),
            Stale::Unrecorded => ".bead/env.json is from an older bead".into(),
            Stale::Cpanfile => "the cpanfile changed since the last install".into(),
            Stale::Snapshot(true) => "cpanfile.snapshot changed since the last install".into(),
            Stale::Snapshot(false) => "there's no cpanfile.snapshot".into(),
            Stale::Perl(now, was) => format!("this is perl {now}, and the project was installed for perl {was}"),
            Stale::Build(p) => format!("a build it uses is gone ({p})"),
        }
    }
}

/// Whether env.json matches the cpanfile, the snapshot, the perl that would run (`perl`;
/// exec has its own warning for that) and the artifact repository. Cheap enough for every
/// `bead exec`: two file hashes and a stat per build; the perl is probed only when its path
/// changed.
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
    if perl && let Some((version, arch, p, _)) = crate::carmel::other_perl(&env["perl"]) {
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

/// `bead exec`: what it says when the install doesn't match (it never installs). The perl
/// has its own warning (warn_other_perl); an env.json without inputs says nothing.
pub(crate) fn warn_exec(env: &serde_json::Value) {
    if PREPARED.load(Ordering::Relaxed) {
        return;
    }
    let what = match check(Some(env), false) {
        Some(Stale::Cpanfile) => "cpanfile has changed",
        Some(Stale::Snapshot(_)) => "cpanfile.snapshot has changed",
        Some(Stale::Build(_)) => "a build this project uses is gone",
        _ => return,
    };
    eprintln!("! {what} since the last `bead install`; run it (or `bead run`, which installs first) to pick up the changes.");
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
    let has_snapshot = snapshot_path().exists();
    if frozen && !has_snapshot {
        eprintln!("error: bead run --frozen installs cpanfile.snapshot's versions, and there's none here. Run `bead install` first, and commit the snapshot.");
        return Err(ExitCode::from(1));
    }
    let features: Vec<&str> = env.as_ref().and_then(|e| e["features"].as_array()).into_iter().flatten().filter_map(|v| v.as_str()).collect();
    let features = if features.is_empty() { "none".to_string() } else { features.join(", ") };
    // before anything builds: CPAN builds run code
    eprintln!(
        "bead run: {}; installing the project first, {} (features: {features})",
        stale.reason(),
        if has_snapshot { "with cpanfile.snapshot's versions" } else { "writing cpanfile.snapshot" }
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
