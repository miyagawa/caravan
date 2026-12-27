//! The artifact repository (Carmel/cpm style): each distribution is built once into
//! `<BEAD_HOME>/builds/<perl version>-<archname>/<Dist-Version>/` (the build directory,
//! with `blib/` and `blib/meta/{install.json,MYMETA.json}`). Projects resolve against the
//! artifacts and load modules straight from their blib directories, or roll them out into
//! a lib.

use crate::meta::Meta;
use crate::requirements::Requirements;
use crate::version::Version;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The phases a requirement is for, as bits (`Artifact::phased_requirements`)
pub mod phase {
    pub const CONFIGURE: u8 = 1;
    pub const BUILD: u8 = 2;
    pub const RUNTIME: u8 = 4;
    pub const TEST: u8 = 8;
    pub const DEVELOP: u8 = 16;

    pub fn bit(phase: &str) -> u8 {
        match phase {
            "configure" => CONFIGURE,
            "build" => BUILD,
            "runtime" => RUNTIME,
            "test" => TEST,
            "develop" => DEVELOP,
            _ => 0,
        }
    }
}

/// A built distribution in the artifact repository. `blib/meta/install.json` (cpanm's .meta format) is
/// read once, at load: the known-bad metadata is patched and `provides` cleaned there.
#[derive(Debug)]
pub struct Artifact {
    pub path: PathBuf,
    package: String,
    pathname: String,
    /// what was asked to be built (a URL, a path, a module), and a git build's repo and ref
    target: Option<String>,
    git: Option<String>,
    git_ref: Option<String>,
    /// the commit it was built from (PER-237); none in an older bead's build
    git_rev: Option<String>,
    /// made with a cpanfile's build options (configure_args, env): their key (PER-73)
    build_key: Option<String>,
    /// what a build that's no PAUSE release was made from (`engine::source_key`)
    source: Option<String>,
    /// a build from a directory: what was in it (`dir_fingerprint`)
    source_fingerprint: Option<String>,
    sha256: Option<String>,
    /// package -> version (None: undef), without stale `Foo.pm` keys or invalid names
    provides: BTreeMap<String, Option<String>>,
    configure_requires: Vec<(String, String)>,
    meta: OnceLock<Option<Meta>>,
    files: OnceLock<Manifest>,
}

/// The files of an artifact's blib, by blib subdirectory (lib, arch, script, bin, libdoc,
/// bindoc), relative to it: `blib/meta/bead-files.json`, written at import, so nothing
/// walks blib trees afterwards. Older artifacts get one on first use.
#[derive(Debug, Default, Clone)]
pub struct Manifest {
    pub dirs: BTreeMap<String, Vec<String>>,
}

const MANIFEST: &str = "blib/meta/bead-files.json";
const BLIB_DIRS: [&str; 6] = ["lib", "arch", "script", "bin", "libdoc", "bindoc"];

impl Manifest {
    fn scan(dir: &Path) -> Manifest {
        let mut m = Manifest::default();
        for d in BLIB_DIRS {
            let root = dir.join("blib").join(d);
            let mut files = vec![];
            walk_files(&root, &mut files);
            let rel: Vec<String> = files
                .iter()
                .filter(|f| f.file_name().is_none_or(|n| n != ".exists"))
                .filter_map(|f| f.strip_prefix(&root).ok().map(|r| r.to_string_lossy().into_owned()))
                .collect();
            if !rel.is_empty() {
                m.dirs.insert(d.to_string(), rel);
            }
        }
        m
    }

    fn to_json(&self) -> String {
        serde_json::json!({ "version": 1, "files": self.dirs }).to_string()
    }

    fn read(dir: &Path) -> Option<Manifest> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(MANIFEST)).ok()?).ok()?;
        let files = v["files"].as_object()?;
        let dirs = files.iter().map(|(k, v)| (k.clone(), v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())).collect();
        Some(Manifest { dirs })
    }

    /// Write it into `dir` (an artifact or an import in progress), atomically.
    pub fn write(&self, dir: &Path) -> Result<()> {
        let f = dir.join(MANIFEST);
        crate::atomic::write_atomic(&f, self.to_json(), false)?;
        Ok(())
    }

    /// The artifact at `dir` has files to install (lib, arch, script or bin)
    pub fn installs_files(dir: &Path) -> bool {
        let m = Manifest::read(dir).unwrap_or_else(|| Manifest::scan(dir));
        ["lib", "arch", "script", "bin"].iter().any(|d| !m.files(d).is_empty())
    }

    /// The artifact at `dir`'s manifest, or its blib scanned; None when it's gone
    pub fn load(dir: &Path) -> Option<Manifest> {
        Manifest::read(dir).or_else(|| dir.join("blib").is_dir().then(|| Manifest::scan(dir)))
    }

    pub fn files(&self, d: &str) -> &[String] {
        self.dirs.get(d).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

impl Artifact {
    pub fn load(dir: &Path) -> Result<Artifact> {
        let file = dir.join("blib/meta/install.json");
        let text = std::fs::read_to_string(&file).with_context(|| format!("Can't read build artifact from {}", dir.display()))?;
        let mut install: Value = serde_json::from_str(&text)?;
        let name = dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if std::env::var_os("PERL_CARMEL_NO_DEFAULT_PATCHES").is_none() {
            patch(&name, &mut install);
        }
        let mut provides = BTreeMap::new();
        for (k, v) in install["provides"].as_object().into_iter().flatten() {
            // a stale META can list files as packages ("Net::SNMP::Util::OID.pm",
            // Carmel #109); neither Carton's snapshot parser nor ours reads those
            let k = k.strip_suffix(".pm").unwrap_or(k);
            if crate::module_name::is_package(k) {
                provides.entry(k.to_string()).or_insert_with(|| v.get("version").and_then(value_str));
            }
        }
        let s = |k: &str| install[k].as_str().map(String::from);
        Ok(Artifact {
            path: dir.to_path_buf(),
            package: s("name").unwrap_or_default(),
            pathname: s("pathname").unwrap_or_default(),
            target: s("target"),
            git: s("git"),
            git_ref: s("git_ref"),
            git_rev: s("git_rev"),
            build_key: s("build_key"),
            source: s("source"),
            source_fingerprint: s("source_fingerprint"),
            sha256: s("sha256"),
            provides,
            configure_requires: install["configure_requires"].as_object().into_iter().flatten().map(|(m, v)| (m.clone(), v.as_str().unwrap_or("0").to_string())).collect(),
            meta: OnceLock::new(),
            files: OnceLock::new(),
        })
    }

    pub fn distname(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn package(&self) -> &str {
        &self.package
    }

    /// sha256 of the archive it was built from (artifacts from before bead recorded it: None)
    pub fn sha256(&self) -> Option<&str> {
        self.sha256.as_deref()
    }

    pub fn pathname(&self) -> &str {
        &self.pathname
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// Whether it was built from `url`, a cpanfile `url` as `engine::local_url` gives it (a
    /// URL, or a file's or directory's real path): by what it was made from, whoever asked
    /// for the build and however they named it; an older bead's build by its target
    pub fn built_from(&self, url: &str) -> bool {
        match self.source.as_deref().and_then(|s| s.split_once(':')) {
            Some(("url" | "file" | "dir", from)) => from == url,
            _ => self.target.as_deref() == Some(url),
        }
    }

    pub fn has_source(&self) -> bool {
        self.source.is_some()
    }

    /// The directory or archive file it was built from, when it's one of those
    fn source_path(&self) -> Option<&Path> {
        match self.source.as_deref().and_then(|s| s.split_once(':')) {
            Some(("file" | "dir", p)) => Some(Path::new(p)),
            Some(_) => None,
            None => self.target.as_deref().map(Path::new).filter(|t| t.is_absolute()),
        }
    }

    /// A build from a directory: whether the directory (its `target`) still holds what it
    /// was built from (`dir_fingerprint`). A build an older bead made recorded nothing, and
    /// counts as changed. A build from an archive file that's no PAUSE release: whether the
    /// file is still the archive it was built from, by its sha256 (hashed once per process).
    /// Any other build is as its source is: an archive behind a URL is compared when it's
    /// next downloaded (`import_replaces`).
    pub fn source_unchanged(&self) -> bool {
        if let (true, Some(want), Some(file)) = (self.pathname.is_empty(), &self.sha256, self.source_path().filter(|t| t.is_file())) {
            static SEEN: OnceLock<std::sync::Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
            let mut seen = SEEN.get_or_init(Default::default).lock().unwrap();
            let got = seen.entry(file.to_path_buf()).or_insert_with(|| crate::perls::sha256_file(file).ok());
            return got.as_ref().is_none_or(|g| g == want);
        }
        match (&self.source_fingerprint, self.source_path().filter(|t| t.is_dir())) {
            (Some(fp), Some(dir)) => &dir_fingerprint(dir) == fp,
            (Some(_), None) => false,
            (None, Some(_)) => false,
            (None, None) => true,
        }
    }

    /// the key of the cpanfile build options it was made with; None for a plain build
    pub fn build_key(&self) -> Option<&str> {
        self.build_key.as_deref()
    }

    /// a git build's repository and the ref it was asked for
    pub fn git(&self) -> Option<(&str, Option<&str>)> {
        self.git.as_deref().map(|g| (g, self.git_ref.as_deref()))
    }

    /// a git build's commit (PER-237)
    pub fn git_rev(&self) -> Option<&str> {
        self.git_rev.as_deref()
    }

    pub fn provides(&self) -> &BTreeMap<String, Option<String>> {
        &self.provides
    }

    pub fn provides_pkg(&self, pkg: &str) -> bool {
        self.provides.contains_key(pkg)
    }

    /// The version of `pkg` as a string (Carmel prints version->parse($v || 0)).
    pub fn version_str_for(&self, pkg: &str) -> String {
        match self.provides.get(pkg) {
            Some(Some(v)) if !v.is_empty() && v != "0" => v.clone(),
            _ => "0".into(),
        }
    }

    pub fn version_for(&self, pkg: &str) -> Version {
        Version::parse(&self.version_str_for(pkg)).unwrap_or_else(Version::zero)
    }

    pub fn version(&self) -> Version {
        self.version_for(self.package())
    }

    pub fn version_str(&self) -> String {
        self.version_str_for(self.package())
    }

    pub fn meta(&self) -> Option<&Meta> {
        self.meta
            .get_or_init(|| load_meta(&self.path))
            .as_ref()
    }

    /// configure + build + runtime requires, merged (Carmel's requirements / snapshot's).
    pub fn requirements(&self) -> Requirements {
        self.phased_requirements().0
    }

    /// `requirements`, and for each module the phases that require it (`phase::*` bits)
    pub fn phased_requirements(&self) -> (Requirements, BTreeMap<String, u8>) {
        let mut reqs = Requirements::default();
        let mut phases: BTreeMap<String, u8> = BTreeMap::new();
        let mut declared_configure = HashMap::new();
        if let Some(meta) = self.meta() {
            let prereqs = &meta.prereqs;
            for (phase, bit) in [("configure", phase::CONFIGURE), ("build", phase::BUILD), ("runtime", phase::RUNTIME)] {
                if let Some(m) = prereqs.get(phase, "requires") {
                    for (module, req) in m {
                        if module == "perl" {
                            reqs.add(module, &decimal_perl_version(req));
                        } else {
                            reqs.add(module, req);
                        }
                        *phases.entry(module.clone()).or_default() |= bit;
                        if phase == "configure" {
                            declared_configure.insert(module.clone(), ());
                        }
                    }
                }
            }
        }
        // install.json's configure_requires is what the build ran with, cpanm's toolchain
        // minimums included (EUMM 6.58, Module::Build 0.38, ExtUtils::Install 1.46). The
        // snapshot records what the dist asks for, as Carmel does: a declared module at its
        // declared version (above); an implicit one (Module::Build for a Build.PL that declares
        // nothing, EUMM for a statically installed Makefile.PL) at 0, so it's still pinned;
        // ExtUtils::Install, which only bead's own install step wants, not at all.
        for (module, _) in &self.configure_requires {
            if !declared_configure.contains_key(module) && module != "ExtUtils::Install" {
                reqs.add(module, "0");
                *phases.entry(module.clone()).or_default() |= phase::CONFIGURE;
            }
        }
        (reqs, phases)
    }

    pub fn blib(&self) -> PathBuf {
        self.path.join("blib")
    }

    /// The blib file list (from the manifest; scanned and saved if there's none yet).
    pub fn manifest(&self) -> &Manifest {
        self.files.get_or_init(|| {
            Manifest::read(&self.path).unwrap_or_else(|| {
                let m = Manifest::scan(&self.path);
                let _ = m.write(&self.path);
                m
            })
        })
    }

    fn nonempty(&self, dirs: &[&str]) -> Vec<PathBuf> {
        dirs.iter().filter(|d| !self.manifest().files(d).is_empty()).map(|d| self.blib().join(d)).collect()
    }

    pub fn nonempty_libs(&self) -> Vec<PathBuf> {
        self.nonempty(&["arch", "lib"])
    }

    pub fn nonempty_paths(&self) -> Vec<PathBuf> {
        self.nonempty(&["script", "bin"])
    }

    fn files_in(&self, dirs: &[&str], want: impl Fn(&str) -> bool) -> BTreeMap<String, PathBuf> {
        let mut found = BTreeMap::new();
        for d in dirs {
            for rel in self.manifest().files(d) {
                if want(rel) {
                    found.insert(rel.clone(), self.blib().join(d).join(rel));
                }
            }
        }
        found
    }

    /// "Foo/Bar.pm" => ".../blib/lib/Foo/Bar.pm" (as Carmel: lib wins over arch)
    pub fn module_files(&self) -> BTreeMap<String, PathBuf> {
        self.files_in(&["arch", "lib"], |f| f.ends_with(".pm"))
    }

    /// "cpanm" => ".../blib/script/cpanm"
    pub fn executables(&self) -> BTreeMap<String, PathBuf> {
        self.files_in(&["script", "bin"], |_| true)
    }
}

/// Carmel::DefaultPatches: fix up the metadata of known-broken distributions.
fn patch(distname: &str, install: &mut Value) {
    match distname {
        // declares `package Time::Piece` (with its own version) inside MySQL.pm
        "Time-Piece-MySQL-0.06" => {
            if let Some(p) = install["provides"].as_object_mut() {
                p.remove("Time::Piece");
            }
        }
        "Proc-PID-File-Fcntl-1.01" => {
            install["provides"]["Proc::PID::File::Fcntl"]["version"] = Value::String("1.01".into());
        }
        _ => {}
    }
}

fn value_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

pub fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk_files(&p, out),
            // a shared library's versioned names are symlinks (libtidy.58.dylib -> libtidy.5.8.0.dylib)
            Ok(t) if t.is_file() || t.is_symlink() => out.push(p),
            _ => {}
        }
    }
}

