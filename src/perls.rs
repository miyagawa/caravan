//! Perl management, uv-style: prebuilt relocatable perls (skaji/relocatable-perl)
//! downloaded into $CARAVAN_HOME/perls/<release>, plus the perls plenv and perlbrew
//! already have. A version pin (`.perl-version`, plenv-compatible) or `--perl 5.44`
//! picks one directly: no shims.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use crate::context::Ctx;

const RELEASES: &str = "https://api.github.com/repos/skaji/relocatable-perl/releases?per_page=100";

/// Whether the pin (or a cpanfile's `requires 'perl'`) chooses the perl, and a perl that
/// isn't installed is downloaded: on for all but the cpanm front end and `caravan debug`,
/// which use an installed perl (--perl's, else the one on PATH).
pub static AUTO_INSTALL: AtomicBool = AtomicBool::new(false);

/// Set by a command that only reads (`caravan info`, `caravan lib info`): the perl is chosen as
/// ever, and one that isn't installed is an error, never a download
pub static READ_ONLY: AtomicBool = AtomicBool::new(false);

pub fn perls_dir() -> PathBuf {
    crate::caravan_home().join("perls")
}

#[derive(Debug, Clone)]
pub struct Found {
    /// e.g. "5.44.0" (managed perls: the release tag, e.g. "5.44.0.1")
    pub name: String,
    pub version: Vec<u64>,
    pub perl: PathBuf,
    pub source: &'static str,
}

fn parse_version(s: &str) -> Option<Vec<u64>> {
    let s = s.trim_start_matches("perl-").trim_start_matches('v');
    let mut out = vec![];
    for part in s.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            break;
        }
        out.push(digits.parse().ok()?);
        if digits.len() != part.len() {
            break; // 5.36.0-RC2: stop at the suffix
        }
    }
    (out.len() >= 2 && out[0] == 5).then_some(out)
}

/// A release candidate, trial or blead build, by its name ("5.36.0-RC2", "perl-5.38.0-rc1",
/// "blead"): picked only when its name is asked for
fn is_prerelease(name: &str) -> bool {
    let s = name.trim_start_matches("perl-").trim_start_matches('v');
    let suffix = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').to_ascii_lowercase();
    suffix.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        w == "trial" || w == "blead" || w.strip_prefix("rc").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    })
}

/// A development perl: an odd minor version (5.37.x)
fn is_dev(v: &[u64]) -> bool {
    v.get(1).is_some_and(|m| m % 2 == 1)
}

/// Does `have` match the requested `want` (a prefix at component boundaries: 5.44 matches 5.44.0.1)?
fn matches(have: &[u64], want: &[u64]) -> bool {
    have.len() >= want.len() && have[..want.len()] == *want
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Every perl we know about: managed ones, then plenv's and perlbrew's.
pub fn installed() -> Vec<Found> {
    let mut out = vec![];
    let mut scan = |dir: PathBuf, source: &'static str| {
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut v: Vec<Found> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let perl = e.path().join("bin/perl");
                (!name.starts_with('.') && perl.is_file()).then_some(())?;
                Some(Found { version: parse_version(&name)?, name, perl, source })
            })
            .collect();
        v.sort_by(|a, b| b.version.cmp(&a.version));
        out.extend(v);
    };
    scan(perls_dir(), "caravan");
    scan(plenv_root().join("versions"), "plenv");
    let perlbrew = std::env::var_os("PERLBREW_ROOT").map(PathBuf::from).unwrap_or_else(|| home().join("perl5/perlbrew"));
    scan(perlbrew.join("perls"), "perlbrew");
    out
}

/// The best installed perl for a version request ("5.44", "5.42.2", "perl-5.36.0"): an
/// exact name first, then the highest release matching the prefix, managed perls winning ties.
/// A release candidate (5.36.0-RC2) is picked only by its name, never for 5.36 or 5.36.0.
pub fn find_installed(spec: &str) -> Option<Found> {
    find_among(installed(), spec)
}

/// `find_installed`, among `all`
fn find_among(all: Vec<Found>, spec: &str) -> Option<Found> {
    if let Some(f) = all.iter().find(|f| f.name == spec || f.name == format!("perl-{spec}")) {
        return Some(f.clone());
    }
    let want = parse_version(spec)?;
    all.into_iter().filter(|f| matches(&f.version, &want) && !is_prerelease(&f.name)).max_by(prefer)
}

/// Order perls for picking the best one: the higher version, then caravan's own
fn prefer(a: &Found, b: &Found) -> std::cmp::Ordering {
    a.version.cmp(&b.version).then((a.source == "caravan").cmp(&(b.source == "caravan")))
}

fn plenv_root() -> PathBuf {
    std::env::var_os("PLENV_ROOT").map(PathBuf::from).unwrap_or_else(|| home().join(".plenv"))
}

/// The perl a version pin names, without downloading: an installed perl (`find_installed`), a
/// plenv perl by its own name, or the perl on PATH when its version is exactly the pin
pub fn find_pinned(spec: &str) -> Option<PathBuf> {
    find_installed(spec).map(|f| f.perl).or_else(|| plenv_named(spec)).or_else(|| path_perl_exact(spec))
}

/// The perl on PATH (a plenv shim resolved) when its version is exactly `spec`, a full
/// release version (5.42.3): the perl a CI setup or a Docker image provides for a project
/// pinned to that version. Never for a short version (5.42) or a name with a suffix
/// (5.36.0-RC2, a plenv build named 5.42.3-thr).
fn path_perl_exact(spec: &str) -> Option<PathBuf> {
    let bare = spec.trim_start_matches("perl-").trim_start_matches('v');
    if !bare.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let want = parse_version(bare).filter(|v| v.len() == 3)?;
    let found = crate::perl::which("perl")?;
    let perl = match crate::perl::resolve_plenv_shim(&found) {
        Some(p) => p,
        // a shim plenv can't resolve fails for this pin
        None if crate::perl::is_plenv_shim(&found) => return None,
        None => found,
    };
    let version = crate::perl::Perl::detect_cached(&perl).ok()?.version;
    (parse_version(&crate::perl::dotted(&version))? == want).then(|| {
        crate::trace::mark(|| format!("perl {spec} is the one on PATH ({})", perl.display()));
        perl
    })
}

/// A plenv perl by a name that isn't a version (plenv names a build anything: "myperl")
fn plenv_named(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.starts_with('.') || name.contains('/') {
        return None;
    }
    let perl = plenv_root().join("versions").join(name).join("bin/perl");
    perl.is_file().then_some(perl)
}

/// Why a missing perl isn't downloaded, None when it may be: CARAVAN_NO_PERL_DOWNLOAD, and for
/// the main CLI's project `ctx` its caravan.toml's `perl.download` (`Settings`)
fn downloads_off(ctx: Option<&Ctx>) -> Option<String> {
    if READ_ONLY.load(Ordering::Relaxed) {
        return Some("this command installs no perl".into());
    }
    ctx.map_or_else(crate::settings::Settings::env, |c| c.settings.clone()).perl_download_off().map(String::from)
}

/// A perl given by its path (or a command name on PATH): it must exist and run as a perl,
/// reporting its version (Perl::detect_cached, as every command reads its perl anyway)
fn perl_at(spec: &str) -> Result<PathBuf> {
    let path = if spec.contains('/') { PathBuf::from(spec) } else { crate::perl::which(spec).ok_or_else(|| anyhow!("{spec:?} isn't a perl version, an installed perl or a path to one (e.g. 5.44, 5.42.2, /usr/bin/perl)"))? };
    if !path.is_file() {
        bail!("no such perl: {spec}");
    }
    match crate::perl::Perl::detect_cached(&path) {
        Ok(p) if !p.version.is_empty() => Ok(path),
        // a perl that fails to start says why (Perl::detect keeps only a perl's message)
        Err(e) if let Some((_, why)) = e.to_string().split_once(":\n") => bail!("{spec} doesn't report a perl version:\n{why}"),
        _ => bail!("{spec} isn't a perl: it doesn't report a perl version"),
    }
}

