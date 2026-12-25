//! Perl management, uv-style: prebuilt relocatable perls (skaji/relocatable-perl)
//! downloaded into $BEAD_HOME/perls/<release>, plus the perls plenv and perlbrew
//! already have. A version pin (`.perl-version`, plenv-compatible) or `--perl 5.44`
//! picks one directly: no shims.

use anyhow::{anyhow, bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const RELEASES: &str = "https://api.github.com/repos/skaji/relocatable-perl/releases?per_page=100";

/// Front ends that may download a pinned perl that isn't installed (bead install,
/// carmel, carton); the cpanm interface only uses perls that exist.
pub static AUTO_INSTALL: AtomicBool = AtomicBool::new(false);

pub fn perls_dir() -> PathBuf {
    crate::bead_home().join("perls")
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

/// Does `have` match the requested `want` (a prefix at component boundaries: 5.44 matches 5.44.0.1)?
fn matches(have: &[u64], want: &[u64]) -> bool {
    have.len() >= want.len() && have[..want.len()] == *want
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn plenv_root() -> PathBuf {
    std::env::var_os("PLENV_ROOT").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".plenv"))
}

/// Every perl we know about: managed ones, then plenv's and perlbrew's.
pub fn installed() -> Vec<Found> {
    let mut out = vec![];
    // bead's perls linked into plenv's versions (see link_plenv) are listed once, as bead's
    let ours = perls_dir().canonicalize().ok();
    let mut scan = |dir: PathBuf, source: &'static str| {
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let mut v: Vec<Found> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let perl = e.path().join("bin/perl");
                (!name.starts_with('.') && perl.is_file()).then_some(())?;
                if source != "bead"
                    && let Some(ours) = &ours
                    && e.path().canonicalize().is_ok_and(|p| p.starts_with(ours))
                {
                    return None;
                }
                Some(Found { version: parse_version(&name)?, name, perl, source })
            })
            .collect();
        v.sort_by(|a, b| b.version.cmp(&a.version));
        out.extend(v);
    };
    scan(perls_dir(), "bead");
    scan(plenv_root().join("versions"), "plenv");
    let perlbrew = std::env::var_os("PERLBREW_ROOT").map(PathBuf::from).unwrap_or_else(|| home().join("perl5/perlbrew"));
    scan(perlbrew.join("perls"), "perlbrew");
    out
}

/// The best installed perl for a version request ("5.44", "5.42.2", "perl-5.36.0"): an
/// exact name first, then the highest version matching the prefix, managed perls winning ties.
pub fn find_installed(spec: &str) -> Option<Found> {
    let all = installed();
    if let Some(f) = all.iter().find(|f| f.name == spec || f.name == format!("perl-{spec}")) {
        return Some(f.clone());
    }
    let want = parse_version(spec)?;
    all.into_iter().filter(|f| matches(&f.version, &want)).max_by(|a, b| a.version.cmp(&b.version).then((a.source == "bead").cmp(&(b.source == "bead"))))
}

/// What to write in .perl-version for a version request: the full version, as plenv names
/// its versions (`plenv local` writes 5.44.0; plenv can't find "5.44"). A plenv/perlbrew perl
/// keeps its own name (5.36.0-RC2; perlbrew's perl-5.36.0 as 5.36.0); a bead perl
/// (relocatable-perl 5.44.0.1, the last number its build) is pinned as the perl's version,
/// 5.44.0, which bead still resolves to it.
pub fn pin_name(spec: &str) -> String {
    if spec == "system" {
        return spec.to_string();
    }
    match find_installed(spec) {
        Some(f) if f.source == "bead" => plenv_name(&f.version),
        Some(f) => f.name.strip_prefix("perl-").unwrap_or(&f.name).to_string(),
        None => spec.to_string(),
    }
}

/// The pin in effect: $BEAD_PERL, else the nearest .perl-version (plenv's format: the
/// first word), else none. "system" means the perl in PATH.
/// bead's native commands: look for .perl-version from the project's root, not from cwd,
/// so a subdirectory can't pick another perl than the one the project was installed with
static PIN_BASE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_pin_base(root: &Path) {
    let _ = PIN_BASE.set(root.to_path_buf());
}