/// The pid in the name of an import's staging copy: `.<Dist-Version>.tmp.<pid>.<thread>.<n>`
/// (`atomic::temp_path`), or `.<Dist-Version>.tmp-<pid>` from older beads. None for any
/// other name.
fn staging_pid(name: &str) -> Option<u32> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let rest = name.strip_prefix('.')?;
    if let Some((dist, tail)) = rest.rsplit_once(".tmp-")
        && !dist.is_empty()
        && digits(tail)
    {
        return tail.parse().ok();
    }
    let mut it = rest.rsplitn(4, '.');
    let (n, thread, pid, head) = (it.next()?, it.next()?, it.next()?, it.next()?);
    let dist = head.strip_suffix(".tmp")?;
    (!dist.is_empty() && digits(n) && digits(thread) && digits(pid)).then(|| pid.parse().ok()).flatten()
}

/// Is a process with this pid running (or one we may not signal)?
fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the process exists
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// A staging copy left by an import that's gone: its name is import's (`staging_pid`), no
/// process has its pid, and it hasn't changed for an hour (a repository shared between
/// machines has other machines' pids in it).
fn stale_staging(dir: &Path) -> bool {
    stale_staging_at(dir, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
}

/// `stale_staging` at `now` (seconds since the epoch)
fn stale_staging_at(dir: &Path, now: i64) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(pid) = dir.file_name().and_then(|n| n.to_str()).and_then(staging_pid) else { return false };
    let old = std::fs::symlink_metadata(dir).is_ok_and(|m| now - m.ctime().max(m.mtime()) > 3600);
    old && !pid_alive(pid)
}

/// All artifacts in a artifact repository directory. Loading only lists the directories; an artifact's
/// install.json is read when it's asked for, and the package index is built the first
/// time a lookup by package needs it, so resolving a pinned snapshot reads only the
/// pinned artifacts however big the artifact repository is.
pub struct Repository {
    entries: Vec<Entry>,
    /// directory name (Dist-Version) -> entries
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<PathBuf, usize>,
    /// package -> entries providing it
    packages: OnceLock<HashMap<String, Vec<usize>>>,
    /// whose `disable` holds (par-rollout reads it one artifact at a time)
    settings: crate::settings::Settings,
}

struct Entry {
    path: PathBuf,
    artifact: OnceLock<Option<Artifact>>,
}

impl Repository {
    pub fn load(path: &Path, settings: &crate::settings::Settings) -> Repository {
        let mut repo = Repository { entries: vec![], by_name: HashMap::new(), by_path: HashMap::new(), packages: OnceLock::new(), settings: settings.clone() };
        // <builds>/<PAUSEID>/<Dist-Version>/blib. A dot-name is import's: a staging copy
        // (`.<Dist-Version>.tmp.*`, complete or not, left by an interrupted import) or a
        // build lock (`.<Dist-Version>.lock`), never an artifact. A staging copy whose
        // process is gone is removed as it's seen (see `stale_staging`).
        let list = |d: &Path| -> Vec<PathBuf> {
            let mut v: Vec<PathBuf> = vec![];
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                if !e.file_name().as_encoded_bytes().starts_with(b".") {
                    v.push(e.path());
                } else if stale_staging(&e.path()) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
            v.sort();
            v
        };
        for author in list(path) {
            // a pre-PAUSE-ID artifact repository had <Dist-Version>/blib right here: move it under its author
            if author.join("blib/meta/install.json").is_file() {
                if let Some(moved) = migrate_flat(path, &author) {
                    repo.add(moved);
                }
                continue;
            }
            for p in list(&author) {
                // blib/meta marks a done one
                if p.join("blib/meta").is_dir() {
                    repo.add(p);
                }
            }
        }
        repo
    }

    fn add(&mut self, path: PathBuf) {
        let idx = self.entries.len();
        if let Some(name) = path.file_name() {
            self.by_name.entry(name.to_string_lossy().into_owned()).or_default().push(idx);
        }
        self.by_path.insert(path.clone(), idx);
        self.entries.push(Entry { path, artifact: OnceLock::new() });
    }

    fn get(&self, i: usize) -> Option<&Artifact> {
        let e = &self.entries[i];
        e.artifact.get_or_init(|| Artifact::load(&e.path).ok()).as_ref()
    }

    /// Read the artifacts of these dists (by directory name) on several threads, so the
    /// resolver finds them parsed: a project's snapshot names them all up front (PER-66).
    pub fn preload(&self, distnames: &[&str]) {
        let ix: Vec<usize> = distnames.iter().filter_map(|n| self.by_name.get(*n)).flatten().copied().collect();
        if ix.len() < 16 {
            return;
        }
        let _ = par_each(&self.settings, &ix, |&i| {
            // and its MYMETA (the resolver reads the requirements) and file list (for @INC)
            if let Some(a) = self.get(i) {
                a.meta();
                a.manifest();
            }
            Ok(())
        });
    }

    /// The artifact in this directory.
    pub fn by_path(&self, path: &Path) -> Option<&Artifact> {
        self.by_path.get(path).and_then(|&i| self.get(i))
    }

    fn packages(&self) -> &HashMap<String, Vec<usize>> {
        self.packages.get_or_init(|| {
            crate::trace::mark(|| format!("indexing {} artifacts", self.entries.len()));
            // read the install.jsons on several threads first (each is parsed once, into
            // its entry), then index them in order, so each list stays in load order
            let ix: Vec<usize> = (0..self.entries.len()).collect();
            if ix.len() >= 16 {
                let _ = par_each(&self.settings, &ix, |&i| {
                    self.get(i);
                    Ok(())
                });
            }
            let mut m: HashMap<String, Vec<usize>> = HashMap::new();
            for i in ix {
                if let Some(a) = self.get(i) {
                    for pkg in a.provides().keys() {
                        m.entry(pkg.clone()).or_default().push(i);
                    }
                }
            }
            m
        })
    }

    /// Artifacts providing `pkg`, highest version of it first, then highest main version.
    pub fn list(&self, pkg: &str) -> Vec<&Artifact> {
        let mut v: Vec<&Artifact> = self.packages().get(pkg).map(|ix| ix.iter().filter_map(|&i| self.get(i)).collect()).unwrap_or_default();
        v.sort_by(|a, b| b.version_for(pkg).cmp(&a.version_for(pkg)).then_with(|| b.version().cmp(&a.version())));
        v
    }

    pub fn find(&self, pkg: &str, want: &str) -> Option<&Artifact> {
        self.find_all(pkg, want).into_iter().next()
    }

    pub fn find_all(&self, pkg: &str, want: &str) -> Vec<&Artifact> {
        let req = crate::requirements::Requirement::parse(want).unwrap_or_default();
        self.list(pkg).into_iter().filter(|a| req.accepts(&a.version_for(pkg))).collect()
    }

    /// The artifacts of `distname` (a Dist-Version, as a snapshot names it): its directory
    /// name under each owner (PAUSE id, `_`, or `ID@KEY` for a build with options), so only
    /// they are read, not the rest of the artifact repository (PER-66). An artifact's
    /// distname is its directory name, so no other artifact can have it (PER-162).
    pub fn by_distname(&self, distname: &str) -> impl Iterator<Item = &Artifact> {
        self.by_name.get(distname).into_iter().flatten().filter_map(|&i| self.get(i))
    }

    /// The artifact of `distname`, whatever it provides
    pub fn find_dist(&self, distname: &str) -> Option<&Artifact> {
        self.by_distname(distname).next()
    }

    /// The first artifact of `distname` providing `pkg` that `cb` accepts
    pub fn find_dist_where(&self, pkg: &str, distname: &str, cb: impl Fn(&Artifact) -> bool) -> Option<&Artifact> {
        self.by_distname(distname).find(|a| a.provides_pkg(pkg) && cb(a))
    }

    pub fn find_match(&self, pkg: &str, cb: impl Fn(&Artifact) -> bool) -> Option<&Artifact> {
        self.list(pkg).into_iter().find(|a| cb(a))
    }
}