/// What to write in .perl-version for a version request: the full version, as plenv names
/// its versions (`plenv local` writes 5.44.0; plenv can't find "5.44"). A plenv/perlbrew perl
/// keeps its own name (5.36.0-RC2; perlbrew's perl-5.36.0 as 5.36.0); a caravan perl
/// (relocatable-perl 5.44.0.1, the last number its build) is pinned as the perl's version,
/// 5.44.0, which caravan still resolves to it.
pub fn pin_name(spec: &str) -> String {
    if spec == "system" {
        return spec.to_string();
    }
    match find_installed(spec) {
        Some(f) if f.source == "caravan" => f.version.iter().take(3).map(u64::to_string).collect::<Vec<_>>().join("."),
        Some(f) => f.name.strip_prefix("perl-").unwrap_or(&f.name).to_string(),
        None => spec.to_string(),
    }
}

/// The pin in effect: $CARAVAN_PERL, else the nearest .perl-version (plenv's format: the
/// first word), else none. "system" means the perl in PATH. With a project (`ctx`),
/// .perl-version is looked for from its root, not from cwd, so a subdirectory can't pick
/// another perl than the one the project was installed with.
pub fn pinned(ctx: Option<&Ctx>) -> Option<(String, Option<PathBuf>)> {
    if let Ok(v) = std::env::var("CARAVAN_PERL")
        && !v.is_empty()
    {
        return Some((v, None));
    }
    let cwd = match ctx.and_then(Ctx::pin_base) {
        Some(b) => b.to_path_buf(),
        None => std::env::current_dir().ok()?,
    };
    cwd.ancestors().find_map(|d| {
        let f = d.join(".perl-version");
        let text = std::fs::read_to_string(&f).ok()?;
        Some((text.split_whitespace().next()?.to_string(), Some(f)))
    })
}

/// Turn a --perl value or a pin into a perl binary: "system" (None: the perl on PATH), a
/// path to a perl, an installed perl's name, or a version, looked up among installed perls
/// and, when allowed, downloaded (`ctx`: the project's settings say whether). Anything else
/// (abc, /bin/sh, a missing file) is an error.
pub fn resolve(spec: &str, ctx: Option<&Ctx>) -> Result<Option<PathBuf>> {
    resolve_with(spec, true, ctx)
}

/// `resolve`, downloading a missing version only when `download` (and AUTO_INSTALL) says so;
/// "latest" without a download is the newest installed release
fn resolve_with(spec: &str, download: bool, ctx: Option<&Ctx>) -> Result<Option<PathBuf>> {
    if spec == "latest" && !download {
        let newest = installed().into_iter().filter(|f| !is_prerelease(&f.name) && !is_dev(&f.version)).max_by(prefer);
        return newest.map(|f| Some(f.perl)).ok_or_else(|| anyhow!("no perl is installed: run `caravan perl install`"));
    }
    if spec == "system" {
        return Ok(None);
    }
    if spec.contains('/') {
        return perl_at(spec).map(Some);
    }
    if spec != "latest" {
        if let Some(f) = find_installed(spec) {
            return Ok(Some(f.perl));
        }
        if let Some(p) = plenv_named(spec) {
            return Ok(Some(p));
        }
        if let Some(p) = path_perl_exact(spec) {
            return Ok(Some(p));
        }
        if parse_version(spec).is_none() {
            // a command on PATH (`--perl perl5.36.0`)
            return perl_at(spec).map(Some);
        }
    }
    // no prebuilt perl for this system (musl Linux, Windows): say so, not `caravan perl install`
    if let Err(e) = platform_asset() {
        bail!("perl {spec} isn't installed, and {e:#}{}", system_perl_fix());
    }
    if !AUTO_INSTALL.load(Ordering::Relaxed) || !download {
        bail!("perl {spec} isn't installed: run `caravan perl install {spec}`");
    }
    if let Some(why) = downloads_off(ctx) {
        bail!("perl {spec} isn't installed and {why}: run `caravan perl install {spec}`");
    }
    // --cached is offline
    if !crate::sources::allowed(crate::sources::Service::GitHub) {
        bail!("perl {spec} isn't installed, and {}: run `caravan perl install {spec}` first", crate::sources::current().why());
    }
    eprintln!("perl {spec} isn't installed; installing it");
    match install(spec, false) {
        Ok(f) => Ok(Some(f.perl)),
        Err(e) => match e.downcast::<NoRelease>() {
            Ok(none) => Err(anyhow!("{none}{}", other_perls_hint(&none))),
            Err(e) => Err(e),
        },
    }
}

/// What to do when relocatable-perl has no build of a pinned version: pin the nearest
/// build, or use the perl on PATH
fn other_perls_hint(none: &NoRelease) -> String {
    let mut hints = vec![];
    if let Some(n) = &none.nearest {
        hints.push(format!("pin the nearest build with `caravan perl pin {}`", n.iter().take(3).map(u64::to_string).collect::<Vec<_>>().join(".")));
    }
    hints.extend(path_perl_hint());
    if hints.is_empty() { String::new() } else { format!("\n  To fix: {}", hints.join(", or ")) }
}

/// Use the perl on PATH instead, naming its version and path; None when there's none
fn path_perl_hint() -> Option<String> {
    let p = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p))?;
    let perl = crate::perl::Perl::detect_cached(&p).ok()?;
    Some(format!("set CARAVAN_PERL=system to use the perl on PATH ({}, {})", crate::perl::dotted(&perl.version), p.display()))
}

/// What to do when no perl can be downloaded for this system: use the perl on PATH, which a
/// pin or a --perl version would otherwise pass over
fn system_perl_fix() -> String {
    let with = path_perl_hint().map_or_else(|| "install perl with the system's package manager, then set CARAVAN_PERL=system".to_string(), |h| h.replacen("set CARAVAN_PERL=system", "set CARAVAN_PERL=system (or pass --perl system)", 1));
    format!("\n  To fix: {with}")
}

/// relocatable-perl has no build of the version asked for; `nearest`: its newest build of
/// the same minor version, else of the newest older minor version, else the oldest newer one
#[derive(Debug)]
pub struct NoRelease {
    spec: String,
    nearest: Option<Vec<u64>>,
    nearest_tag: Option<String>,
}

impl std::fmt::Display for NoRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no relocatable-perl release for {} on this platform", self.spec)?;
        if let Some(t) = &self.nearest_tag {
            write!(f, " (the nearest is {t})")?;
        }
        write!(f, ": `caravan perl list --available` lists them")
    }
}

impl std::error::Error for NoRelease {}

/// The release nearest `want` among `rels` (newest first), for NoRelease
fn nearest_release<'a>(rels: &'a [Release], want: &[u64]) -> Option<&'a Release> {
    let minor = &want[..2];
    let stable = || rels.iter().filter(|r| !is_prerelease(&r.tag) && !is_dev(&r.version));
    stable().find(|r| matches(&r.version, minor))
        .or_else(|| stable().find(|r| r.version[..2] < *minor))
        .or_else(|| stable().rfind(|r| r.version[..2] > *minor))
}

/// Check the pin in effect ($CARAVAN_PERL or .perl-version) names a perl that's there, without
/// installing one: "system", a path to a perl, or an installed perl. For exec and run, which
/// would otherwise fall back to the perl on PATH (or plenv's shim, which fails on a version
/// plenv lacks). A version that isn't installed is an error saying how to install it.
pub fn check_pin(ctx: Option<&Ctx>) -> Result<()> {
    let Some((v, file)) = pinned(ctx) else { return Ok(()) };
    if v == "system" || v == "latest" || !v.contains('/') && find_pinned(&v).is_some() {
        return Ok(());
    }
    let named = match &file {
        Some(f) => format!("the perl pinned in {}", f.display()),
        None => "the perl CARAVAN_PERL names".to_string(),
    };
    if !v.contains('/') && parse_version(&v).is_some() {
        if let Err(e) = platform_asset() {
            bail!("{named} ({v}) isn't installed, and {e:#}{}", system_perl_fix());
        }
        bail!("{named} ({v}) isn't installed: run `caravan install` or `caravan perl install {v}`");
    }
    // one line: exec and run print an error without its causes
    perl_at(&v).map(|_| ()).map_err(|e| match file {
        Some(f) => anyhow!("the perl pinned in {}: {e}", f.display()),
        None => anyhow!("CARAVAN_PERL={v}: {e}"),
    })
}