pub fn pinned() -> Option<(String, Option<PathBuf>)> {
    if let Ok(v) = std::env::var("BEAD_PERL")
        && !v.is_empty()
    {
        return Some((v, None));
    }
    let cwd = match PIN_BASE.get() {
        Some(b) => b.clone(),
        None => std::env::current_dir().ok()?,
    };
    cwd.ancestors().find_map(|d| {
        let f = d.join(".perl-version");
        let text = std::fs::read_to_string(&f).ok()?;
        Some((text.split_whitespace().next()?.to_string(), Some(f)))
    })
}

/// Turn a --perl value or a pin into a perl binary. A path is used as is; a version is
/// looked up among installed perls and, when allowed, downloaded.
pub fn resolve(spec: &str) -> Result<Option<PathBuf>> {
    if spec == "system" {
        return Ok(None);
    }
    if spec.contains('/') || parse_version(spec).is_none() && spec != "latest" {
        return Ok(Some(PathBuf::from(spec)));
    }
    if spec != "latest"
        && let Some(f) = find_installed(spec)
    {
        return Ok(Some(f.perl));
    }
    if !AUTO_INSTALL.load(Ordering::Relaxed) {
        bail!("perl {spec} isn't installed: run `bead perl install {spec}`");
    }
    if std::env::var_os("BEAD_NO_PERL_DOWNLOAD").is_some_and(|v| !v.is_empty() && v != "0") {
        bail!("perl {spec} isn't installed and BEAD_NO_PERL_DOWNLOAD is set: run `bead perl install {spec}`");
    }
    eprintln!("---> perl {spec} isn't installed; installing it");
    Ok(Some(install(spec, false)?.perl))
}

/// The bin directory of the pinned perl, for `exec`/`run` to put first in PATH (so
/// `perl` there is the pinned one, as with `uv run`). Installed perls only.
pub fn pinned_bin() -> Option<PathBuf> {
    let perl = match pinned() {
        Some((v, _)) if v == "system" => return None,
        Some((v, _)) if v.contains('/') => PathBuf::from(&v),
        Some((v, _)) => find_installed(&v)?.perl,
        // no pin: the perl a cpanfile `requires 'perl'` selects, if it isn't the PATH one
        None => {
            let current = crate::perl::which("perl").map(|p| crate::perl::resolve_plenv_shim(&p).unwrap_or(p))?;
            let version = crate::perl::Perl::detect_cached(&current).ok()?.version;
            QUIET.store(true, Ordering::Relaxed);
            let p = for_cpanfile(&current, &version);
            QUIET.store(false, Ordering::Relaxed);
            p?
        }
    };
    perl.parent().map(Path::to_path_buf)
}

static QUIET: AtomicBool = AtomicBool::new(false);

/// Decimal form of a perl version for requirement checks: [5, 44, 0] -> "5.044000".
fn decimal(v: &[u64]) -> String {
    format!("{}.{:03}{:03}", v.first().unwrap_or(&5), v.get(1).unwrap_or(&0), v.get(2).unwrap_or(&0))
}

/// With no pin: if the project's cpanfile (./cpanfile outside a project) has
/// `requires 'perl', R` and `current` (a perl version like "5.034001") doesn't satisfy R,
/// the highest installed perl that does, else (when
/// allowed) the newest relocatable-perl release that does, installed.
/// `perl` is the current perl, which evaluates the cpanfile (its plenv shim resolved: a
/// version-manager shim can be slow).
pub fn for_cpanfile(perl: &Path, current: &str) -> Option<PathBuf> {
    // the project's cpanfile, wherever in it bead runs (exec and run stay in the invocation
    // directory): ./cpanfile in a subdirectory isn't there, and picked the PATH perl
    let file = PIN_BASE.get().map_or_else(|| PathBuf::from("cpanfile"), |root| root.join("cpanfile"));
    let cf = crate::cpanfile::CpanFile::load(&file, Some(perl)).ok()?;
    let want = cf.prereqs.get("runtime", "requires")?.get("perl")?.clone();
    let ok = |v: &str| crate::engine::satisfy_version(v, &want);
    if ok(current) {
        return None;
    }
    if let Some(f) = installed().into_iter().filter(|f| ok(&decimal(&f.version))).max_by(|a, b| a.version.cmp(&b.version)) {
        if !QUIET.load(Ordering::Relaxed) {
            eprintln!("---> cpanfile requires perl {want}: using {} ({})", f.name, f.perl.display());
        }
        return Some(f.perl);
    }
    if !AUTO_INSTALL.load(Ordering::Relaxed) || QUIET.load(Ordering::Relaxed) {
        return None;
    }
    let Some(rel) = releases().ok().and_then(|rs| rs.into_iter().find(|r| ok(&decimal(&r.version)))) else {
        eprintln!("! cpanfile requires perl {want}, and no installed or prebuilt perl satisfies it; using perl {current}");
        return None;
    };
    eprintln!("---> cpanfile requires perl {want}: installing perl {}", rel.tag);
    install(&rel.tag, false).ok().map(|f| f.perl)
}