/// Move an artifact from the old flat layout (<builds>/<Dist-Version>) to
/// <builds>/<PAUSEID>/<Dist-Version>, using its install.json pathname.
fn migrate_flat(store: &Path, dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("blib/meta/install.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let pathname = v["pathname"].as_str().unwrap_or("");
    let cpanid = pathname.split('/').nth(2).filter(|_| pathname.split('/').count() > 3).unwrap_or("");
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let dest = artifact_dir(store, cpanid, &name).ok()?;
    if dest.exists() {
        let _ = std::fs::remove_dir_all(dir);
        return Some(dest);
    }
    std::fs::create_dir_all(dest.parent()?).ok()?;
    std::fs::rename(dir, &dest).ok()?;
    Some(dest)
}

/// Where a distribution's artifact lives: <builds>/<PAUSEID>/<Dist-Version>.
/// An error when `cpanid` or `distvname` isn't one safe path component: they come from an
/// index or a dist's META, and must not name a directory outside the repository (PER-200).
pub fn artifact_dir(store: &Path, cpanid: &str, distvname: &str) -> Result<PathBuf> {
    let owner = if cpanid.is_empty() { "_" } else { cpanid };
    for c in [owner, distvname] {
        if !crate::dist::safe_component(c) {
            anyhow::bail!("{c:?} can't name a directory in the artifact repository {}", store.display());
        }
    }
    crate::dist::contained(store, &store.join(owner).join(distvname))
}

/// What a build leaves at the top of a directory it's built in, and what else isn't the
/// dist's own there (a project's local/ and .bead/)
const BUILD_LEFTOVERS: &[&str] = &["blib", "_build", "Makefile", "Makefile.old", "MYMETA.json", "MYMETA.yml", "pm_to_blib", "Build", "local", ".bead"];
/// Version control's directories, anywhere
const VCS_DIRS: &[&str] = &[".git", ".hg", ".svn"];

/// A copy of the directory a dist is built from, with none of an earlier build's
/// (`BUILD_LEFTOVERS`) and no version control directory at its top: a pure-Perl build
/// there doesn't pick up the compiled extension a build before it left in blib/arch
pub fn clean_source_copy(from: &Path, to: &Path) -> Result<()> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if BUILD_LEFTOVERS.contains(&name.as_str()) || VCS_DIRS.contains(&name.as_str()) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(e.file_name()));
        let t = e.file_type()?;
        if t.is_dir() {
            copy_tree(&src, &dst)?;
        } else if t.is_symlink() {
            let _ = std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst);
        } else {
            std::fs::copy(&src, &dst).with_context(|| format!("copying {}", src.display()))?;
        }
    }
    Ok(())
}

/// What's in a directory a dist is built from, to tell when it has changed: a hash of its
/// files' names, sizes and modification times. Read once per process (a build in the
/// directory adds files to it). Left out: what a build leaves there (blib, Makefile, MYMETA,
/// _build, objects and the C made from XS), version control's directories, and `local`.
/// Touching a file in the directory makes its build stale.
pub fn dir_fingerprint(dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    static SEEN: OnceLock<std::sync::Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(Default::default);
    if let Some(f) = seen.lock().unwrap().get(dir) {
        return f.clone();
    }
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        use std::os::unix::fs::MetadataExt;
        let entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
        let names: std::collections::HashSet<String> = entries.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if VCS_DIRS.contains(&name.as_str()) || (rel.is_empty() && BUILD_LEFTOVERS.contains(&name.as_str())) {
                continue;
            }
            let path = format!("{rel}{name}");
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                walk(&e.path(), &format!("{path}/"), out);
                continue;
            }
            // a build's own: objects, and the C xsubpp writes next to a .xs
            let stem = |ext: &str| name.strip_suffix(ext).filter(|s| !s.is_empty());
            if stem(".o").is_some() || stem(".bs").is_some() || stem(".c").is_some_and(|s| names.contains(&format!("{s}.xs"))) {
                continue;
            }
            out.push(format!("{path}\0{}\0{}.{}\n", m.len(), m.mtime(), m.mtime_nsec()));
        }
    }
    let mut files = vec![];
    walk(dir, "", &mut files);
    files.sort();
    let mut h = Sha256::new();
    for f in &files {
        h.update(f.as_bytes());
    }
    let f: String = h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect();
    seen.lock().unwrap().insert(dir.to_path_buf(), f.clone());
    f
}