/// What chose a project's perl, for the error when it doesn't meet the cpanfile's
/// `requires 'perl'`
pub enum Chooser {
    /// a .perl-version
    Pin(PathBuf),
    /// $CARAVAN_PERL
    Env,
    /// --perl on the command line
    Option,
    /// `caravan perl pin`, before it writes the pin
    PinCommand,
}

impl Chooser {
    pub fn of_pin(file: Option<PathBuf>) -> Chooser {
        file.map_or(Chooser::Env, Chooser::Pin)
    }
}

/// The error for a perl (`version` like 5.040002; `path`, when it's installed) that
/// doesn't meet the cpanfile's `requires 'perl', want`
fn unmet(want: &str, chooser: &Chooser, version: &str, path: Option<&Path>) -> anyhow::Error {
    let hint = decimal_hint(want).unwrap_or_default();
    let v = crate::perl::dotted(version);
    let at = path.map(|p| format!(" ({})", p.display())).unwrap_or_default();
    let (who, fix) = match chooser {
        Chooser::Pin(f) => (format!("the perl pinned in {}, {v}{at},", f.display()), ": pin one that does with `caravan perl pin VERSION`"),
        Chooser::Env => (format!("the perl CARAVAN_PERL names, {v}{at},"), ": set CARAVAN_PERL to one that does"),
        Chooser::Option => (format!("the perl --perl names, {v}{at},"), ": pass --perl one that does"),
        Chooser::PinCommand => (format!("perl {v}{at}"), ", so it isn't pinned"),
    };
    anyhow!("cpanfile requires perl {want}{hint}, and {who} doesn't satisfy it{fix}")
}

/// The cpanfile perl selection reads: the project's (the one the command was given,
/// `--cpanfile FILE`), wherever in it caravan runs; ./cpanfile outside a project
fn selection_cpanfile(ctx: Option<&Ctx>) -> PathBuf {
    // exec and run stay in the invocation directory: ./cpanfile in a subdirectory isn't there
    match ctx.filter(|c| c.root.is_some()) {
        Some(c) => c.project().cpanfile,
        None => PathBuf::from("cpanfile"),
    }
}

/// A perl to evaluate a cpanfile with before the chosen perl is there: the one on PATH, unless
/// that's a plenv shim that fails (plenv lacks the pinned version), then the newest installed
fn evaluating_perl() -> Option<PathBuf> {
    let path = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p));
    match path {
        Some(p) if !crate::perl::is_plenv_shim(&p) => Some(p),
        p => installed().into_iter().next().map(|f| f.perl).or(p),
    }
}

/// The `requires 'perl'` of `file`, evaluated with `perl`; None when it has none or can't
/// be read (the install says why)
fn requires_perl_in(file: &Path, perl: &Path) -> Option<String> {
    crate::cpanfile::CpanFile::load(file, Some(perl)).ok()?.requires_perl()
}

/// A pinned (or --perl) perl must meet the cpanfile's `requires 'perl'`: `perl` is the perl
/// chosen (its version `version`, a `$]`), which evaluates the cpanfile, as the install does
pub fn check_chosen(ctx: Option<&Ctx>, perl: &Path, version: &str, chooser: &Chooser) -> Result<()> {
    let Some(want) = requires_perl_in(&selection_cpanfile(ctx), perl) else { return Ok(()) };
    if crate::engine::satisfy_version(version, &want) {
        return Ok(());
    }
    Err(unmet(&want, chooser, version, Some(perl)))
}

/// `check_chosen` before a download: a full version (5.40.2) that isn't installed and that
/// the cpanfile's `requires 'perl'` rules out fails here, not after downloading it
pub fn check_chosen_spec(ctx: Option<&Ctx>, spec: &str, chooser: &Chooser) -> Result<()> {
    let Some(v) = parse_version(spec).filter(|v| v.len() >= 3) else { return Ok(()) };
    if spec.contains('/') || find_pinned(spec).is_some() {
        return Ok(());
    }
    let Some(perl) = evaluating_perl() else { return Ok(()) };
    let Some(want) = requires_perl_in(&selection_cpanfile(ctx), &perl) else { return Ok(()) };
    let version = decimal(&v);
    if crate::engine::satisfy_version(&version, &want) {
        return Ok(());
    }
    Err(unmet(&want, chooser, &version, None))
}

/// For exec and run: the pinned perl must meet the cpanfile's `requires 'perl'`, as the
/// install checks it. `recorded`: the requirement env.json recorded when it's current for
/// the cpanfile (Some(None): it has none); None: the cpanfile is evaluated
pub fn check_pin_requirement(ctx: Option<&Ctx>, recorded: Option<Option<&str>>) -> Result<()> {
    let Some((v, file)) = pinned(ctx) else { return Ok(()) };
    let perl = match v.as_str() {
        "system" => match crate::perl::which("perl") {
            Some(p) => crate::perl::resolve_plenv_shim(&p).unwrap_or(p),
            None => return Ok(()),
        },
        p if p.contains('/') => PathBuf::from(p),
        _ => match find_pinned(&v) {
            Some(p) => p,
            None => return Ok(()),
        },
    };
    let Ok(found) = crate::perl::Perl::detect_cached(&perl) else { return Ok(()) };
    let want = match recorded {
        Some(w) => w.map(String::from),
        None => requires_perl_in(&selection_cpanfile(ctx), &perl),
    };
    match want {
        Some(want) if !crate::engine::satisfy_version(&found.version, &want) => Err(unmet(&want, &Chooser::of_pin(file), &found.version, Some(&perl))),
        _ => Ok(()),
    }
}

/// The bin directory of the pinned perl, for `exec`/`run` to put first in PATH (so
/// `perl` there is the pinned one, as with `uv run`). Installed perls only.
pub fn pinned_bin(ctx: Option<&Ctx>) -> Option<PathBuf> {
    pinned_bin_given(ctx, None)
}

/// `pinned_bin`, with the cpanfile's `requires 'perl'` (Some(None): it has none) as env.json
/// recorded it when env.json is current for the cpanfile, so exec and run don't evaluate the
/// cpanfile; None: evaluated as the install does
pub fn pinned_bin_given(ctx: Option<&Ctx>, recorded: Option<Option<&str>>) -> Option<PathBuf> {
    let perl = match pinned(ctx) {
        Some((v, _)) if v == "system" => return None,
        Some((v, _)) if v.contains('/') => PathBuf::from(&v),
        // a plenv perl by its own name runs through plenv's shim, which sets PLENV_VERSION; the
        // PATH perl a pin matches (path_perl_exact) is first on PATH already
        Some((v, _)) => find_installed(&v)?.perl,
        // no pin: the perl a cpanfile `requires 'perl'` selects, if it isn't the PATH one
        None => {
            let current = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p))?;
            let version = crate::perl::Perl::detect_cached(&current).ok()?.version;
            QUIET.store(true, Ordering::Relaxed);
            let p = match recorded {
                Some(Some(want)) => for_requirement(ctx, &current, &version, want),
                Some(None) => Ok(None),
                None => for_cpanfile(ctx, &current, &version),
            };
            QUIET.store(false, Ordering::Relaxed);
            p.ok().flatten()?
        }
    };
    perl.parent().map(Path::to_path_buf)
}

static QUIET: AtomicBool = AtomicBool::new(false);

/// Decimal form of a perl version for requirement checks: [5, 44, 0] -> "5.044000".
fn decimal(v: &[u64]) -> String {
    format!("{}.{:03}{:03}", v.first().unwrap_or(&5), v.get(1).unwrap_or(&0), v.get(2).unwrap_or(&0))
}

/// With no pin: if the project's cpanfile (the one the command was given, `--cpanfile FILE`;
/// ./cpanfile outside a project) has
/// `requires 'perl', R` and `current` (a perl version like "5.034001") doesn't satisfy R,
/// the highest installed perl that does, else (when allowed) the newest relocatable-perl
/// release that does, installed. Release candidates and development perls (5.37.x) aren't
/// picked. When no perl can satisfy R, an error naming R and the perls considered, before
/// anything is resolved or written. `perl` is the current perl, which evaluates the cpanfile
/// (its plenv shim resolved: a version-manager shim can be slow).
/// R compares as CPAN::Meta does, as a decimal number: 5.36 is 5.360, so write 5.036 or v5.36.0.
pub fn for_cpanfile(ctx: Option<&Ctx>, perl: &Path, current: &str) -> Result<Option<PathBuf>> {
    let Some(want) = requires_perl_in(&selection_cpanfile(ctx), perl) else { return Ok(None) };
    for_requirement(ctx, perl, current, &want)
}