/// The name plenv would know a bead perl by, as .perl-version pins it: 5.44.0.1 -> 5.44.0.
fn plenv_name(version: &[u64]) -> String {
    version.iter().take(3).map(u64::to_string).collect::<Vec<_>>().join(".")
}

/// plenv's root, if plenv is in use here and bead may link its perls into it. A root
/// that doesn't exist is never created.
fn plenv_link_root() -> Option<PathBuf> {
    if std::env::var_os("BEAD_NO_PLENV_LINK").is_some_and(|v| !v.is_empty() && v != "0") {
        return None;
    }
    let root = plenv_root();
    let looks_like_plenv = root.join("versions").is_dir() || root.join("bin/plenv").is_file() || crate::perl::which("plenv").is_some();
    (root.is_dir() && looks_like_plenv).then_some(root)
}

/// Where a symlink in plenv's versions points, made absolute.
fn link_target(link: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_link(link).ok()?;
    Some(if raw.is_absolute() { raw } else { link.parent()?.join(raw) })
}

/// Is `path` (a link target, maybe gone) inside bead's perls directory?
fn in_perls_dir(path: &Path) -> bool {
    let dir = perls_dir();
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    abs(path).starts_with(abs(&dir)) || path.canonicalize().ok().zip(dir.canonicalize().ok()).is_some_and(|(p, d)| p.starts_with(d))
}

/// Make bead's perl `name` (a version as .perl-version pins it, 5.44.0) visible to plenv,
/// as plenv's download plugins do: $PLENV_ROOT/versions/5.44.0 becomes a symlink to the
/// newest bead build of it, so `plenv versions` lists it and plenv's `perl` shim runs it.
/// A version plenv has of its own is left alone, and so is a link to somewhere else.
fn link_plenv(name: &str) {
    let Some(want) = parse_version(name).filter(|v| v.len() == 3) else { return };
    let Some(f) = installed().into_iter().filter(|f| f.source == "bead" && matches(&f.version, &want)).max_by(|a, b| a.version.cmp(&b.version)) else { return };
    let Some(target) = f.perl.parent().and_then(Path::parent).map(|d| std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf())) else { return };
    let Some(root) = plenv_link_root() else { return };
    let versions = root.join("versions");
    let link = versions.join(name);
    match std::fs::symlink_metadata(&link) {
        Ok(m) if m.file_type().is_symlink() => {
            let to = link_target(&link);
            if to.as_ref().and_then(|t| t.canonicalize().ok()) == target.canonicalize().ok() {
                return;
            }
            if !to.as_deref().is_some_and(in_perls_dir) {
                eprintln!(
                    "! plenv's {name} is a link to {}, not to bead's perl {}: leaving it",
                    to.map(|t| t.display().to_string()).unwrap_or_default(),
                    f.name
                );
                return;
            }
            // a link to another (or a removed) bead build of this version: point it at this one
            if std::fs::remove_file(&link).is_err() {
                return;
            }
        }
        Ok(_) => return, // plenv's own perl
        Err(_) => {}
    }
    let made = std::fs::create_dir_all(&versions).and_then(|_| symlink_dir(&target, &link));
    match made {
        Ok(()) => {
            eprintln!("---> Linked perl {} into plenv as {name} ({})", f.name, link.display());
            plenv_rehash();
        }
        Err(e) => eprintln!("! Couldn't link perl {} into plenv ({}): {e}", f.name, link.display()),
    }
}

/// After removing bead's perl in `dir`: remove plenv's link to it, or point it at
/// another bead build of the same version.
fn unlink_plenv(name: &str, dir: &Path) {
    let link = plenv_root().join("versions").join(name);
    let ours = std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink())
        && link_target(&link).is_some_and(|t| {
            let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
            abs(&t) == abs(dir) || !t.exists() && in_perls_dir(&t)
        });
    if ours && std::fs::remove_file(&link).is_ok() {
        eprintln!("---> Removed plenv's link {}", link.display());
        link_plenv(name);
        plenv_rehash();
    }
}