/// Whether a build from an archive that's no PAUSE release replaces the artifact at `dest`:
/// when that was built from other bytes (another sha256), as the archive at a URL or a path
/// can change. The same archive's build stays, for whoever is using it.
pub fn import_replaces(dest: &Path, sha256: Option<&str>) -> bool {
    let Some(ours) = sha256 else { return false };
    let theirs = std::fs::read_to_string(dest.join("blib/meta/install.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["sha256"].as_str().map(String::from));
    theirs.is_some_and(|t| t != ours)
}

/// When an artifact was put in the repository: its file list's modification time, which
/// `import` writes last. A build made again at the same path has another.
pub fn artifact_stamp(dir: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(dir.join(MANIFEST)).or_else(|_| std::fs::metadata(dir.join("blib/meta/install.json"))) {
        Ok(m) => format!("{}.{:09}", m.mtime(), m.mtime_nsec()),
        Err(_) => "-".to_string(),
    }
}

/// An artifact a build may stand in for: imported whole (its manifest is written last
/// before the rename that publishes it) and with its install.json
fn complete(dir: &Path) -> bool {
    dir.join(MANIFEST).is_file() && dir.join("blib/meta/install.json").is_file()
}

/// Copy a build directory into the artifact repository. Returns the artifact, and whether
/// it's this build: when a complete artifact of the dist is already there (another process
/// built it at the same moment), the first copy wins and this one is dropped, unless
/// `replace` (a forced rebuild, `--reinstall`, or a build that wasn't asked to reuse
/// artifacts), which swaps it in atomically, by rename.
pub fn import(build_dir: &Path, store: &Path, cpanid: &str, distvname: &str, copy: bool, replace: bool) -> Result<(PathBuf, bool)> {
    let store = &artifact_dir(store, cpanid, distvname)?.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(store)?;
    let dest = store.join(distvname);
    if !replace && complete(&dest) {
        return Ok((dest, false));
    }
    let tmp = crate::atomic::temp_path(&dest);
    let _ = std::fs::remove_dir_all(&tmp);
    // the build dir is disposable: move it (same filesystem under BEAD_HOME) and leave a
    // symlink behind so the work dir still shows it; copy across filesystems
    if !copy && std::fs::rename(build_dir, &tmp).is_ok() {
        let _ = std::os::unix::fs::symlink(&dest, build_dir);
    } else {
        copy_tree(build_dir, &tmp)?;
    }
    Manifest::scan(&tmp).write(&tmp)?;
    // publish with one rename into a free name; a rebuild swaps atomically with the old one
    if std::fs::rename(&tmp, &dest).is_err() {
        if !replace && complete(&dest) {
            // published by another process since the check above
            let _ = std::fs::remove_dir_all(&tmp);
            return Ok((dest, false));
        }
        if swap(&tmp, &dest).is_ok() {
            // tmp now holds the old artifact
        } else {
            let old = crate::atomic::temp_path(&dest);
            std::fs::rename(&dest, &old)?;
            std::fs::rename(&tmp, &dest)?;
            let _ = std::fs::remove_dir_all(&old);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    Ok((dest, true))
}

/// A dist's build lock in the artifact repository: an flock(2) on
/// `<repo>/<cpanid>/.<distvname>.lock`, next to import's temp dirs, so two processes
/// sharing BEAD_HOME build a dist once. The holder removes the file as it lets go (a
/// crashed one lets go with its fd, and leaves the file for the next to remove); a lock
/// taken on a file that's no longer at the path is dropped and taken again.
pub struct BuildLock {
    _file: std::fs::File,
    path: PathBuf,
    /// the dist, for a waiter's status line
    pub name: String,
}

impl BuildLock {
    pub fn path(store: &Path, cpanid: &str, distvname: &str) -> Result<PathBuf> {
        Ok(artifact_dir(store, cpanid, distvname)?.with_file_name(format!(".{distvname}.lock")))
    }

    /// Take the lock at `path`; without `wait`, None when another process holds it
    pub fn take(path: &Path, name: &str, wait: bool) -> std::io::Result<Option<BuildLock>> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::MetadataExt;
        loop {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
            let op = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
            // SAFETY: flock on an fd this File owns
            if unsafe { libc::flock(file.as_raw_fd(), op) } != 0 {
                let e = std::io::Error::last_os_error();
                match e.kind() {
                    std::io::ErrorKind::WouldBlock => return Ok(None),
                    std::io::ErrorKind::Interrupted => continue,
                    _ => return Err(e),
                }
            }
            let same = match (file.metadata(), std::fs::metadata(path)) {
                (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
                _ => false,
            };
            if same {
                return Ok(Some(BuildLock { _file: file, path: path.to_path_buf(), name: name.to_string() }));
            }
        }
    }

    /// Let go of it: where to take it again, and the dist's name
    pub fn release(self) -> (PathBuf, String) {
        (self.path.clone(), self.name.clone())
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        // removed while it's still held, so whoever opens the path next makes a new one
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Exchange two paths atomically (macOS renamex_np RENAME_SWAP, Linux RENAME_EXCHANGE).
fn swap(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let ca = std::ffi::CString::new(a.as_os_str().as_bytes())?;
    let cb = std::ffi::CString::new(b.as_os_str().as_bytes())?;
    #[cfg(target_os = "macos")]
    // SAFETY: two valid NUL-terminated paths.
    let r = unsafe { libc::renamex_np(ca.as_ptr(), cb.as_ptr(), libc::RENAME_SWAP) };
    // the raw syscall, not libc's wrapper: musl has no renameat2, so the static musl build
    // wouldn't link
    #[cfg(target_os = "linux")]
    // SAFETY: two valid NUL-terminated paths, relative to the cwd.
    let r = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, ca.as_ptr(), libc::AT_FDCWD, cb.as_ptr(), libc::RENAME_EXCHANGE) } as i32;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let r = -1;
    if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// Copy a file, as a copy-on-write clone where the filesystem can (APFS; std::fs::copy
/// already uses copy_file_range, which reflinks on Linux filesystems that support it).
fn clone_file(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let cf = std::ffi::CString::new(from.as_os_str().as_bytes())?;
        let ct = std::ffi::CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: two valid NUL-terminated paths; `to` doesn't exist.
        if unsafe { libc::clonefile(cf.as_ptr(), ct.as_ptr(), 0) } == 0 {
            return Ok(());
        }
        // another dist rolling out in parallel just made it: say so, for the caller to
        // retry, instead of copying over a read-only file (EACCES)
        let e = std::io::Error::last_os_error();
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(e);
        }
    }
    std::fs::copy(from, to).map(|_| ())
}

/// One file (a symlink is copied with the file it names, next to it)
fn copy_tree_file(from: &Path, to: &Path) -> Result<()> {
    if from.is_symlink() {
        let link = std::fs::read_link(from)?;
        if let (Some(fd), Some(td)) = (from.parent(), to.parent()) {
            copy_tree_file(&fd.join(&link), &td.join(&link))?;
        }
        // a link two files share (libfoo.dylib -> libfoo.1.dylib) may be there already
        if to.symlink_metadata().is_err() {
            std::os::unix::fs::symlink(link, to)?;
        }
        return Ok(());
    }
    if !to.exists() {
        clone_file(from, to)?;
    }
    Ok(())
}

/// Recursive copy, keeping permissions and symlinks.
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let src = e.path();
        let dst = to.join(e.file_name());
        let t = e.file_type()?;
        if t.is_dir() {
            copy_tree(&src, &dst)?;
        } else if t.is_symlink() {
            let target = std::fs::read_link(&src)?;
            let _ = std::os::unix::fs::symlink(target, &dst);
        } else {
            std::fs::copy(&src, &dst).with_context(|| format!("copying {}", src.display()))?;
        }
    }
    Ok(())
}

/// Install one artifact's blib into an install base (local::lib layout) with ExtUtils::Install;
/// `packlist`: write the installed files there. Returns the installed files.
pub fn rollout(perl: &Path, artifact_dir: &Path, base: &Path, archname: &str, packlist: Option<PathBuf>, settings: &crate::settings::Settings) -> Result<Vec<PathBuf>> {
    let job = Rollout { dir: artifact_dir.to_path_buf(), packlist, meta: None, meta_only: false };
    rollout_all(perl, std::slice::from_ref(&job), &Layout::base(base, archname), settings).pop().unwrap_or_else(|| Ok(vec![]))
}

/// One artifact for rollout_all.
pub struct Rollout {
    pub dir: PathBuf,
    /// write a .packlist of the installed files here
    pub packlist: Option<PathBuf>,
    /// install blib/meta's install.json and MYMETA.json here (`<arch>/.meta/<dist>`), as cpm's
    /// _install_blib_meta does
    pub meta: Option<PathBuf>,
    /// install only `meta`: the dist's own `make install` put its files in place
    pub meta_only: bool,
}

/// Runs ExtUtils::Install::install from each artifact's directory, as Carmel's rollout does:
/// one JSON request on stdin, one JSON line per artifact on stdout (its output, which
/// ExtUtils::Install prints, goes to /dev/null).
const ROLLOUT_PL: &str = r#"
use strict;
use ExtUtils::Install ();
use File::Copy ();
use File::Path ();
use JSON::PP ();
my $req = JSON::PP::decode_json(do { local $/; <STDIN> });
my $json = JSON::PP->new->canonical;
open my $null, ">", "/dev/null" or die "/dev/null: $!";
$| = 1;
for my $job (@{ $req->{jobs} }) {
    my %from_to = %{ $req->{map} };
    $from_to{write} = $job->{packlist} if defined $job->{packlist};
    my (%result, $err);
    # Another process rebuilding the same dist swaps its artifact in and deletes this one
    # (store::import): then ExtUtils::Install, reading a cwd that's gone, installs nothing
    # and says nothing. When the artifact's path no longer names the directory read, do it
    # again from what's there now.
    ATTEMPT: for my $attempt (1 .. 5) {
        %result = ();
        undef $err;
        if (chdir $job->{dir}) {
            my @read = (stat ".")[0, 1];
            my $old = select $null;
            eval {
                ExtUtils::Install::install(\%from_to, 0, 0, 0, undef, 1, \%result) unless $job->{meta_only};
                if (defined $job->{meta}) {
                    # cpanm's two files, not the rest of blib/meta (bead's manifest of the build),
                    # copied as ExtUtils::Install would: the source's mtime, read-only
                    File::Path::mkpath($job->{meta});
                    for my $f (qw(install.json MYMETA.json)) {
                        my @st = stat "blib/meta/$f" or next;
                        my $to = "$job->{meta}/$f";
                        unlink $to;
                        File::Copy::copy("blib/meta/$f", $to) or die "copying blib/meta/$f: $!";
                        utime $st[8], $st[9], $to;
                        chmod 0444 | ($st[2] & 0111 ? 0111 : 0), $to;
                    }
                }
                1;
            } or $err = "$@" || "failed";
            select $old;
            my @now = (stat $job->{dir})[0, 1];
            chdir "/";
            if (!@now || "@now" ne "@read") {
                $err = "$job->{dir} was replaced while it was installed";
                select undef, undef, undef, 0.05;
                next ATTEMPT;
            }
        } else {
            $err = "chdir $job->{dir}: $!";
            # between the two renames of a replace that couldn't swap
            if ($attempt < 5) { select undef, undef, undef, 0.05; next ATTEMPT }
        }
        last ATTEMPT;
    }
    print $json->encode({ dir => $job->{dir}, files => [ sort keys %{ $result{install} || {} } ], error => $err }), "\n";
}
"#;

/// Install artifacts' blib directories into `layout` with the perl's own ExtUtils::Install
/// (PER-98): the dist's INSTALL.SKIP, blib/lib going to the arch dir when blib/arch has files,
/// modes and mtimes are all ExtUtils::Install's. Then links into the artifact repository in XS modules are
/// rewritten (relink_macho / relink_elf). Returns each artifact's installed files, in order.
///
/// A few perls share the work; artifacts that ship the same file go to the same one, in
/// reverse order, so the first of them in `jobs` wins, as the first on @INC does (Carton
/// #293). Each such file is warned about (`warn_clashes`).
pub fn rollout_all(perl: &Path, jobs: &[Rollout], layout: &Layout, settings: &crate::settings::Settings) -> Vec<Result<Vec<PathBuf>>> {
    let manifests: Vec<Manifest> = jobs.iter().map(|j| Manifest::read(&j.dir).unwrap_or_else(|| Manifest::scan(&j.dir))).collect();
    let n = if settings.disabled("par-rollout") { 1 } else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(4) };
    let chunks = rollout_chunks(&manifests, n);
    if jobs.len() > 1 {
        let dirs: Vec<&Path> = jobs.iter().map(|j| j.dir.as_path()).collect();
        warn_clashes(&dirs, &manifests, false);
    }
    let mut map = serde_json::Map::new();
    for (d, to) in [("lib", Some(&layout.lib)), ("arch", Some(&layout.arch)), ("script", Some(&layout.script)), ("bin", Some(&layout.bin)), ("libdoc", layout.man3.as_ref()), ("bindoc", layout.man1.as_ref())] {
        if let Some(to) = to {
            map.insert(format!("blib/{d}"), to.display().to_string().into());
        }
    }
    let run = |idx: &[usize]| -> Vec<(usize, Result<Vec<PathBuf>>)> {
        let req = serde_json::json!({
            "map": map,
            "jobs": idx.iter().map(|&i| serde_json::json!({"dir": jobs[i].dir.display().to_string(), "packlist": jobs[i].packlist.as_ref().map(|p| p.display().to_string()), "meta": jobs[i].meta.as_ref().map(|p| p.display().to_string()), "meta_only": jobs[i].meta_only})).collect::<Vec<_>>(),
        });
        let out = (|| -> Result<std::process::Output> {
            use std::io::Write;
            let mut child = std::process::Command::new(perl)
                .arg("-e")
                .arg(ROLLOUT_PL)
                .env_remove("PERL5LIB")
                .env_remove("DESTDIR")
                .env_remove("PERL_INSTALL_ROOT")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .with_context(|| format!("running {}", perl.display()))?;
            child.stdin.take().unwrap().write_all(req.to_string().as_bytes())?;
            Ok(child.wait_with_output()?)
        })();
        let out = match out {
            Ok(o) => o,
            Err(e) => return idx.iter().map(|&i| (i, Err(anyhow!("{e:#}")))).collect(),
        };
        let mut lines = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect::<Vec<_>>().into_iter();
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        idx.iter()
            .map(|&i| {
                let r = match lines.next().and_then(|l| serde_json::from_str::<Value>(&l).ok()) {
                    Some(v) if v["error"].is_string() => Err(anyhow!("{}", v["error"].as_str().unwrap_or_default().trim())),
                    Some(v) => Ok(v["files"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(PathBuf::from)).collect()),
                    None => Err(anyhow!("ExtUtils::Install didn't finish: {}", if stderr.is_empty() { "no output" } else { &stderr })),
                };
                (i, r)
            })
            .collect()
    };
    let mut results: Vec<Option<Result<Vec<PathBuf>>>> = (0..jobs.len()).map(|_| None).collect();
    if chunks.len() <= 1 {
        for (i, r) in chunks.first().map(|c| run(c)).unwrap_or_default() {
            results[i] = Some(r);
        }
    } else {
        std::thread::scope(|s| {
            let hs: Vec<_> = chunks.iter().map(|c| s.spawn(|| run(c))).collect();
            for h in hs {
                for (i, r) in h.join().unwrap_or_default() {
                    results[i] = Some(r);
                }
            }
        });
    }
    let results: Vec<Result<Vec<PathBuf>>> = results
        .into_iter()
        .zip(jobs.iter().zip(&manifests))
        .map(|(r, (job, manifest))| match r.unwrap_or_else(|| Err(anyhow!("not installed"))) {
            // an install that silently did nothing (a cwd gone, PER-187) mustn't pass
            Ok(files) if !job.meta_only => match missing_files(&job.dir, manifest, layout).as_slice() {
                [] => Ok(files),
                [first, rest @ ..] => Err(anyhow!(
                    "ExtUtils::Install didn't put its files in place: {} isn't installed{}",
                    first.display(),
                    if rest.is_empty() { String::new() } else { format!(" (nor {} more)", rest.len()) }
                )),
            },
            r => r,
        })
        .collect();
    for ((job, manifest), r) in jobs.iter().zip(&manifests).zip(&results) {
        if let Ok(files) = r {
            relink(&job.dir, manifest, layout, files);
        }
    }
    results
}

/// The files of an artifact's blib (by its manifest, as blib/...) that aren't where ExtUtils::Install
/// puts them in `layout`: blib/lib's in the lib or, when blib/arch has files, the arch dir;
/// man pages aren't checked (a layout may have none), nor a dist with an INSTALL.SKIP
fn missing_files(dir: &Path, manifest: &Manifest, layout: &Layout) -> Vec<PathBuf> {
    if dir.join("INSTALL.SKIP").exists() {
        return vec![];
    }
    let mut missing = vec![];
    for (d, roots) in [("lib", vec![&layout.lib, &layout.arch]), ("arch", vec![&layout.arch]), ("script", vec![&layout.script]), ("bin", vec![&layout.bin])] {
        for f in manifest.files(d) {
            if !roots.iter().any(|r| r.join(f).symlink_metadata().is_ok()) {
                missing.push(Path::new("blib").join(d).join(f));
            }
        }
    }
    missing
}

/// After an artifact's files went into `layout` (by rollout, or the dist's own `make
/// install`): libtool archives and the install names / RUNPATHs of XS modules that name the
/// artifact repository name the lib instead (PER-97).
pub fn relink_installed(dir: &Path, layout: &Layout, files: &[PathBuf]) {
    let manifest = Manifest::read(dir).unwrap_or_else(|| Manifest::scan(dir));
    relink(dir, &manifest, layout, files);
}

fn relink(dir: &Path, manifest: &Manifest, layout: &Layout, files: &[PathBuf]) {
    if !cfg!(any(target_os = "macos", target_os = "linux")) {
        return;
    }
    let Some(store) = dir.parent().and_then(Path::parent).and_then(Path::parent) else { return };
    let to_dir = blib_targets(manifest, layout);
    // libtool archives: artifact paths in them become the lib's, as cpanm's are (PER-97)
    for f in files.iter().filter(|f| f.extension().is_some_and(|e| e == "la")) {
        rewrite_la(f, &|p: &str| {
            let rest = Path::new(p).strip_prefix(store).ok()?;
            let parts: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            let i = parts.iter().position(|c| c == "blib")?;
            let target = to_dir(parts.get(i + 1)?)?.join(parts[i + 2..].iter().collect::<PathBuf>());
            let target = std::path::absolute(&target).ok()?;
            target.exists().then(|| target.display().to_string())
        });
    }
    // where a rolled-out file is in the artifact
    let src_of = |f: &Path| -> Option<PathBuf> {
        ["arch", "lib", "script", "bin"].into_iter().find_map(|d| {
            let to = to_dir(d)?;
            let s = dir.join("blib").join(d).join(f.strip_prefix(&to).ok()?);
            s.exists().then_some(s)
        })
    };
    for f in files.iter().filter(|f| may_be_macho(f)) {
        if cfg!(target_os = "macos") {
            relink_macho(f, store, &to_dir);
        } else {
            relink_elf(f, src_of(f).as_deref(), store, &to_dir);
        }
    }
}