/// For a `requires 'perl'` with a version like 5.36: what it means as a decimal number,
/// and how to write perl 5.36 (none for 5.036, v5.36.0 or 5.36.0)
pub(crate) fn decimal_hint(want: &str) -> Option<String> {
    let v = want.split(',').map(|r| r.trim().trim_start_matches(['>', '<', '=', '!']).trim()).find(|v| {
        v.strip_prefix("5.").is_some_and(|m| (1..=2).contains(&m.len()) && m.bytes().all(|b| b.is_ascii_digit()) && !m.starts_with('0'))
    })?;
    let minor = &v[2..];
    Some(format!(" ({v} is {v}{} as a decimal version; for perl 5.{minor} write 5.{minor:0>3} or v5.{minor}.0)", "0".repeat(3 - minor.len())))
}

/// How many installed perls the no-perl-satisfies error names, besides the current one
const CONSIDERED_SHOWN: usize = 3;

/// The perls the no-perl-satisfies error names: the current one, then the newest few
/// installed (the nearest to a `>=` requirement), and how many older ones it leaves out
fn considered(current: &str, candidates: &[Found]) -> String {
    let mut newest: Vec<&Found> = candidates.iter().collect();
    newest.sort_by(|a, b| prefer(b, a));
    let mut shown: Vec<String> = std::iter::once(current.to_string()).chain(newest.iter().take(CONSIDERED_SHOWN).map(|f| format!("{} ({})", f.name, f.source))).collect();
    if newest.len() > CONSIDERED_SHOWN {
        shown.push(format!("and {} older", newest.len() - CONSIDERED_SHOWN));
    }
    shown.join(", ")
}

/// `for_cpanfile` for a cpanfile whose `requires 'perl'` is `want`
fn for_requirement(ctx: Option<&Ctx>, perl: &Path, current: &str, want: &str) -> Result<Option<PathBuf>> {
    let ok = |v: &str| crate::engine::satisfy_version(v, want);
    if ok(current) {
        return Ok(None);
    }
    let candidates: Vec<Found> = installed().into_iter().filter(|f| !is_prerelease(&f.name) && !is_dev(&f.version)).collect();
    if let Some(f) = candidates.iter().filter(|f| ok(&decimal(&f.version))).max_by(|a, b| prefer(a, b)) {
        if !QUIET.load(Ordering::Relaxed) {
            eprintln!("cpanfile requires perl {want}: using {} ({})", f.name, f.perl.display());
        }
        return Ok(Some(f.perl.clone()));
    }
    if !AUTO_INSTALL.load(Ordering::Relaxed) || QUIET.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let considered = considered(&format!("{} ({})", crate::perl::dotted(current), perl.display()), &candidates);
    let hint = decimal_hint(want).unwrap_or_default();
    let none = format!("cpanfile requires perl {want}{hint}, and no installed perl satisfies it (considered: {considered})");
    if let Some(why) = downloads_off(ctx) {
        bail!("{none}; {why}, so none is downloaded");
    }
    if let Err(e) = platform_asset() {
        bail!("{none}, and {e:#}");
    }
    let rels = releases().map_err(|e| anyhow!("{none}, and the prebuilt perls couldn't be listed: {e:#}"))?;
    let Some(rel) = rels.iter().find(|r| ok(&decimal(&r.version))) else {
        let newest = rels.first().map_or_else(|| "none for this platform".to_string(), |r| format!("the newest is {}", r.tag));
        bail!("{none}, and neither does any prebuilt perl ({newest})");
    };
    eprintln!("cpanfile requires perl {want}: installing perl {}", rel.tag);
    install(&rel.tag, false).map(|f| Some(f.perl)).with_context(|| format!("installing perl {} for the cpanfile's requires 'perl', '{want}'", rel.tag))
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: Vec<u64>,
    pub url: String,
    pub sha256: Option<String>,
}

/// The relocatable-perl archive for this system, or why there's none. Checked before any
/// download.
fn platform_asset() -> Result<String> {
    let os = std::env::consts::OS;
    let libc = if os == "linux" { linux_libc() } else { Libc::Unknown };
    asset_for(os, std::env::consts::ARCH, libc)
}

fn asset_for(os: &str, arch: &str, libc: Libc) -> Result<String> {
    let os = match os {
        "macos" => "darwin",
        "linux" if libc == Libc::Musl => bail!(
            "caravan perl install isn't supported on musl Linux, such as Alpine: the prebuilt perls need glibc. Install perl with the system's package manager (apk add perl), and caravan uses the perl on PATH (or --perl PATH)"
        ),
        "linux" => "linux",
        "windows" => bail!("caravan perl install isn't supported on Windows yet: there are no prebuilt perls for it. Install Strawberry Perl, and caravan uses the perl on PATH (or --perl PATH)"),
        o => bail!("no prebuilt perls for {o}"),
    };
    let arch = match arch {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        a => bail!("no prebuilt perls for {a}"),
    };
    Ok(format!("perl-{os}-{arch}.tar.gz"))
}

/// The C library of a Linux system's programs. Caravan's own Linux binary is static, so
/// this is read from the system, not from how caravan was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Libc {
    Glibc,
    Musl,
    Unknown,
}

fn linux_libc() -> Libc {
    static LIBC: std::sync::OnceLock<Libc> = std::sync::OnceLock::new();
    *LIBC.get_or_init(|| libc_under(Path::new("/")))
}

/// The libc of the system at `root`: the dynamic loader its `/bin/sh` asks for (as uv
/// does), so that a glibc chroot on a musl host counts as glibc and Alpine with gcompat as
/// musl. If `/bin/sh` names none (a static shell), the loaders in `/lib` and `/lib64` decide:
/// musl when only musl's is there.
fn libc_under(root: &Path) -> Libc {
    for prog in ["bin/sh", "bin/ls", "usr/bin/env"] {
        if let Some(interp) = elf_interpreter(&root.join(prog)) {
            let name = interp.rsplit('/').next().unwrap_or(&interp);
            if name.starts_with("ld-musl-") {
                return Libc::Musl;
            }
            if name.starts_with("ld-linux") || name.starts_with("ld64.so") {
                return Libc::Glibc;
            }
        }
    }
    let has = |dir: &str, pred: &dyn Fn(&str) -> bool| {
        std::fs::read_dir(root.join(dir)).into_iter().flatten().flatten().any(|e| pred(&e.file_name().to_string_lossy()))
    };
    let musl = has("lib", &|n| n.starts_with("ld-musl-"));
    let glibc = has("lib", &|n| n.starts_with("ld-linux")) || has("lib64", &|n| n.starts_with("ld-linux"));
    match (musl, glibc) {
        (true, false) => Libc::Musl,
        (false, true) => Libc::Glibc,
        _ => Libc::Unknown,
    }
}