fn plenv_rehash() {
    if let Some(plenv) = crate::perl::which("plenv") {
        let _ = std::process::Command::new(plenv)
            .arg("rehash")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink_dir(_target: &Path, _link: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "symlinks are unsupported here"))
}

#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub version: Vec<u64>,
    pub url: String,
    pub sha256: Option<String>,
}

fn platform_asset() -> Result<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        o => bail!("no prebuilt perls for {o}"),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        a => bail!("no prebuilt perls for {a}"),
    };
    Ok(format!("perl-{os}-{arch}.tar.gz"))
}

/// relocatable-perl releases with an asset for this platform, newest first. The API
/// answer is cached for an hour (unauthenticated GitHub API calls are rate limited).
pub fn releases() -> Result<Vec<Release>> {
    let cache = crate::cache_dir().join("perls-releases.json");
    let fresh = std::fs::metadata(&cache).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < 3600);
    let body = if fresh {
        std::fs::read_to_string(&cache)?
    } else {
        let b = crate::http::Http::new().get_string(RELEASES)?.ok_or_else(|| anyhow!("no relocatable-perl releases found"))?;
        if let Some(d) = cache.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(&cache, &b);
        b
    };
    let json: serde_json::Value = serde_json::from_str(&body).context("parsing the relocatable-perl release list")?;
    let asset = platform_asset()?;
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

/// Download, verify and unpack the newest release matching `spec` ("latest", "5.44", "5.42.2.0").
pub fn install(spec: &str, reinstall: bool) -> Result<Found> {
    install_with(spec, reinstall, true)
}