/// Where each blib directory of an artifact goes in `layout`, as ExtUtils::Install decides:
/// when blib/arch has anything, blib/lib goes to the arch dir too.
fn blib_targets<'a>(manifest: &Manifest, layout: &'a Layout) -> impl Fn(&str) -> Option<PathBuf> + 'a {
    let lib_to_arch = manifest.files("arch").iter().any(|rel| Path::new(rel).file_name().is_some_and(|n| n != ".exists"));
    move |d: &str| match d {
        "lib" if lib_to_arch => Some(layout.arch.clone()),
        "lib" => Some(layout.lib.clone()),
        "arch" => Some(layout.arch.clone()),
        "script" => Some(layout.script.clone()),
        "bin" => Some(layout.bin.clone()),
        "libdoc" => layout.man3.clone(),
        _ => layout.man1.clone(),
    }
}

/// Split artifacts into at most `n` lists for parallel rollout. Artifacts that share a file
/// (same path under lib/arch, bin/script or a man dir) stay in one list, in reverse order,
/// so the first one's copy is the one left in place; the lists are balanced by file count.
fn rollout_chunks(manifests: &[Manifest], n: usize) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..manifests.len()).collect();
    fn find(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut owner: std::collections::HashMap<String, usize> = Default::default();
    for (i, m) in manifests.iter().enumerate() {
        for (d, files) in &m.dirs {
            let group = match d.as_str() {
                "lib" | "arch" => "lib",
                "script" | "bin" => "bin",
                other => other,
            };
            for rel in files {
                match owner.entry(format!("{group}/{rel}")) {
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(i);
                    }
                    std::collections::hash_map::Entry::Occupied(e) => {
                        let (a, b) = (find(&mut parent, *e.get()), find(&mut parent, i));
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..manifests.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let size = |g: &[usize]| g.iter().map(|&i| manifests[i].dirs.values().map(Vec::len).sum::<usize>()).sum::<usize>() + 1;
    let mut gs: Vec<Vec<usize>> = groups.into_values().collect();
    gs.sort_by_key(|g| std::cmp::Reverse(size(g)));
    let mut chunks: Vec<(usize, Vec<usize>)> = (0..n.max(1)).map(|_| (0, vec![])).collect();
    for g in gs {
        let c = chunks.iter_mut().min_by_key(|(load, _)| *load).unwrap();
        c.0 += size(&g);
        c.1.extend(g);
    }
    chunks
        .into_iter()
        .filter(|(_, c)| !c.is_empty())
        .map(|(_, mut c)| {
            c.sort_by(|a, b| b.cmp(a));
            c
        })
        .collect()
}

/// Where an artifact's files install, as (place, path under it): blib/lib goes to the arch
/// dir when blib/arch has files, script and bin both to bin/. Man pages aren't counted:
/// they follow the modules.
fn install_keys(m: &Manifest) -> impl Iterator<Item = (&'static str, &str)> {
    let lib_to_arch = m.files("arch").iter().any(|rel| Path::new(rel).file_name().is_some_and(|n| n != ".exists"));
    m.dirs.iter().flat_map(move |(d, files)| {
        let to = match d.as_str() {
            "lib" if lib_to_arch => Some("arch"),
            "lib" => Some("lib"),
            "arch" => Some("arch"),
            "script" | "bin" => Some("bin"),
            _ => None,
        };
        to.into_iter().flat_map(move |to| files.iter().map(move |rel| (to, rel.as_str())))
    })
}

/// How a clash names the file: as under lib/perl5 (or the arch dir), or bin/...
fn clash_file(to: &str, rel: &str) -> String {
    if to == "bin" { format!("bin/{rel}") } else { rel.to_string() }
}

/// The files that more than one of `manifests` installs to the same place: each file with
/// the artifacts that write it, in their order. Not an artifact with an INSTALL.SKIP
/// (`skip`), whose blib isn't what it installs.
pub fn file_clashes(manifests: &[Manifest], skip: impl Fn(usize) -> bool) -> Vec<(String, Vec<usize>)> {
    let mut first: HashMap<(&str, &str), usize> = HashMap::new();
    let mut clashes: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for (i, m) in manifests.iter().enumerate() {
        if skip(i) {
            continue;
        }
        for key in install_keys(m) {
            match first.entry(key) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(i);
                }
                std::collections::hash_map::Entry::Occupied(e) if *e.get() != i => {
                    let w = clashes.entry(key).or_insert_with(|| vec![*e.get()]);
                    if w.last() != Some(&i) {
                        w.push(i);
                    }
                }
                std::collections::hash_map::Entry::Occupied(_) => {}
            }
        }
    }
    clashes.into_iter().map(|((to, rel), w)| (clash_file(to, rel), w)).collect()
}

/// The files warned about in this run: each once, as the main CLI checks @INC and then local/
static WARNED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);

/// The warning for a file `names` (dist names) all install, `used`'s copy being the one in
/// place; None when it was said already
fn clash_line(file: &str, names: &[String], used: &str) -> Option<String> {
    if !WARNED.lock().unwrap().get_or_insert_with(Default::default).insert(file.to_string()) {
        return None;
    }
    let by = match names {
        [a, b] => format!("both {a} and {b}"),
        [rest @ .., end] => format!("{} and {end}", rest.join(", ")),
        [] => String::new(),
    };
    let mark = if crate::event::cpm::mode().is_some() { "WARN " } else { "! " };
    Some(format!("{mark}{file} is installed by {by}; using {used}'s\n"))
}

fn print_clashes(text: &str) {
    if !text.is_empty() && !crate::event::errors_only() {
        crate::event::above_line(|| eprint!("{text}"));
    }
}

fn dist_name(dir: &Path) -> String {
    dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Say which files more than one of the artifacts in `dirs` installs (Carton #293: an Alt::
/// dist and the dist it replaces), once per file, with whose copy is used: the first one's
/// (a rollout, as on @INC), or the last one's (`last`: one `make install` after another).
/// The compiled extensions in an artifact's blib/arch (`auto/Foo/Foo.bundle`): files ending
/// in the perl's `dlext` (or .so, .bundle and .dll when it has none), as blib/arch paths
pub fn compiled_objects(a: &Artifact, dlext: &str) -> Vec<String> {
    let exts: Vec<String> = if dlext.is_empty() { ["so", "bundle", "dll"].map(String::from).to_vec() } else { vec![dlext.to_string()] };
    a.manifest().files("arch").iter().filter(|f| exts.iter().any(|e| f.rsplit_once('.').is_some_and(|(_, x)| x == e))).map(|f| format!("blib/arch/{f}")).collect()
}

/// An artifact's dist name without its version: `DBI`, `JSON-XS`
pub fn dist_of(a: &Artifact) -> String {
    if !a.pathname().is_empty() {
        let d = crate::cooldown::dist_name(a.pathname());
        if !d.is_empty() {
            return d;
        }
    }
    let n = a.distname();
    match n.rsplit_once('-') {
        Some((d, v)) if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v') => d.to_string(),
        _ => n,
    }
}

/// A pure-Perl install's check (PER-245): the lines saying which of its builds, built now or
/// reused, compiled XS anyway (one per dist, with its extensions). They install as they are.
pub fn compiled_lines(arts: &[&Artifact], dlext: &str) -> Vec<String> {
    let mut bad: Vec<(String, Vec<String>)> = arts.iter().map(|a| (dist_of(a), compiled_objects(a, dlext))).filter(|(_, o)| !o.is_empty()).collect();
    bad.sort();
    bad.dedup_by(|x, y| x.0 == y.0);
    bad.iter()
        .map(|(d, objs)| {
            let shown: Vec<&str> = objs.iter().take(3).map(String::as_str).collect();
            let more = if objs.len() > 3 { format!(" and {} more", objs.len() - 3) } else { String::new() };
            format!("! {d} has no pure-Perl build: it compiled XS ({}{more})\n", shown.join(", "))
        })
        .collect()
}

/// Print `compiled_lines`, as warnings are (not with -q)
pub fn warn_compiled(arts: &[&Artifact], dlext: &str) {
    print_clashes(&compiled_lines(arts, dlext).concat());
}

pub fn warn_clashes(dirs: &[&Path], manifests: &[Manifest], last: bool) {
    let mut text = String::new();
    for (file, w) in file_clashes(manifests, |i| dirs[i].join("INSTALL.SKIP").exists()) {
        let names: Vec<String> = w.iter().map(|&i| dist_name(dirs[i])).collect();
        let used = if last { names.last() } else { names.first() }.cloned().unwrap_or_default();
        text.extend(clash_line(&file, &names, &used));
    }
    print_clashes(&text);
}

/// What each install of this run (the cpanm front end's, one dist's `make install` or
/// rollout at a time) put in place: whose it is, and where that install came (`install_seq`)
type Installed = HashMap<(&'static str, String), (String, u64)>;
static INSTALLED: std::sync::Mutex<Option<Installed>> = std::sync::Mutex::new(None);

static INSTALL_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static LAST_INSTALL_SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The next install's place in the run, taken under the engine's install lock, so the order
/// is the one the files were written in. A dist is noted (`note_installed`) after its install
/// and the lock went to the next one, so the note goes by this, not by when it's made.
pub fn install_seq() -> u64 {
    INSTALL_SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
}

/// This thread's last install's place (`install_seq`), for the dist being built to keep
pub fn set_last_install_seq(seq: u64) {
    LAST_INSTALL_SEQ.with(|c| c.set(seq));
}

pub fn last_install_seq() -> u64 {
    LAST_INSTALL_SEQ.with(|c| c.get())
}

/// The cpanm front end installed `name`'s build at `dir` (or its artifact), as install `seq`
/// of the run: warn about the files another dist of this run wrote too. The copy in place is
/// the one installed later. Returns the warnings' text, which is printed already, for
/// build.log.
pub fn note_installed(dir: &Path, name: &str, seq: u64) -> String {
    if dir.join("INSTALL.SKIP").exists() {
        return String::new();
    }
    let Some(m) = Manifest::load(dir) else { return String::new() };
    let name = name.to_string();
    let mut text = String::new();
    {
        let mut installed = INSTALLED.lock().unwrap();
        let installed = installed.get_or_insert_with(Default::default);
        for (to, rel) in install_keys(&m) {
            let key = (to, rel.to_string());
            match installed.get(&key).cloned() {
                Some((other, other_seq)) if other != name => {
                    // the one installed later is in place: this one, unless it was noted late
                    let (earlier, later) = if other_seq > seq { (name.clone(), other) } else { (other, name.clone()) };
                    if later == name {
                        installed.insert(key, (name.clone(), seq));
                    }
                    text.extend(clash_line(&clash_file(to, rel), &[earlier, later.clone()], &later));
                }
                _ => {
                    installed.insert(key, (name.clone(), seq));
                }
            }
        }
    }
    print_clashes(&text);
    text
}

/// Where each blib directory installs.
#[derive(Clone, Debug)]
pub struct Layout {
    pub lib: PathBuf,
    pub arch: PathBuf,
    pub bin: PathBuf,
    pub script: PathBuf,
    pub man1: Option<PathBuf>,
    pub man3: Option<PathBuf>,
}

impl Layout {
    /// An install base (local::lib / -L): lib/perl5, lib/perl5/$archname, bin, man.
    pub fn base(base: &Path, archname: &str) -> Layout {
        let lib = base.join("lib/perl5");
        Layout {
            arch: lib.join(archname),
            lib,
            bin: base.join("bin"),
            script: base.join("bin"),
            man1: Some(base.join("man/man1")),
            man3: Some(base.join("man/man3")),
        }
    }

    /// The perl's site directories (installsitelib and friends), as a global install uses.
    /// BEAD_TEST_SITE_DIR (for bead's own tests) stands an install base in for them.
    pub fn site(perl: &crate::perl::Perl) -> Option<Layout> {
        if let Some(d) = test_site_dir() {
            return Some(Layout::base(&d, &perl.archname));
        }
        let dir = |k: &str| Some(perl.cfg(k)).filter(|v| !v.is_empty()).map(PathBuf::from);
        let bin = dir("installsitebin")?;
        Some(Layout {
            lib: dir("installsitelib")?,
            arch: dir("installsitearch")?,
            script: dir("installsitescript").unwrap_or_else(|| bin.clone()),
            bin,
            man1: dir("installsiteman1dir"),
            man3: dir("installsiteman3dir"),
        })
    }

    /// Can we install here? (the lib, arch, bin and script dirs, or their nearest existing parents, are writable)
    pub fn writable(&self) -> bool {
        [&self.lib, &self.arch, &self.bin, &self.script].iter().all(|d| {
            let mut p: &Path = d;
            loop {
                if p.exists() {
                    let c = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(p.as_os_str())).unwrap_or_default();
                    // SAFETY: a valid NUL-terminated path.
                    return unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0;
                }
                match p.parent() {
                    Some(q) => p = q,
                    None => return false,
                }
            }
        })
    }
}

/// BEAD_TEST_SITE_DIR: an install base that stands in for every perl's site library, so the
/// test suite can install "into the perl" without touching a real one. Not for users.
pub fn test_site_dir() -> Option<PathBuf> {
    std::env::var_os("BEAD_TEST_SITE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Files that can't be Mach-O or ELF binaries, by extension, so the rollout doesn't open each
/// one. A versioned shared library (libtickit.so.3) ends in what looks like a man section.
fn may_be_macho(file: &Path) -> bool {
    file.file_name().is_some_and(|n| n.to_string_lossy().contains(".so."))
        || !matches!(
        file.extension().and_then(|e| e.to_str()),
        Some("pm" | "pod" | "pl" | "PL" | "pmc" | "h" | "json" | "yml" | "yaml" | "txt" | "packlist" | "ix" | "al" | "t" | "html" | "css" | "js" | "xml" | "tt" | "3pm" | "1" | "3")
    )
}

/// Run `f` on each item on up to 8 threads (one with par-rollout in `disable`); the first
/// error is returned (the rest still run).
pub fn par_each<T: Sync>(settings: &crate::settings::Settings, items: &[T], f: impl Fn(&T) -> Result<()> + Sync) -> Result<()> {
    let n = if settings.disabled("par-rollout") { 1 } else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8).min(items.len()) };
    if n <= 1 {
        return items.iter().try_for_each(f);
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let first_err: std::sync::Mutex<Option<anyhow::Error>> = std::sync::Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    if let Err(e) = f(item) {
                        first_err.lock().unwrap().get_or_insert(e);
                    }
                }
            });
        }
    });
    match first_err.into_inner().unwrap() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// A rolled-out XS module can point into the artifact repository for a shared library another dist