/// The PT_INTERP path of an ELF file (its dynamic loader), None when it isn't ELF or is static
fn elf_interpreter(path: &Path) -> Option<String> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = [0u8; 64];
    f.read_exact(&mut h).ok()?;
    if h[..4] != *b"\x7fELF" {
        return None;
    }
    let (is64, le) = (h[4] == 2, h[5] == 1);
    let u16_at = |b: &[u8], o: usize| -> u64 {
        let a = [b[o], b[o + 1]];
        u64::from(if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) })
    };
    let u32_at = |b: &[u8], o: usize| -> u64 {
        let a = [b[o], b[o + 1], b[o + 2], b[o + 3]];
        u64::from(if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) })
    };
    let u64_at = |b: &[u8], o: usize| -> u64 {
        let a: [u8; 8] = b[o..o + 8].try_into().unwrap_or_default();
        if le { u64::from_le_bytes(a) } else { u64::from_be_bytes(a) }
    };
    let (phoff, phentsize, phnum) = if is64 { (u64_at(&h, 32), u16_at(&h, 54), u16_at(&h, 56)) } else { (u32_at(&h, 28), u16_at(&h, 42), u16_at(&h, 44)) };
    let need = if is64 { 56 } else { 32 };
    if phentsize < need || phnum > 256 {
        return None;
    }
    let mut ph = vec![0u8; usize::try_from(phentsize * phnum).ok()?];
    f.seek(SeekFrom::Start(phoff)).ok()?;
    f.read_exact(&mut ph).ok()?;
    for e in ph.chunks_exact(usize::try_from(phentsize).ok()?) {
        const PT_INTERP: u64 = 3;
        if u32_at(e, 0) != PT_INTERP {
            continue;
        }
        let (off, size) = if is64 { (u64_at(e, 8), u64_at(e, 32)) } else { (u32_at(e, 4), u32_at(e, 16)) };
        if size == 0 || size > 4096 {
            return None;
        }
        let mut s = vec![0u8; usize::try_from(size).ok()?];
        f.seek(SeekFrom::Start(off)).ok()?;
        f.read_exact(&mut s).ok()?;
        return Some(String::from_utf8_lossy(&s).trim_end_matches('\0').to_string());
    }
    None
}

/// relocatable-perl releases with an asset for this platform, newest first. The API
/// answer is cached for an hour (unauthenticated GitHub API calls are rate limited).
pub fn releases() -> Result<Vec<Release>> {
    let asset = platform_asset()?;
    let cache = crate::cache_dir().join("perls-releases.json");
    let fresh = std::fs::metadata(&cache).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < 3600);
    let body = if fresh {
        std::fs::read_to_string(&cache)?
    } else {
        match crate::http::Http::new().get_string(RELEASES).and_then(|b| b.ok_or_else(|| anyhow!("no relocatable-perl releases found"))) {
            Ok(b) => {
                if let Some(d) = cache.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = crate::atomic::write_atomic(&cache, &b, false);
                b
            }
            // offline: the list from the last time, however old
            Err(e) => match std::fs::read_to_string(&cache) {
                Ok(b) => {
                    eprintln!("! couldn't list the prebuilt perls ({e:#}): using the list fetched {}", age(&cache));
                    b
                }
                Err(_) => return Err(e),
            },
        }
    };
    let json: serde_json::Value = serde_json::from_str(&body).context("parsing the relocatable-perl release list")?;
    let mut out = vec![];
    for r in json.as_array().into_iter().flatten() {
        if r["prerelease"].as_bool() == Some(true) || r["draft"].as_bool() == Some(true) {
            continue;
        }
        let Some(tag) = r["tag_name"].as_str() else { continue };
        let Some(version) = parse_version(tag) else { continue };
        let Some(a) = r["assets"].as_array().into_iter().flatten().find(|a| a["name"].as_str() == Some(&asset)) else { continue };
        let Some(url) = a["browser_download_url"].as_str() else { continue };
        let sha256 = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(String::from);
        out.push(Release { tag: tag.to_string(), version, url: url.to_string(), sha256 });
    }
    out.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(out)
}