pub fn install_with(spec: &str, reinstall: bool, verify: bool) -> Result<Found> {
    let rels = releases()?;
    let rel = if spec == "latest" {
        rels.first()
    } else {
        let want = parse_version(spec).ok_or_else(|| anyhow!("bad perl version {spec}"))?;
        rels.iter().find(|r| matches(&r.version, &want))
    }
    .ok_or_else(|| anyhow!("no relocatable-perl release for {spec} on this platform"))?;
    let dest = perls_dir().join(&rel.tag);
    let found = |dest: &Path| Found { name: rel.tag.clone(), version: rel.version.clone(), perl: dest.join("bin/perl"), source: "bead" };
    if dest.join("bin/perl").is_file() && !reinstall {
        eprintln!("perl {} is already installed in {}", rel.tag, dest.display());
        link_plenv(&plenv_name(&rel.version));
        return Ok(found(&dest));
    }
    eprintln!("---> Downloading perl {} ({})", rel.tag, rel.url);
    let tmp = perls_dir().join(format!(".tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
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
                let _ = std::fs::remove_dir_all(&tmp);
                bail!(
                    "checksum mismatch for {}: expected sha256 {sha} ({what}), got {got}{}",
                    rel.url,
                    if what == "published" { String::new() } else { format!("; `bead perl install --no-verify {spec}` accepts the new one") }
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
    let ok = std::process::Command::new(&perl).args(["-e", "print $]"]).output().is_ok_and(|o| o.status.success());
    if !ok {
        let _ = std::fs::remove_dir_all(&tmp);
        bail!("the unpacked perl doesn't run: {}", perl.display());
    }
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    std::fs::rename(&unpacked, &dest)?;
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!("---> Installed perl {} into {}", rel.tag, dest.display());
    link_plenv(&plenv_name(&rel.version));
    Ok(found(&dest))
}

/// sha256s of downloads without a published digest, recorded the first time they're
/// installed (trust on first use): $BEAD_HOME/perls/known-sha256.json, { url: sha256 }.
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
        let tmp = self.path.with_extension(format!("tmp.{}", std::process::id()));
        if std::fs::write(&tmp, serde_json::to_string_pretty(&self.map).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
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

pub const HELP: &str = "Usage: bead perl <command>

  list                    List perls from bead, plenv, perlbrew and PATH
    -a, --available       Also list versions available for download
  install [VERSION]       Download a ready-to-use perl into ~/.bead/perls
    -f, --reinstall       Download and install it again
    --no-verify           Accept a change to a checksum recorded on first download
                          A published checksum must still match
  find [VERSION]          Print the path to the requested or pinned perl
  pin VERSION             Write .perl-version here or at the project root
  uninstall VERSION       Remove a perl installed by bead

  bead perl install 5.44
  bead perl pin 5.44
  bead perl find
  bead perl pin system    Use the perl on PATH

With no version, install and find use BEAD_PERL first, then the nearest
.perl-version. Without either, install downloads the latest release and find
fails. Both find and pin download a missing version if needed.
Downloads are available for macOS and Linux on x86_64 and arm64.

plenv also reads .perl-version. When plenv is installed, bead links each perl
it downloads (or pins) into plenv's versions, so plain perl through plenv's shim
runs it too. BEAD_NO_PLENV_LINK=1 turns that off; bead run and bead exec still
put the pinned perl first in PATH.

Project installs, bead cpm, bead carmel and bead carton use BEAD_PERL or
.perl-version and can download a missing perl. bead cpanm normally uses perl
on PATH. Its --perl option takes a path or an already installed version.

  bead cpanm --perl 5.44 -nL mylib Plack
";

/// After pinning `spec` (a version): link bead's perl into plenv, which reads
/// .perl-version too, and warn if plenv still has no such version.
pub fn after_pin(spec: &str) {
    link_plenv(spec);
    let plenv_has = plenv_root().join("versions").join(spec).join("bin/perl").is_file();
    if !plenv_has && crate::perl::which("plenv").is_some() {
        eprintln!("! plenv reads .perl-version as well and has no version named {spec}: its `perl` shim fails in this directory.");
        eprintln!("! `bead run` and `bead exec` put the pinned perl first in PATH.");
    }
}

/// `bead perl ...`
pub fn main(args: &[String]) -> Result<()> {
    let (cmd, rest) = args.split_first().map(|(c, r)| (c.as_str(), r)).unwrap_or(("list", &[]));
    let arg = rest.iter().find(|a| !a.starts_with('-')).map(String::as_str);
    match cmd {
        "list" | "ls" => {
            let pin = pinned();
            let current = pin.as_ref().and_then(|(v, _)| find_installed(v)).map(|f| f.perl);
            for f in installed() {
                let mark = if current.as_ref() == Some(&f.perl) { "*" } else { " " };
                println!("{mark} {:<14} {:<9} {}", f.name, f.source, f.perl.display());
            }
            if let Some(p) = crate::perl::which("perl") {
                println!("  {:<14} {:<9} {}", "system", "PATH", p.display());
            }
            if let Some((v, file)) = pin {
                println!("pinned: {v}{}", file.map(|f| format!(" ({})", f.display())).unwrap_or_else(|| " ($BEAD_PERL)".into()));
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
                None => pinned().map(|(v, _)| v).unwrap_or_else(|| "latest".into()),
            };
            install_with(&spec, rest.iter().any(|a| a == "--reinstall" || a == "-f"), !rest.iter().any(|a| a == "--no-verify")).map(|_| ())
        }
        "find" | "which" => {
            let spec = match arg {
                Some(s) => s.to_string(),
                None => pinned().map(|(v, _)| v).ok_or_else(|| anyhow!("no perl pinned here (no .perl-version)"))?,
            };
            match resolve(&spec)? {
                Some(p) => println!("{}", p.display()),
                None => println!("{}", crate::perl::which("perl").ok_or_else(|| anyhow!("perl not found in PATH"))?.display()),
            }
            Ok(())
        }
        "pin" => {
            let spec = arg.ok_or_else(|| anyhow!("usage: bead perl pin VERSION"))?;
            if spec != "system" && resolve(spec)?.is_none() {
                bail!("perl {spec} not found");
            }
            let spec = &pin_name(spec);
            // in a project, the pin goes at its root (where bead looks for it)
            let file = crate::find_project().unwrap_or_default().join(".perl-version");
            std::fs::write(&file, format!("{spec}\n"))?;
            println!("Pinned perl {spec} in {}", if file.is_absolute() { file.display().to_string() } else { ".perl-version".into() });
            if spec != "system" {
                after_pin(spec);
            }
            Ok(())
        }
        "uninstall" | "remove" => {
            let spec = arg.ok_or_else(|| anyhow!("usage: bead perl uninstall VERSION"))?;
            let f = find_installed(spec).filter(|f| f.source == "bead").ok_or_else(|| anyhow!("no bead-managed perl {spec}"))?;
            let dir = f.perl.parent().and_then(Path::parent).ok_or_else(|| anyhow!("bad perl path"))?;
            std::fs::remove_dir_all(dir)?;
            println!("Removed perl {} ({})", f.name, dir.display());
            unlink_plenv(&plenv_name(&f.version), dir);
            Ok(())
        }
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(())
        }
        c => bail!("unknown command: bead perl {c} (try bead perl help)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