/// built, Alien:: ones mostly (an rpath to Alien-TidyHTML5's blib, Carmel #61), and then
/// breaks once the copy moves to a host without the artifact repository. Such paths are rewritten to
/// @loader_path-relative ones into the same layout (where that dist is rolled out too),
/// and the file is signed again (arm64 refuses unsigned code). Best effort: without
/// otool/install_name_tool it stays as it was.
fn relink_macho(file: &Path, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>) {
    use std::io::Read;
    let mut magic = [0u8; 4];
    if file.is_symlink() || std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut magic)).is_err() {
        return;
    }
    if !matches!(magic, [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xce, 0xfa, 0xed, 0xfe]) {
        return;
    }
    let Some(dir) = file.parent() else { return };
    let map = |p: &str| rolled_out(p, store, to_dir, dir).map(|r| format!("@loader_path/{}", r.display()));
    let id = |p: &str| Path::new(p).starts_with(store).then(|| format!("@rpath/{}", Path::new(p).file_name().unwrap_or_default().to_string_lossy()));
    edit_macho(file, &store.to_string_lossy(), &map, &id);
}

/// Change a Mach-O file's load commands that name a path containing `needle`: LC_RPATH and
/// the LC_*_DYLIB loads through `map`, its own LC_ID_DYLIB through `id` (None keeps one),
/// with install_name_tool, then re-sign it ad hoc.
fn edit_macho(file: &Path, needle: &str, map: &dyn Fn(&str) -> Option<String>, id: &dyn Fn(&str) -> Option<String>) {
    let Ok(bytes) = std::fs::read(file) else { return };
    let macho = matches!(bytes.get(..4), Some([0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0xce, 0xfa, 0xed, 0xfe]));
    if !macho || !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()) {
        return;
    }
    let Ok(out) = std::process::Command::new("otool").arg("-l").arg(file).output() else { return };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut args: Vec<String> = vec![];
    let mut cmd = "";
    for line in text.lines().map(str::trim) {
        if let Some(c) = line.strip_prefix("cmd ") {
            cmd = c;
        } else if let Some(v) = line.strip_prefix("path ").or_else(|| line.strip_prefix("name ")) {
            let p = v.rsplit_once(" (offset").map_or(v, |(p, _)| p);
            if cmd == "LC_ID_DYLIB" {
                if let Some(new) = id(p) {
                    args.extend(["-id".into(), new]);
                }
            } else if let Some(new) = map(p) {
                match cmd {
                    "LC_RPATH" => args.extend(["-rpath".into(), p.into(), new]),
                    "LC_LOAD_DYLIB" | "LC_LOAD_WEAK_DYLIB" | "LC_REEXPORT_DYLIB" => args.extend(["-change".into(), p.into(), new]),
                    _ => {}
                }
            }
        }
    }
    if args.is_empty() {
        return;
    }
    let quiet = |c: &mut std::process::Command| c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    if quiet(std::process::Command::new("install_name_tool").args(&args).arg(file)) {
        quiet(std::process::Command::new("codesign").args(["-f", "-s", "-"]).arg(file));
        crate::trace::mark(|| format!("relinked {}", file.display()));
    }
}

/// Rewrite the paths in a libtool archive (.la): its `libdir` and the libraries and `-L`
/// dirs in `dependency_libs`, through `map` (None keeps a path). Written only on a change.
pub fn rewrite_la(file: &Path, map: &dyn Fn(&str) -> Option<String>) {
    let Ok(text) = std::fs::read_to_string(file) else { return };
    let mut changed = false;
    let out: Vec<String> = text
        .lines()
        .map(|line| {
            let field = |key: &str| line.strip_prefix(key).and_then(|v| v.strip_prefix('\'')).and_then(|v| v.strip_suffix('\''));
            if let Some(v) = field("libdir=") {
                if let Some(n) = map(v) {
                    changed = true;
                    return format!("libdir='{}'", trim_slash(&n));
                }
            } else if let Some(v) = field("dependency_libs=") {
                let toks: Vec<String> = v
                    .split(' ')
                    .map(|t| {
                        let (pre, path) = t.strip_prefix("-L").map_or(("", t), |p| ("-L", p));
                        match (path.starts_with('/'), map(path).map(|n| trim_slash(&n))) {
                            (true, Some(n)) => {
                                changed = true;
                                format!("{pre}{n}")
                            }
                            _ => t.to_string(),
                        }
                    })
                    .collect();
                return format!("dependency_libs='{}'", toks.join(" "));
            }
            line.to_string()
        })
        .collect();
    if changed {
        let mut body = out.join("\n");
        if text.ends_with('\n') {
            body.push('\n');
        }
        let _ = crate::atomic::rewrite(file, body);
    }
}

/// A path without the trailing '/' that joining an empty one leaves, and with no `//`
fn trim_slash(p: &str) -> String {
    let mut s = p.to_string();
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    if s.len() > 1 { s.trim_end_matches('/').to_string() } else { s }
}

/// A fresh artifact names the lib it was built for (INSTALL_BASE, bead's staging lib, which
/// is never filled): libtool writes it as the libdir of its .la files and the install name
/// of its shared libraries, and the libraries linked against them load them from there; its
/// .la files, and on Linux the RUNPATH of an XS module linked against an Alien library (Tickit.so
/// against libtickit), also name the dependencies' work dirs. Nothing is there later, so the
/// next link fails, or the module doesn't load (PER-97, PER-113). Point them into the artifact repository: a
/// path under `staging_arch` to this artifact's blib/arch when it has it, else to the closure
/// artifact that has it; a dir that resolves into an artifact (a work dir left as a symlink to
/// the artifact repository) to where it resolves. An ELF RUNPATH entry is rewritten in place, so it gets the
/// shorter of an `$ORIGIN`-relative path and the artifact repository path. Rollout then makes them the lib's.
pub fn fix_staging_paths(artifact: &Path, staging_arch: &Path, closure: &[PathBuf]) {
    let arch = artifact.join("blib/arch");
    let mut files = vec![];
    walk_files(&arch, &mut files);
    let (las, others): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|f| f.extension().is_some_and(|e| e == "la"));
    let in_staging = |p: &str| -> Option<String> {
        let rel = Path::new(p).strip_prefix(staging_arch).ok()?;
        let own = arch.join(rel);
        if own.exists() {
            return Some(own.display().to_string());
        }
        closure.iter().map(|c| c.join("blib/arch").join(rel)).find(|c| c.exists()).map(|c| c.display().to_string())
    };
    if cfg!(target_os = "macos") {
        let needle = staging_arch.to_string_lossy();
        for f in others.iter().filter(|f| may_be_macho(f) && !f.is_symlink()) {
            // a library's own install name is where it is in the artifact repository
            let id = |p: &str| Path::new(p).strip_prefix(staging_arch).ok().map(|_| f.display().to_string());
            edit_macho(f, &needle, &in_staging, &id);
        }
    }
    let map = |p: &str| -> Option<String> {
        let path = Path::new(p);
        if path.starts_with(staging_arch) {
            return in_staging(p);
        }
        let real = std::fs::canonicalize(path).ok()?;
        (real != path && closure.iter().chain(std::iter::once(&artifact.to_path_buf())).any(|c| real.starts_with(c))).then(|| real.display().to_string())
    };
    if cfg!(target_os = "linux") {
        // the shorter of the relative and the artifact repository path, so it more likely fits
        for f in others.iter().filter(|f| may_be_macho(f) && !f.is_symlink()) {
            let Some(dir) = f.parent().and_then(|d| std::fs::canonicalize(d).ok()) else { continue };
            let rel = |p: &str| -> Option<String> {
                let target = std::fs::canonicalize(map(p)?).ok()?;
                let relative = format!("$ORIGIN/{}", relative_path(&dir, &target).display());
                let absolute = target.display().to_string();
                Some(if absolute.len() < relative.len() { absolute } else { relative })
            };
            edit_elf(f, &rel);
        }
    }
    for la in &las {
        rewrite_la(la, &map);
    }
}

/// An artifact path's rolled-out location (<builds>/<AUTHOR>/<Dist>/blib/<d>/REST -> to_dir(d)/REST),
/// relative to `dir`. The library's dist may not be rolled out: Alien:: dists are often
/// configure-time requirements only, yet their shared libraries are loaded at run time, so
/// it's copied there then.
fn rolled_out(p: &str, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>, dir: &Path) -> Option<PathBuf> {
    let rest = Path::new(p).strip_prefix(store).ok()?;
    let parts: Vec<_> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let i = parts.iter().position(|c| c == "blib")?;
    let target = to_dir(parts.get(i + 1)?)?.join(parts[i + 2..].iter().collect::<PathBuf>());
    let (dir, target) = (std::path::absolute(dir).ok()?, std::path::absolute(&target).ok()?);
    if !target.exists() && std::fs::symlink_metadata(&target).is_err() {
        let src = Path::new(p);
        if src.is_dir() {
            let _ = copy_tree(src, &target);
        } else if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
            let _ = copy_tree_file(src, &target);
        }
    }
    Some(relative_path(&dir, &target))
}