/// How long ago `file` was written: "3 days ago"
fn age(file: &Path) -> String {
    let secs = std::fs::metadata(file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs());
    let (n, unit) = match secs {
        s if s < 7200 => (s / 60, "minute"),
        s if s < 2 * 86400 => (s / 3600, "hour"),
        s => (s / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Download, verify and unpack the newest release matching `spec` ("latest", "5.44", "5.42.2.0").
pub fn install(spec: &str, reinstall: bool) -> Result<Found> {
    install_with(spec, reinstall, true)
}

/// A perl version caravan installs: 5.12 or newer (crate::perl::MIN_PERL), with a note below the
/// supported 5.24
fn check_version(spec: &str, want: &[u64]) -> Result<()> {
    use crate::perl::{dotted, older_than, MIN_PERL, SUPPORTED_PERL};
    let short = |v: &str| dotted(v).trim_end_matches(".0").to_string();
    // 5.12 asks for any 5.12.x: the minor version decides
    let minor = decimal(&want[..2]);
    if older_than(&minor, MIN_PERL) {
        bail!("perl {spec} is too old for caravan: it needs perl {} or newer ({} or newer is supported)", short(MIN_PERL), short(SUPPORTED_PERL));
    }
    if older_than(&minor, SUPPORTED_PERL) {
        eprintln!("! perl {spec} isn't supported (caravan supports {} and newer), but is expected to work", short(SUPPORTED_PERL));
    }
    Ok(())
}

pub fn install_with(spec: &str, reinstall: bool, verify: bool) -> Result<Found> {
    let want = match spec {
        "latest" => None,
        _ => Some(parse_version(spec).ok_or_else(|| anyhow!("bad perl version {spec}"))?),
    };
    if let Some(w) = &want {
        check_version(spec, w)?;
    }
    // a perl caravan installed that matches needs no release list (and no network)
    if !reinstall
        && let Some(w) = &want
        && let Some(f) = installed().into_iter().filter(|f| f.source == "caravan" && matches(&f.version, w) && !is_prerelease(&f.name)).max_by(prefer)
    {
        let dir = f.perl.parent().and_then(Path::parent).unwrap_or(&f.perl);
        eprintln!("perl {} is already installed in {}", f.name, dir.display());
        return Ok(f);
    }
    let rels = releases()?;
    let rel = match &want {
        None => rels.first(),
        Some(w) => rels.iter().find(|r| matches(&r.version, w)),
    }
    .ok_or_else(|| {
        let nearest = want.as_deref().and_then(|w| nearest_release(&rels, w));
        NoRelease { spec: spec.to_string(), nearest: nearest.map(|r| r.version.clone()), nearest_tag: nearest.map(|r| r.tag.clone()) }
    })?;
    let dest = perls_dir().join(&rel.tag);
    let found = |dest: &Path| Found { name: rel.tag.clone(), version: rel.version.clone(), perl: dest.join("bin/perl"), source: "caravan" };
    if dest.join("bin/perl").is_file() && !reinstall {
        eprintln!("perl {} is already installed in {}", rel.tag, dest.display());
        return Ok(found(&dest));
    }
    // another caravan may be installing it too: one at a time, and the second uses the first's
    if !publish_locked(&dest, reinstall, |tmp| fetch_perl(rel, spec, verify, tmp))? {
        eprintln!("perl {} is already installed in {}", rel.tag, dest.display());
        return Ok(found(&dest));
    }
    eprintln!("Installed perl {} into {}", rel.tag, dest.display());
    Ok(found(&dest))
}

/// Put the perl `make` unpacks (into the temp directory it's given; it returns the tree) at
/// `dest`, holding `perls/.lock` from the check to the rename, so two caravans installing one
/// perl don't remove the tree under each other. False, without calling `make`, when a perl
/// is at `dest` by the time the lock is held (another caravan installed it), unless `reinstall`.
fn publish_locked(dest: &Path, reinstall: bool, make: impl FnOnce(&Path) -> Result<PathBuf>) -> Result<bool> {
    let dir = dest.parent().ok_or_else(|| anyhow!("{} has no parent", dest.display()))?;
    std::fs::create_dir_all(dir)?;
    let _lock = crate::atomic::FileLock::take(&dir.join(".lock")).with_context(|| format!("locking {}", dir.join(".lock").display()))?;
    if dest.join("bin/perl").is_file() && !reinstall {
        return Ok(false);
    }
    let tmp = dir.join(format!(".tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let made = make(&tmp);
    let unpacked = match made {
        Ok(u) => u,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    // the old tree is moved aside, not removed in place, so `dest` is never half gone
    let old = tmp.join("old");
    if dest.exists() {
        crate::platform::rename(dest, &old)?;
    }
    if let Err(e) = crate::platform::rename(&unpacked, dest) {
        let _ = crate::platform::rename(&old, dest);
        return Err(e).with_context(|| format!("moving the new perl to {}", dest.display()));
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(true)
}

/// Download `rel` into `tmp`, check its sha256 and unpack it; the unpacked perl's directory
fn fetch_perl(rel: &Release, spec: &str, verify: bool, tmp: &Path) -> Result<PathBuf> {
    eprintln!("Downloading perl {} ({})", rel.tag, rel.url);
    let tarball = tmp.join("perl.tar.gz");
    if !crate::http::Http::new().download(&rel.url, &tarball)? {
        bail!("couldn't download {}", rel.url);
    }
    let got = sha256_file(&tarball)?;
    // the published digest, else the one recorded the first time this download was seen
    let mut known = KnownHashes::load();
    let expected = rel.sha256.clone().map(|s| (s, "published")).or_else(|| known.get(&rel.url).map(|s| (s, "recorded on first use")));
    match expected {
        Some((sha, what)) if !got.eq_ignore_ascii_case(&sha) => {
            if verify || what == "published" {
                bail!(
                    "checksum mismatch for {}: expected sha256 {sha} ({what}), got {got}{}",
                    rel.url,
                    if what == "published" { String::new() } else { format!("; `caravan perl install --no-verify {spec}` accepts the new one") }
                );
            }
            eprintln!("! Checksum changed ({what} {sha}), accepting sha256 {got} (--no-verify)");
            known.set(&rel.url, &got);
        }
        Some(_) => {}
        None => {
            eprintln!("! {} has no published checksum: trusting it on first use (sha256 {got})", rel.tag);
            known.set(&rel.url, &got);
        }
    }
    let unpacked = tmp.join("perl");
    std::fs::create_dir_all(&unpacked)?;
    let f = std::fs::File::open(&tarball)?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
    ar.set_preserve_permissions(true);
    for entry in ar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        // perl-darwin-arm64/bin/perl -> bin/perl
        let rel_path: PathBuf = path.components().skip(1).collect();
        if rel_path.as_os_str().is_empty() {
            continue;
        }
        if rel_path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            bail!("unsafe path in the perl archive: {}", path.display());
        }
        entry.unpack(unpacked.join(&rel_path))?;
    }
    let perl = unpacked.join("bin/perl");
    let why = match std::process::Command::new(&perl).args(["-e", "print $]"]).output() {
        Ok(o) if o.status.success() => None,
        Ok(o) => Some(String::from_utf8_lossy(&o.stderr).lines().next().map_or_else(|| o.status.to_string(), str::to_string)),
        Err(e) => Some(e.to_string()),
    };
    if let Some(why) = why {
        let asset = rel.url.rsplit('/').next().unwrap_or(&rel.url);
        bail!("the unpacked perl doesn't run: {} ({why}); {asset} may not be built for this system", perl.display());
    }
    Ok(unpacked)
}

/// sha256s of downloads without a published digest, recorded the first time they're
/// installed (trust on first use): $CARAVAN_HOME/perls/known-sha256.json, { url: sha256 }.
struct KnownHashes {
    path: PathBuf,
    map: serde_json::Map<String, serde_json::Value>,
}

impl KnownHashes {
    fn load() -> KnownHashes {
        let path = perls_dir().join("known-sha256.json");
        let map = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        KnownHashes { path, map }
    }

    fn get(&self, url: &str) -> Option<String> {
        self.map.get(url).and_then(|v| v.as_str()).map(String::from)
    }

    fn set(&mut self, url: &str, sha: &str) {
        self.map.insert(url.to_string(), serde_json::Value::String(sha.to_string()));
        let _ = crate::atomic::write_atomic(&self.path, serde_json::to_string_pretty(&self.map).unwrap_or_default(), false);
    }
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// What `caravan perl list` says after a perl it lists that a command wouldn't simply pick: one
/// caravan refuses (older than MIN_PERL), or a release candidate, used only by its full name
fn list_note(name: &str, version: &[u64]) -> Option<String> {
    use crate::perl::{dotted, older_than, MIN_PERL};
    if older_than(&decimal(version), MIN_PERL) {
        return Some(format!("too old: caravan needs {} or newer", dotted(MIN_PERL).trim_end_matches(".0")));
    }
    is_prerelease(name).then(|| "release candidate: used only by its full name".to_string())
}

/// `caravan perl ...`
pub fn main(args: &[String]) -> Result<()> {
    let (cmd, rest) = args.split_first().map(|(c, r)| (c.as_str(), r)).unwrap_or(("list", &[]));
    // `caravan perl install --help` is a request for help: it never installs, pins or removes
    // (for a command there is: `caravan perl bogus --help` is an unknown command)
    let known = matches!(cmd, "list" | "ls" | "install" | "find" | "which" | "pin" | "uninstall" | "remove");
    if !known && !matches!(cmd, "help" | "-h" | "--help") {
        return Err(crate::UsageError::unrecognized_subcommand(cmd, &["list", "install", "find", "which", "pin", "uninstall", "remove", "help"], &crate::help::usage(&["perl"])).into());
    }
    if known && rest.iter().any(|a| a == "-h" || a == "--help") {
        let _ = crate::help::print_for(&["perl", cmd], rest);
        return Ok(());
    }
    let options: &[&str] = match cmd {
        "list" | "ls" => &["-a", "--available"],
        "install" => &["-f", "--reinstall", "--no-verify"],
        _ => &[],
    };
    if let Some(o) = rest.iter().find(|a| a.starts_with('-') && !options.contains(&a.as_str())) {
        return Err(crate::help::unexpected(o, &["perl", cmd]).into());
    }
    let arg = rest.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    match cmd {
        "list" | "ls" => {
            let pin = pinned(None);
            // the pinned perl: a version's, a path's, or the one on PATH for `system`
            let system = crate::perl::which("perl");
            let current = pin.as_ref().and_then(|(v, _)| match v.as_str() {
                "system" => system.clone(),
                v if v.contains('/') => Some(PathBuf::from(v)),
                v => find_pinned(v),
            });
            for f in installed() {
                let mark = if current.as_ref() == Some(&f.perl) { "*" } else { " " };
                let note = list_note(&f.name, &f.version).map(|n| format!("  ({n})")).unwrap_or_default();
                println!("{mark} {:<14} {:<9} {}{note}", f.name, f.source, f.perl.display());
            }
            if let Some(p) = system {
                // its version, as the others' names say theirs
                let version = crate::perl::Perl::detect_cached(&p).ok().map(|perl| crate::perl::dotted(&perl.version));
                let note = match version.as_deref().and_then(|v| Some((v, parse_version(v)?))) {
                    Some((v, parts)) => format!("  ({})", std::iter::once(v.to_string()).chain(list_note(v, &parts)).collect::<Vec<_>>().join(", ")),
                    None => String::new(),
                };
                let mark = if current.as_ref() == Some(&p) { "*" } else { " " };
                println!("{mark} {:<14} {:<9} {}{note}", "system", "PATH", p.display());
            }
            if let Some((v, file)) = pin {
                println!("pinned: {v}{}", file.map(|f| format!(" ({})", f.display())).unwrap_or_else(|| " ($CARAVAN_PERL)".into()));
            }
            if rest.iter().any(|a| a == "--available" || a == "-a") {
                println!("available:");
                for r in releases()? {
                    println!("  {}", r.tag);
                }
            }
            Ok(())
        }
        "install" => {
            let spec = match arg {
                Some(s) => s.to_string(),
                None => pinned(None).map(|(v, _)| v).unwrap_or_else(|| "latest".into()),
            };
            install_with(&spec, rest.iter().any(|a| a == "--reinstall" || a == "-f"), !rest.iter().any(|a| a == "--no-verify")).map(|_| ())
        }
        "find" | "which" => {
            let (spec, from) = match arg {
                Some(s) => (s.to_string(), None),
                None => pinned(None).map(|(v, file)| (v, Some(file))).ok_or_else(|| anyhow!("no perl pinned here (no .perl-version): pin one with `caravan perl pin VERSION`, or name one, as in `caravan perl find 5.44`"))?,
            };
            // never downloads, as `uv python find` doesn't
            let found = resolve_with(&spec, false, None).map_err(|e| match from {
                Some(Some(f)) => anyhow!("the perl pinned in {}: {e:#}", f.display()),
                Some(None) => anyhow!("CARAVAN_PERL={spec}: {e:#}"),
                None => e,
            })?;
            match found {
                Some(p) => println!("{}", p.display()),
                None => println!("{}", crate::perl::which("perl").ok_or_else(|| anyhow!("perl not found in PATH"))?.display()),
            }
            Ok(())
        }
        "pin" => {
            let spec = arg.ok_or_else(|| anyhow!("usage: caravan perl pin VERSION"))?;
            let mut latest = None;
            let mut path = None;
            if spec != "system" {
                let cpanfile = crate::find_project().map(|r| r.join("cpanfile")).filter(|f| f.is_file());
                // a version the cpanfile's `requires 'perl'` rules out isn't downloaded
                if let Some(cf) = &cpanfile
                    && let Some(v) = parse_version(spec).filter(|v| v.len() >= 3 && find_installed(spec).is_none())
                    && let Some(cur) = evaluating_perl()
                    && let Some(want) = requires_perl_in(cf, &cur)
                    && !crate::engine::satisfy_version(&decimal(&v), &want)
                {
                    return Err(unmet(&want, &Chooser::PinCommand, &decimal(&v), None));
                }
                let p = resolve(spec, None)?.ok_or_else(|| anyhow!("perl {spec} not found"))?;
                let perl = crate::perl::Perl::detect_cached(&p)?.check_minimum()?;
                if let Some(cf) = &cpanfile
                    && let Some(want) = requires_perl_in(cf, &p)
                    && !crate::engine::satisfy_version(&perl.version, &want)
                {
                    return Err(unmet(&want, &Chooser::PinCommand, &perl.version, Some(&p)));
                }
                // "latest" pins the version it installed, not a moving target
                latest = (spec == "latest").then(|| crate::perl::dotted(&perl.version));
                path = Some(p);
            }
            let spec = &latest.unwrap_or_else(|| pin_name(spec));
            // in a project, the pin goes at its root (where caravan looks for it)
            let file = crate::find_project().unwrap_or_default().join(".perl-version");
            std::fs::write(&file, format!("{spec}\n"))?;
            // as caravan init --perl says it: the perl's path, and the file from here
            let here = std::env::current_dir().ok().is_some_and(|d| file.parent() == Some(d.as_path()));
            let shown = if !file.is_absolute() || here { ".perl-version".to_string() } else { crate::event::tilde(&file.display().to_string()) };
            let path = path.map(|p| p.display().to_string()).filter(|p| p != spec).map(|p| format!(" ({p})")).unwrap_or_default();
            eprintln!("Pinned perl {spec}{path} in {shown}");
            // plenv reads .perl-version too, and only knows its own version names
            let plenv_has = installed().iter().any(|f| f.source == "plenv" && f.name == *spec);
            if spec != "system" && !plenv_has && crate::perl::which("plenv").is_some() {
                eprintln!("! plenv reads .perl-version too and has no perl {spec}, so plain `perl` fails here.");
                eprintln!("! Run your code with `caravan run` or `caravan exec`, or `plenv install {spec}`.");
            }
            Ok(())
        }
        "uninstall" | "remove" => {
            let spec = arg.ok_or_else(|| anyhow!("usage: caravan perl uninstall VERSION"))?;
            // among caravan's own: another manager's perl of the same version isn't in the way
            let f = find_among(installed().into_iter().filter(|f| f.source == "caravan").collect(), spec).ok_or_else(|| anyhow!("no caravan-managed perl {spec}"))?;
            let dir = f.perl.parent().and_then(Path::parent).ok_or_else(|| anyhow!("bad perl path"))?;
            std::fs::remove_dir_all(dir)?;
            eprintln!("Removed perl {} ({})", f.name, dir.display());
            let tools = crate::tool::using_perl(dir);
            if !tools.is_empty() {
                eprintln!("! These tools ran on it, and won't start until they're moved to another perl: {}", tools.join(", "));
                eprintln!("!   caravan tool upgrade --perl VERSION {}", tools.join(" "));
            }
            Ok(())
        }
        "help" | "-h" | "--help" => {
            let _ = crate::help::print(&["perl"], cmd != "-h");
            Ok(())
        }
        c => Err(crate::UsageError::unrecognized_subcommand(c, &["list", "install", "find", "which", "pin", "uninstall", "remove", "help"], &crate::help::usage(&["perl"])).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_hint_for_a_dotted_looking_version() {
        assert_eq!(decimal_hint("5.36").as_deref(), Some(" (5.36 is 5.360 as a decimal version; for perl 5.36 write 5.036 or v5.36.0)"));
        assert_eq!(decimal_hint(">= 5.36, < 5.38").as_deref(), Some(" (5.36 is 5.360 as a decimal version; for perl 5.36 write 5.036 or v5.36.0)"));
        assert_eq!(decimal_hint("5.8").as_deref(), Some(" (5.8 is 5.800 as a decimal version; for perl 5.8 write 5.008 or v5.8.0)"));
        for ok in ["5.036", "v5.36.0", "5.36.0", "== 5.034001", ">= 5.010"] {
            assert_eq!(decimal_hint(ok), None, "{ok}");
        }
    }

    #[test]
    fn nearest_release_for_a_missing_build() {
        let rel = |tag: &str| Release { tag: tag.into(), version: parse_version(tag).unwrap(), url: String::new(), sha256: None };
        let rels = [rel("5.44.0.0"), rel("5.42.2.0"), rel("5.42.1.0"), rel("5.41.9.0"), rel("5.38.4.0")];
        let near = |want: &str| nearest_release(&rels, &parse_version(want).unwrap()).map(|r| r.tag.clone());
        assert_eq!(near("5.42.3").as_deref(), Some("5.42.2.0"), "the newest of the same minor version");
        assert_eq!(near("5.40.1").as_deref(), Some("5.38.4.0"), "else the newest older one, not a dev perl");
        assert_eq!(near("5.36.0").as_deref(), Some("5.38.4.0"), "else the oldest newer one");
        assert_eq!(near("5.46.0").as_deref(), Some("5.44.0.0"));
    }

    #[test]
    fn unmet_names_what_chose_the_perl() {
        let p = Path::new("/p/bin/perl");
        let e = |c: &Chooser, path| unmet("5.042", c, "5.040002", path).to_string();
        assert_eq!(
            e(&Chooser::Pin(PathBuf::from("/x/.perl-version")), Some(p)),
            "cpanfile requires perl 5.042, and the perl pinned in /x/.perl-version, 5.40.2 (/p/bin/perl), doesn't satisfy it: pin one that does with `caravan perl pin VERSION`"
        );
        assert_eq!(e(&Chooser::Env, None), "cpanfile requires perl 5.042, and the perl CARAVAN_PERL names, 5.40.2, doesn't satisfy it: set CARAVAN_PERL to one that does");
        assert_eq!(e(&Chooser::Option, Some(p)), "cpanfile requires perl 5.042, and the perl --perl names, 5.40.2 (/p/bin/perl), doesn't satisfy it: pass --perl one that does");
        assert_eq!(e(&Chooser::PinCommand, None), "cpanfile requires perl 5.042, and perl 5.40.2 doesn't satisfy it, so it isn't pinned");
        assert!(unmet("5.42", &Chooser::Env, "5.040002", None).to_string().starts_with("cpanfile requires perl 5.42 (5.42 is 5.420 as a decimal version;"));
    }

    #[test]
    fn considered_names_the_newest_few() {
        let f = |v: &str, source: &'static str| Found { name: v.into(), version: parse_version(v).unwrap(), perl: PathBuf::from("/p"), source };
        let cur = "5.34.1 (/usr/bin/perl)";
        assert_eq!(considered(cur, &[]), cur);
        assert_eq!(considered(cur, &[f("5.30.0", "plenv"), f("5.36.0", "plenv")]), "5.34.1 (/usr/bin/perl), 5.36.0 (plenv), 5.30.0 (plenv)");
        let many = [f("5.8.9", "plenv"), f("5.40.0", "caravan"), f("5.10.1", "plenv"), f("5.38.2", "plenv"), f("5.36.0", "perlbrew"), f("5.40.0", "plenv")];
        assert_eq!(considered(cur, &many), "5.34.1 (/usr/bin/perl), 5.40.0 (caravan), 5.40.0 (plenv), 5.38.2 (plenv), and 3 older");
    }

    /// two installs of one perl at once: the second waits for the first and uses its tree,
    /// which is never removed while the first one's perl is in use
    #[test]
    fn concurrent_installs_dont_remove_each_others_perl() {
        let base = std::env::temp_dir().join(format!("caravan-perls-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dest = base.join("5.99.0.0");
        let made = std::sync::atomic::AtomicUsize::new(0);
        let make = |tmp: &Path| -> Result<PathBuf> {
            made.fetch_add(1, Ordering::SeqCst);
            let tree = tmp.join("perl");
            std::fs::create_dir_all(tree.join("bin"))?;
            std::fs::write(tree.join("bin/perl"), "perl")?;
            // a download and unpack take a while
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(tree)
        };
        let results: Vec<bool> = std::thread::scope(|s| {
            let a = s.spawn(|| publish_locked(&dest, false, make).unwrap());
            let b = s.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                publish_locked(&dest, false, make).unwrap()
            });
            vec![a.join().unwrap(), b.join().unwrap()]
        });
        assert_eq!(made.load(Ordering::SeqCst), 1, "the second install used the first's perl");
        assert_eq!(results.iter().filter(|r| **r).count(), 1);
        assert!(dest.join("bin/perl").is_file());
        // a reinstall replaces it; a failed one leaves it
        let inode = |p: &Path| crate::platform::file_id(p).unwrap().1;
        let before = inode(&dest.join("bin/perl"));
        assert!(publish_locked(&dest, true, make).unwrap());
        assert_ne!(inode(&dest.join("bin/perl")), before);
        assert!(publish_locked(&dest, true, |_| bail!("download failed")).is_err());
        assert!(dest.join("bin/perl").is_file());
        let leftovers: Vec<_> = std::fs::read_dir(&base).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with(".tmp")).collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A minimal 64-bit little-endian ELF file whose PT_INTERP is `interp` (no interp: static)
    fn elf64(interp: Option<&str>) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // 64-bit
        b[5] = 1; // little-endian
        b[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
        b[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
        b[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum
        let mut ph = vec![0u8; 56];
        let s = interp.map(|i| format!("{i}\0")).unwrap_or_default();
        ph[..4].copy_from_slice(&(if interp.is_some() { 3u32 } else { 1u32 }).to_le_bytes());
        ph[8..16].copy_from_slice(&120u64.to_le_bytes()); // p_offset
        ph[32..40].copy_from_slice(&(s.len() as u64).to_le_bytes()); // p_filesz
        b.extend(ph);
        b.extend(s.bytes());
        b
    }

    fn elf32_be(interp: &str) -> Vec<u8> {
        let mut b = vec![0u8; 52];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 1; // 32-bit
        b[5] = 2; // big-endian
        b[28..32].copy_from_slice(&52u32.to_be_bytes()); // e_phoff
        b[42..44].copy_from_slice(&32u16.to_be_bytes()); // e_phentsize
        b[44..46].copy_from_slice(&1u16.to_be_bytes()); // e_phnum
        let s = format!("{interp}\0");
        let mut ph = vec![0u8; 32];
        ph[..4].copy_from_slice(&3u32.to_be_bytes());
        ph[4..8].copy_from_slice(&84u32.to_be_bytes()); // p_offset
        ph[16..20].copy_from_slice(&(s.len() as u32).to_be_bytes()); // p_filesz
        b.extend(ph);
        b.extend(s.bytes());
        b
    }

    #[test]
    fn libc_detection() {
        let base = std::env::temp_dir().join(format!("caravan-perls-libc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = |name: &str, sh: Option<Vec<u8>>, libs: &[&str]| {
            let r = base.join(name);
            std::fs::create_dir_all(r.join("bin")).unwrap();
            if let Some(sh) = sh {
                std::fs::write(r.join("bin/sh"), sh).unwrap();
            }
            for l in libs {
                let p = r.join(l);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, "").unwrap();
            }
            r
        };
        // Alpine: busybox asks for musl's loader
        assert_eq!(libc_under(&root("alpine", Some(elf64(Some("/lib/ld-musl-x86_64.so.1"))), &["lib/ld-musl-x86_64.so.1"])), Libc::Musl);
        // Alpine with gcompat: a glibc loader name exists, but the system's programs are musl
        assert_eq!(
            libc_under(&root("gcompat", Some(elf64(Some("/lib/ld-musl-aarch64.so.1"))), &["lib/ld-musl-aarch64.so.1", "lib/ld-linux-aarch64.so.1"])),
            Libc::Musl
        );
        // Debian with the musl package installed: /bin/sh is glibc's
        assert_eq!(libc_under(&root("debian", Some(elf64(Some("/lib64/ld-linux-x86-64.so.2"))), &["lib/ld-musl-x86_64.so.1", "lib64/ld-linux-x86-64.so.2"])), Libc::Glibc);
        assert_eq!(libc_under(&root("arm", Some(elf64(Some("/lib/ld-linux-aarch64.so.1"))), &[])), Libc::Glibc);
        // a static /bin/sh: the loaders decide
        assert_eq!(libc_under(&root("static-musl", Some(elf64(None)), &["lib/ld-musl-x86_64.so.1"])), Libc::Musl);
        assert_eq!(libc_under(&root("static-both", Some(elf64(None)), &["lib/ld-musl-x86_64.so.1", "lib64/ld-linux-x86-64.so.2"])), Libc::Unknown);
        // 32-bit big-endian (e.g. mips), and a truncated file
        assert_eq!(elf_interpreter(&root("be32", Some(elf32_be("/lib/ld-musl-mips.so.1")), &[]).join("bin/sh")).as_deref(), Some("/lib/ld-musl-mips.so.1"));
        let mut cut = elf64(Some("/lib/ld-musl-x86_64.so.1"));
        cut.truncate(100);
        assert_eq!(elf_interpreter(&root("truncated", Some(cut), &[]).join("bin/sh")), None);
        // not ELF, or nothing there
        assert_eq!(libc_under(&root("script", Some(b"#!/bin/busybox\n".to_vec()), &[])), Libc::Unknown);
        assert_eq!(libc_under(&root("empty", None, &[])), Libc::Unknown);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn musl_refused() {
        let e = asset_for("linux", "x86_64", Libc::Musl).unwrap_err().to_string();
        assert!(e.contains("musl Linux, such as Alpine"), "{e}");
        assert!(e.contains("apk add perl") && e.contains("--perl PATH"), "{e}");
        assert_eq!(asset_for("linux", "x86_64", Libc::Glibc).unwrap(), "perl-linux-amd64.tar.gz");
        // unknown libc: try the glibc build, as before
        assert_eq!(asset_for("linux", "aarch64", Libc::Unknown).unwrap(), "perl-linux-arm64.tar.gz");
        assert_eq!(asset_for("macos", "aarch64", Libc::Unknown).unwrap(), "perl-darwin-arm64.tar.gz");
        assert!(asset_for("windows", "x86_64", Libc::Unknown).is_err());
    }

    #[test]
    fn install_minimum() {
        assert!(check_version("5.10", &[5, 10]).is_err());
        assert!(check_version("5.8.9", &[5, 8, 9]).is_err());
        assert!(check_version("5.12", &[5, 12]).is_ok());
        assert!(check_version("5.16.3", &[5, 16, 3]).is_ok());
        assert!(check_version("5.44", &[5, 44]).is_ok());
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("5.44.0.1"), Some(vec![5, 44, 0, 1]));
        assert_eq!(parse_version("perl-5.36.0"), Some(vec![5, 36, 0]));
        assert_eq!(parse_version("5.36.0-RC2"), Some(vec![5, 36, 0]));
        assert_eq!(parse_version("system"), None);
        assert_eq!(parse_version("blead"), None);
        assert!(matches(&[5, 44, 0, 1], &[5, 44]));
        assert!(!matches(&[5, 4, 1], &[5, 44]));
        assert!(!matches(&[5, 44], &[5, 44, 0]));
    }

    #[test]
    fn prereleases() {
        for name in ["5.36.0-RC2", "perl-5.38.0-rc1", "5.40.0-RC", "5.36.0-TRIAL", "blead"] {
            assert!(is_prerelease(name), "{name}");
        }
        for name in ["5.36.0", "perl-5.36.0", "5.44.0.1", "5.36.0-procs", "5.38.0-threads"] {
            assert!(!is_prerelease(name), "{name}");
        }
        assert!(is_dev(&[5, 37, 1]));
        assert!(!is_dev(&[5, 36, 0]));
    }
}