/// Linux's side of relink_macho: an ELF's DT_RUNPATH / DT_RPATH entries into the artifact repository become
/// `$ORIGIN`-relative ones into the layout, written in place (padded with NULs) when they fit,
/// which they do unless the rollout is deeper than the artifact repository. An entry is into the artifact repository when
/// it's a artifact repository path, a `$ORIGIN`-relative one (fix_staging_paths writes those), resolved from
/// `src`, the file's own place in the artifact repository, or a work dir that resolves into the artifact repository.
fn relink_elf(file: &Path, src: Option<&Path>, store: &Path, to_dir: &dyn Fn(&str) -> Option<PathBuf>) {
    let Some(dir) = file.parent() else { return };
    let real_store = std::fs::canonicalize(store).ok();
    let map = |e: &str| -> Option<String> {
        let p = match e.strip_prefix("$ORIGIN") {
            Some(rest) => normalize_path(&src?.parent()?.join(rest.trim_start_matches('/'))),
            None if Path::new(e).starts_with(store) => PathBuf::from(e),
            None if e.starts_with('/') => {
                let real = std::fs::canonicalize(e).ok()?;
                store.join(real.strip_prefix(real_store.as_ref()?).ok()?)
            }
            None => return None,
        };
        rolled_out(&p.to_string_lossy(), store, to_dir, dir).map(|r| format!("$ORIGIN/{}", r.display()))
    };
    edit_elf(file, &map);
}

/// Rewrite an ELF file's DT_RUNPATH / DT_RPATH entries through `map` (None keeps one), in
/// place, into a fresh file so a hard link elsewhere keeps its bytes. 64-bit little-endian
/// ELF only; anything else stays as it was.
fn edit_elf(file: &Path, map: &dyn Fn(&str) -> Option<String>) {
    if file.is_symlink() {
        return;
    }
    let Ok(mut bytes) = std::fs::read(file) else { return };
    if bytes.len() < 64 || bytes[..4] != [0x7f, b'E', b'L', b'F'] {
        return;
    }
    let edits = elf_rpath_edits(&bytes, map);
    if edits.is_empty() {
        return;
    }
    for (off, new) in edits {
        bytes[off..off + new.len()].copy_from_slice(&new);
    }
    if crate::atomic::rewrite(file, &bytes).is_ok() {
        crate::trace::mark(|| format!("relinked {}", file.display()));
    }
}

/// `p` with its `.` and `..` components resolved by name, as `$ORIGIN/..` is
pub(crate) fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// The in-place edits that rewrite `bytes`' DT_RUNPATH / DT_RPATH strings: (offset, new bytes,
/// as long as the old string, NUL-padded). An entry `map` returns None for is kept; a string
/// that would grow is left alone.
fn elf_rpath_edits(bytes: &[u8], map: &dyn Fn(&str) -> Option<String>) -> Vec<(usize, Vec<u8>)> {
    // ELFCLASS64, little-endian
    if bytes.len() < 64 || bytes[4] != 2 || bytes[5] != 1 {
        return vec![];
    }
    let u16_at = |o: usize| bytes.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64_at = |o: usize| bytes.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    let (Some(phoff), Some(phentsize), Some(phnum)) = (u64_at(0x20), u16_at(0x36), u16_at(0x38)) else { return vec![] };
    // (vaddr, offset, filesz) of each PT_LOAD; the PT_DYNAMIC segment's file range
    let mut loads = vec![];
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let (Some(ty), Some(off), Some(vaddr), Some(filesz)) = (u32_at(ph), u64_at(ph + 8), u64_at(ph + 16), u64_at(ph + 32)) else { return vec![] };
        match ty {
            1 => loads.push((vaddr, off, filesz)),
            2 => dynamic = Some((off, filesz)),
            _ => {}
        }
    }
    let Some((doff, dsize)) = dynamic else { return vec![] };
    let mut strtab = None;
    let mut paths = vec![];
    for e in (doff..doff + dsize).step_by(16) {
        let (Some(tag), Some(val)) = (u64_at(e), u64_at(e + 8)) else { break };
        match tag {
            0 => break,
            5 => strtab = Some(val),
            15 | 29 => paths.push(val),
            _ => {}
        }
    }
    let Some(strtab) = strtab.and_then(|a| loads.iter().find(|(v, _, n)| a >= *v && a < v + n).map(|(v, o, _)| a - v + o)) else { return vec![] };
    let mut out = vec![];
    for p in paths {
        let start = strtab + p;
        let Some(len) = bytes.get(start..).and_then(|b| b.iter().position(|&c| c == 0)) else { continue };
        let Ok(old) = std::str::from_utf8(&bytes[start..start + len]) else { continue };
        let new = old.split(':').map(|e| map(e).unwrap_or_else(|| e.to_string())).collect::<Vec<_>>().join(":");
        if new == old || new.len() > len {
            continue;
        }
        let mut b = new.into_bytes();
        b.resize(len, 0);
        out.push((start, b));
    }
    out
}

/// `to` relative to the directory `from` (both absolute)
pub(crate) fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let f: Vec<_> = from.components().collect();
    let t: Vec<_> = to.components().collect();
    let common = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..f.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    out
}

/// The packlist path ExtUtils::MakeMaker uses for an artifact's main package.
pub fn packlist_path(a: &Artifact, layout: &Layout) -> PathBuf {
    layout.arch.join("auto").join(a.package().replace("::", "/")).join(".packlist")
}

/// Where an artifact's install record goes in `layout`: cpanm's `<arch>/.meta/<dist>`
pub fn meta_dir(a: &Artifact, layout: &Layout) -> PathBuf {
    layout.arch.join(".meta").join(a.path.file_name().unwrap_or_default())
}

/// Where a build's configured metadata is, in the order it's read: the copy save_meta makes
/// in blib/meta (always JSON, converted from MYMETA.yml when that's all the configure
/// wrote), then the build dir's own MYMETA.json, then MYMETA.yml (an artifact saved before
/// blib/meta got the converted copy).
pub const META_FILES: &[&str] = &["blib/meta/MYMETA.json", "MYMETA.json", "MYMETA.yml"];

/// A build's (or an artifact's) configured metadata: the first of [`META_FILES`] that exists.
pub fn load_meta(dir: &Path) -> Option<Meta> {
    Meta::load_first(dir, META_FILES).map(|(_, m)| m)
}

/// A perl requirement in the decimal form MYMETA has after Makefile.PL (`v5.8.1` and
/// `5.8.1` -> `5.008001`), so a statically installed dist, whose requirements come from
/// META, is recorded the way Carmel records it. Anything else is left as it is.
pub fn decimal_perl_version(req: &str) -> String {
    let v = req.trim();
    if v.contains([' ', ',', '<', '>', '=', '!']) {
        return req.to_string();
    }
    let dotted = v.strip_prefix('v').unwrap_or(v);
    let parts: Vec<&str> = dotted.split('.').collect();
    if !(v.starts_with('v') || parts.len() > 2) || parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return req.to_string();
    }
    // version->new($v)->numify: at least three components (v5.10 is 5.010000)
    let mut out = parts[0].trim_start_matches('0').to_string();
    if out.is_empty() {
        out.push('0');
    }
    out.push('.');
    for i in 1..parts.len().max(3) {
        out.push_str(&format!("{:03}", parts.get(i).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0)));
    }
    out
}

#[cfg(test)]
mod perl_version_tests {
    use super::decimal_perl_version as d;
    #[test]
    fn decimal() {
        assert_eq!(d("v5.8.1"), "5.008001");
        assert_eq!(d("5.8.1"), "5.008001");
        assert_eq!(d("v5.10"), "5.010000");
        assert_eq!(d("v5.36.0"), "5.036000");
        assert_eq!(d("5.008001"), "5.008001");
        assert_eq!(d("5.006"), "5.006");
        assert_eq!(d(">= 5.8.1"), ">= 5.8.1");
        assert_eq!(d("0"), "0");
    }
}

#[cfg(test)]
mod elf_tests {
    use super::elf_rpath_edits;

    /// A minimal ELF64 LE: one PT_LOAD over the whole file, a PT_DYNAMIC with DT_STRTAB and
    /// DT_RUNPATH, and the string table
    fn tiny_elf(runpath: &str) -> (Vec<u8>, usize) {
        let mut b = vec![0u8; 0x400];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2;
        b[5] = 1;
        b[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
        b[0x36..0x38].copy_from_slice(&56u16.to_le_bytes());
        b[0x38..0x3a].copy_from_slice(&2u16.to_le_bytes());
        let ph = |b: &mut Vec<u8>, at: usize, ty: u32, off: u64, vaddr: u64, size: u64| {
            b[at..at + 4].copy_from_slice(&ty.to_le_bytes());
            b[at + 8..at + 16].copy_from_slice(&off.to_le_bytes());
            b[at + 16..at + 24].copy_from_slice(&vaddr.to_le_bytes());
            b[at + 32..at + 40].copy_from_slice(&size.to_le_bytes());
        };
        // loaded at 0x1000: vaddr = offset + 0x1000
        ph(&mut b, 64, 1, 0, 0x1000, 0x400);
        ph(&mut b, 120, 2, 0x100, 0x1100, 48);
        let ent = |b: &mut Vec<u8>, at: usize, tag: u64, val: u64| {
            b[at..at + 8].copy_from_slice(&tag.to_le_bytes());
            b[at + 8..at + 16].copy_from_slice(&val.to_le_bytes());
        };
        ent(&mut b, 0x100, 5, 0x1180);
        ent(&mut b, 0x110, 29, 1);
        b[0x181..0x181 + runpath.len()].copy_from_slice(runpath.as_bytes());
        (b, 0x181)
    }

    #[test]
    fn runpath() {
        let old = "/store/builds/A/Alien-X-1/blib/arch/auto/share/dist/Alien-X/lib:/usr/lib";
        let (b, at) = tiny_elf(old);
        let map = |p: &str| p.starts_with("/store/").then(|| "$ORIGIN/../../share/lib".to_string());
        let edits = elf_rpath_edits(&b, &map);
        assert_eq!(edits.len(), 1);
        let (off, new) = &edits[0];
        assert_eq!(*off, at);
        assert_eq!(new.len(), old.len(), "rewritten in place");
        assert_eq!(std::str::from_utf8(&new[..new.iter().position(|&c| c == 0).unwrap()]).unwrap(), "$ORIGIN/../../share/lib:/usr/lib");
        // nothing into the artifact repository, or a longer string: no edit
        assert!(elf_rpath_edits(&tiny_elf("/usr/lib").0, &map).is_empty());
        assert!(elf_rpath_edits(&tiny_elf("/store/x").0, &|_| Some("x".repeat(40))).is_empty());
        // not ELF64 LE
        let mut be = b.clone();
        be[5] = 2;
        assert!(elf_rpath_edits(&be, &map).is_empty());
    }

    fn runpath_of(file: &std::path::Path) -> String {
        let b = std::fs::read(file).unwrap();
        let s = &b[0x181..];
        String::from_utf8(s[..s.iter().position(|&c| c == 0).unwrap()].to_vec()).unwrap()
    }

    /// An XS module linked against an Alien library names the Alien's work dir (a symlink into
    /// the artifact repository) in its RUNPATH (PER-113): import makes it `$ORIGIN`-relative into the artifact repository,
    /// and rollout makes that relative into the layout.
    #[test]
    fn runpath_through_a_work_dir() {
        use std::path::Path;
        let t = std::env::temp_dir().join(format!("be-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (store, staging) = (t.join("s"), t.join("tmp/install-1/arch"));
        let (alien, xs) = (store.join("A/Alien-L-1"), store.join("A/Mod-1"));
        std::fs::create_dir_all(alien.join("blib/arch")).unwrap();
        std::fs::create_dir_all(xs.join("blib/arch/auto/Mod")).unwrap();
        std::fs::create_dir_all(t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz")).unwrap();
        std::os::unix::fs::symlink(&alien, t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz/Alien-L-1")).unwrap();
        let so = xs.join("blib/arch/auto/Mod/Mod.so");
        let work = t.join("w/1798159005.3839480/.unpack-Alien-L-1.tar.gz/Alien-L-1/blib/arch").display().to_string();
        std::fs::write(&so, tiny_elf(&format!("{work}:/usr/lib")).0).unwrap();
        super::fix_staging_paths(&xs, &staging, std::slice::from_ref(&alien));
        // the shorter of the two
        let (rel, abs) = ("$ORIGIN/../../../../../Alien-L-1/blib/arch".to_string(), format!("{}/blib/arch", std::fs::canonicalize(&alien).unwrap().display()));
        if cfg!(target_os = "linux") {
            assert_eq!(runpath_of(&so), format!("{}:/usr/lib", if abs.len() < rel.len() { &abs } else { &rel }));
        }
        std::fs::write(&so, tiny_elf(&format!("{rel}:/usr/lib")).0).unwrap();
        let arch = t.join("l/arch");
        std::fs::create_dir_all(arch.join("auto/Mod")).unwrap();
        let rolled = arch.join("auto/Mod/Mod.so");
        std::fs::copy(&so, &rolled).unwrap();
        let to_dir = |d: &str| (d == "arch").then(|| arch.clone());
        super::relink_elf(&rolled, Some(&so), &store, &to_dir);
        assert_eq!(runpath_of(&rolled), "$ORIGIN/../..:/usr/lib");
        // a work dir path left in an older artifact is mapped too
        std::fs::write(&rolled, tiny_elf(&work).0).unwrap();
        super::relink_elf(&rolled, Some(&so), &store, &to_dir);
        assert_eq!(runpath_of(&rolled), "$ORIGIN/../..");
        assert!(super::may_be_macho(Path::new("libtickit.so.3")) && !super::may_be_macho(Path::new("man1/ack.1")));
        let _ = std::fs::remove_dir_all(&t);
    }
}

#[cfg(test)]
mod la_tests {
    use super::fix_staging_paths;

    #[test]
    fn la_paths_into_the_store() {
        let t = std::env::temp_dir().join(format!("bead-la-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (staging, a, dep) = (t.join("tmp/install-1/lib/perl5/arch"), t.join("store/A/Alien-A-1"), t.join("store/B/Alien-B-1"));
        std::fs::create_dir_all(a.join("blib/arch")).unwrap();
        std::fs::create_dir_all(dep.join("blib/arch")).unwrap();
        std::fs::write(dep.join("blib/arch/libb.la"), "").unwrap();
        let s = staging.display();
        std::fs::write(a.join("blib/arch/liba.la"), format!("# x\ndependency_libs=' -L/nowhere {s}/libb.la -lm'\ninstalled=yes\nlibdir='{s}'\n")).unwrap();
        fix_staging_paths(&a, &staging, std::slice::from_ref(&dep));
        let out = std::fs::read_to_string(a.join("blib/arch/liba.la")).unwrap();
        assert_eq!(out, format!("# x\ndependency_libs=' -L/nowhere {}/blib/arch/libb.la -lm'\ninstalled=yes\nlibdir='{}/blib/arch'\n", dep.display(), a.display()));
        let _ = std::fs::remove_dir_all(&t);
    }
}

#[cfg(test)]
mod import_tests {
    use super::{import, BuildLock};
    use std::path::{Path, PathBuf};

    fn build(t: &Path, name: &str, body: &str) -> PathBuf {
        let d = t.join(name);
        std::fs::create_dir_all(d.join("blib/lib")).unwrap();
        std::fs::create_dir_all(d.join("blib/meta")).unwrap();
        std::fs::write(d.join("blib/lib/Foo.pm"), body).unwrap();
        std::fs::write(d.join("blib/meta/install.json"), "{}").unwrap();
        d
    }

    #[test]
    fn first_copy_wins_unless_replaced() {
        let t = std::env::temp_dir().join(format!("bead-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let store = t.join("store");
        let (a, ours) = import(&build(&t, "a", "first"), &store, "AU", "Foo-1", false, false).unwrap();
        assert!(ours);
        let (b, ours) = import(&build(&t, "b", "second"), &store, "AU", "Foo-1", false, false).unwrap();
        assert!(!ours);
        assert_eq!(a, b);
        assert_eq!(std::fs::read_to_string(a.join("blib/lib/Foo.pm")).unwrap(), "first");
        // a forced rebuild replaces it
        let (_, ours) = import(&build(&t, "c", "third"), &store, "AU", "Foo-1", false, true).unwrap();
        assert!(ours);
        assert_eq!(std::fs::read_to_string(a.join("blib/lib/Foo.pm")).unwrap(), "third");
        // and so does any build over an incomplete one (no install.json)
        std::fs::remove_file(a.join("blib/meta/install.json")).unwrap();
        let (_, ours) = import(&build(&t, "d", "fourth"), &store, "AU", "Foo-1", false, false).unwrap();
        assert!(ours);
        assert_eq!(std::fs::read_to_string(a.join("blib/lib/Foo.pm")).unwrap(), "fourth");
        let left: Vec<_> = std::fs::read_dir(store.join("AU")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("Foo-1")]);
        let _ = std::fs::remove_dir_all(&t);
    }

    /// an interrupted import's staging copy (`.<dist>.tmp.*`, blib/meta and all) and a build
    /// lock aren't artifacts
    #[test]
    fn load_skips_dot_names() {
        let t = std::env::temp_dir().join(format!("bead-load-dots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let store = t.join("store");
        import(&build(&t, "a", "first"), &store, "AU", "Foo-1", false, false).unwrap();
        super::copy_tree(&store.join("AU/Foo-1"), &store.join("AU/.Foo-1.tmp-123")).unwrap();
        std::fs::write(store.join("AU/.Foo-1.lock"), "").unwrap();
        let repo = super::Repository::load(&store, &crate::settings::Settings::env());
        let paths: Vec<&PathBuf> = repo.entries.iter().map(|e| &e.path).collect();
        assert_eq!(paths, [&store.join("AU/Foo-1")]);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn staging_names() {
        use super::staging_pid;
        assert_eq!(staging_pid(".Foo-Bar-1.0.tmp.4242.7.0"), Some(4242));
        assert_eq!(staging_pid(".Foo-1.tmp-123"), Some(123));
        for n in [".Foo-1.lock", "Foo-1.tmp.1.2.3", ".tmp.1.2.3", ".Foo-1.tmp.1.2", ".Foo-1.tmp.x.2.3", ".Foo-1.tmp-", ".Foo-1.tmp-12a", ".-tmp-1", ".Foo-1.tmpx.1.2.3"] {
            assert_eq!(staging_pid(n), None, "{n}");
        }
    }

    /// a staging copy is removed only when its process is gone and it's an hour old
    #[test]
    fn stale_staging_copies() {
        let t = std::env::temp_dir().join(format!("bead-load-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let au = t.join("store/AU");
        // 999999999: more than any pid_max, so no process has it
        let (dead, mine, other) = (au.join(".Foo-1.tmp.999999999.1.0"), au.join(format!(".Foo-1.tmp-{}", std::process::id())), au.join(".Foo-1.keep"));
        for d in [&dead, &mine, &other] {
            std::fs::create_dir_all(d.join("blib")).unwrap();
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        assert!(!super::stale_staging_at(&dead, now), "a recent one is kept");
        let later = now + 2 * 3600;
        assert!(super::stale_staging_at(&dead, later));
        assert!(!super::stale_staging_at(&mine, later), "a live process's is kept");
        assert!(!super::stale_staging_at(&other, later), "a name import doesn't make is kept");
        // load removes only what's stale now: all of them are recent
        super::Repository::load(&t.join("store"), &crate::settings::Settings::env());
        assert!(dead.is_dir() && mine.is_dir() && other.is_dir());
        let _ = std::fs::remove_dir_all(&t);
    }

    /// PER-200: a cpanid or distvname from an index or a META names one directory in the
    /// repository, never one outside it
    #[test]
    fn artifact_dir_components() {
        let repo = Path::new("/r/builds");
        assert_eq!(super::artifact_dir(repo, "AU", "Foo-1").unwrap(), repo.join("AU/Foo-1"));
        assert_eq!(super::artifact_dir(repo, "", "Foo-1").unwrap(), repo.join("_/Foo-1"));
        for (id, name) in [("AU", ".."), ("AU", "../../x"), ("..", "Foo-1"), ("A/B", "Foo-1"), ("AU", ""), ("AU", "a\\b")] {
            assert!(super::artifact_dir(repo, id, name).is_err(), "{id} {name}");
            assert!(BuildLock::path(repo, id, name).is_err(), "{id} {name}");
        }
    }

    #[test]
    fn build_lock() {
        let t = std::env::temp_dir().join(format!("bead-buildlock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let path = BuildLock::path(&t, "AU", "Foo-1").unwrap();
        assert_eq!(path, t.join("AU/.Foo-1.lock"));
        let held = BuildLock::take(&path, "Foo-1", false).unwrap().expect("free");
        // flock is per open file: a second take is another holder, as another process is
        assert!(BuildLock::take(&path, "Foo-1", false).unwrap().is_none());
        let (p, name) = held.release();
        assert_eq!((p.as_path(), name.as_str()), (path.as_path(), "Foo-1"));
        assert!(!path.exists(), "the holder removes the file as it lets go");
        // a waiter that locked the removed file takes the new one
        let first = BuildLock::take(&path, "Foo-1", false).unwrap().expect("free");
        let waiter = std::thread::spawn({
            let path = path.clone();
            move || BuildLock::take(&path, "Foo-1", true).unwrap().is_some()
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(first);
        assert!(waiter.join().unwrap());
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&t);
    }
}

#[cfg(test)]
mod clash_tests {
    use super::{file_clashes, rollout_chunks, Manifest};

    fn m(dirs: &[(&str, &[&str])]) -> Manifest {
        Manifest { dirs: dirs.iter().map(|(d, f)| (d.to_string(), f.iter().map(|s| s.to_string()).collect())).collect() }
    }

    #[test]
    fn clashes() {
        let ms = [
            m(&[("lib", &["Crypt/RSA.pm", "Alt/Crypt/RSA/BigInt.pm"]), ("libdoc", &["Crypt::RSA.3pm"])]),
            m(&[("lib", &["Crypt/RSA.pm", "Crypt/RSA/Key.pm"]), ("libdoc", &["Crypt::RSA.3pm"]), ("script", &["rsa"])]),
            m(&[("bin", &["rsa"])]),
            // blib/lib goes to the arch dir with blib/arch: not the same file
            m(&[("lib", &["Crypt/RSA.pm"]), ("arch", &["auto/Crypt/RSA/RSA.bundle"])]),
        ];
        assert_eq!(file_clashes(&ms, |_| false), vec![("bin/rsa".to_string(), vec![1, 2]), ("Crypt/RSA.pm".to_string(), vec![0, 1])]);
        assert_eq!(file_clashes(&ms, |i| i == 0), vec![("bin/rsa".to_string(), vec![1, 2])], "an INSTALL.SKIP dist is left out");
    }

    #[test]
    fn chunks_put_the_first_writer_last() {
        let ms = [m(&[("lib", &["A.pm"])]), m(&[("lib", &["B.pm"])]), m(&[("lib", &["A.pm"])])];
        let chunks = rollout_chunks(&ms, 1);
        assert_eq!(chunks, vec![vec![2, 1, 0]]);
        let chunks = rollout_chunks(&ms, 4);
        assert!(chunks.contains(&vec![2, 0]), "{chunks:?}");
    }
}
