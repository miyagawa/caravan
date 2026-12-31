//! The artifact repository (Carmel/cpm style): each distribution is built once into
//! `<CARAVAN_HOME>/builds/<perl version>-<archname>/<PAUSEID>/<Dist-Version>/` (the build directory,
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

mod relink;
mod rollout;
pub use relink::*;
pub use rollout::*;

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
    /// the commit it was built from; None when install.json doesn't record one
    git_rev: Option<String>,
    /// made with a cpanfile's build options (configure_args, env): their key
    build_key: Option<String>,
    /// what a build that's no PAUSE release was made from (`engine::source_key`)
    source: Option<String>,
    /// a build from a directory: what was in it (`dir_fingerprint`)
    source_fingerprint: Option<String>,
    sha256: Option<String>,
    /// its archive came from public CPAN (a build an older caravan made doesn't say)
    cpan_archive: bool,
    /// the sha256 of a URL's archive it was built from, when that's another archive than
    /// the PAUSE release of its name was built from (`Engine::url_variant`)
    url_archive: Option<String>,
    /// package -> version (None: undef), without stale `Foo.pm` keys or invalid names
    provides: BTreeMap<String, Option<String>>,
    configure_requires: Vec<(String, String)>,
    /// built with a distroprefs document, whose `depends` are in its MYMETA
    distroprefs: bool,
    meta: OnceLock<Option<Meta>>,
    /// the archive's own META (`asked_to_configure`)
    archive_meta: OnceLock<Option<Meta>>,
    files: OnceLock<Manifest>,
}

/// The files of an artifact's blib, by blib subdirectory (lib, arch, script, bin, libdoc,
/// bindoc), relative to it: `blib/meta/caravan-files.json`, written at import, so nothing
/// walks blib trees afterwards. Older artifacts get one on first use.
#[derive(Debug, Default, Clone)]
pub struct Manifest {
    pub dirs: BTreeMap<String, Vec<String>>,
}

const MANIFEST: &str = "blib/meta/caravan-files.json";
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
                // "Foo/Bar.pm" with `/` on every platform, as perl's %INC has it
                .filter_map(|f| f.strip_prefix(&root).ok().map(|r| r.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")))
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
            cpan_archive: install["cpan_archive"].as_bool().unwrap_or(false),
            url_archive: s("url_archive"),
            provides,
            configure_requires: install["configure_requires"].as_object().into_iter().flatten().map(|(m, v)| (m.clone(), v.as_str().unwrap_or("0").to_string())).collect(),
            distroprefs: install["distroprefs"].is_object(),
            meta: OnceLock::new(),
            archive_meta: OnceLock::new(),
            files: OnceLock::new(),
        })
    }

    pub fn distname(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn package(&self) -> &str {
        &self.package
    }

    /// sha256 of the archive it was built from (artifacts from before caravan recorded it: None)
    pub fn sha256(&self) -> Option<&str> {
        self.sha256.as_deref()
    }

    pub fn cpan_archive(&self) -> bool {
        self.cpan_archive
    }

    pub fn url_archive(&self) -> Option<&str> {
        self.url_archive.as_deref()
    }

    pub fn pathname(&self) -> &str {
        &self.pathname
    }

    pub fn target(&self) -> Option<&str> {
        self.target.as_deref()
    }

    /// Whether it was built from `url`, a cpanfile `url` as `engine::local_url` gives it (a
    /// URL, or a file's or directory's real path): by what it was made from, whoever asked
    /// for the build and however they named it; an older caravan's build by its target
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
    /// was built from (`dir_fingerprint`). A build an older caravan made recorded nothing, and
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

    /// a git build's commit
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

    /// What the build's tests require (MYMETA's test requires), without perl's own version:
    /// a build made without running its tests still lists them
    pub fn test_requirements(&self) -> Requirements {
        let mut reqs = Requirements::default();
        if let Some(m) = self.meta().and_then(|meta| meta.prereqs.get("test", "requires")) {
            for (module, req) in m.iter().filter(|(m, _)| *m != "perl") {
                reqs.add(module, req);
            }
        }
        reqs
    }

    /// The version of `module` the dist asks for to configure, where its MYMETA says
    /// `written`. A configure can write the version it ran with there, not the one the dist
    /// asks for (ExtUtils::MakeMaker::CPANfile does, and Module::Build when the dist declares
    /// none). That depends on what was installed when the build was made, so the archive's
    /// META decides, and an implicit requirement is any version.
    fn asked_to_configure(&self, module: &str, written: &str) -> String {
        if written.is_empty() || written == "0" {
            return written.to_string();
        }
        let ran_with = self.configure_requires.iter().find(|(m, _)| m == module).map(|(_, v)| v.as_str());
        // a recipe's `depends` replaces META's version
        if self.distroprefs && ran_with == Some(written) {
            return written.to_string();
        }
        let declared = self.archive_meta.get_or_init(|| Meta::load_first(&self.path, &["META.json", "META.yml"]).map(|(_, m)| m));
        let declared = declared.as_ref().and_then(|m| m.prereqs.get("configure", "requires")).and_then(|r| r.get(module));
        match (declared, ran_with) {
            (Some(v), _) => v.clone(),
            // Module::Build adds itself by its major version alone (0.42 for 0.4234); a
            // longer one is the Build.PL's own
            (None, Some(_)) if written.split_once('.').is_none_or(|(_, d)| d.len() <= 2) => "0".to_string(),
            // only the Makefile.PL or Build.PL names it
            (None, _) => written.to_string(),
        }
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
                        } else if phase == "configure" {
                            reqs.add(module, &self.asked_to_configure(module, req));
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
        // ExtUtils::Install, which only caravan's own install step wants, not at all.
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
/// (`atomic::temp_path`), or `.<Dist-Version>.tmp-<pid>` from older caravans. None for any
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

use crate::platform::{clone_file, pid_alive, swap};

/// A staging copy left by an import that's gone: its name is import's (`staging_pid`), no
/// process has its pid, and it hasn't changed for an hour (a repository shared between
/// machines has other machines' pids in it).
fn stale_staging(dir: &Path) -> bool {
    stale_staging_at(dir, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64))
}

/// `stale_staging` at `now` (seconds since the epoch)
fn stale_staging_at(dir: &Path, now: i64) -> bool {
    let Some(pid) = dir.file_name().and_then(|n| n.to_str()).and_then(staging_pid) else { return false };
    let old = std::fs::symlink_metadata(dir).is_ok_and(|m| now - crate::platform::changed(&m) > 3600);
    old && !pid_alive(pid)
}

/// All artifacts in an artifact repository directory. Loading only lists the directories; an artifact's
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
    /// resolver finds them parsed: a project's snapshot names them all up front.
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
    /// they are read, not the rest of the artifact repository. An artifact's
    /// distname is its directory name: more than one owner can have a build of it.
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
    crate::platform::rename(dir, &dest).ok()?;
    Some(dest)
}

/// Where a distribution's artifact lives: <builds>/<PAUSEID>/<Dist-Version>.
/// An error when `cpanid` or `distvname` isn't one safe path component: they come from an
/// index or a dist's META, and must not name a directory outside the repository.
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
/// dist's own there (a project's local/ and .caravan/)
const BUILD_LEFTOVERS: &[&str] = &["blib", "_build", "Makefile", "Makefile.old", "MYMETA.json", "MYMETA.yml", "pm_to_blib", "Build", "local", ".caravan"];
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
            let _ = crate::platform::symlink(std::fs::read_link(&src)?, &dst);
        } else {
            copy_file(&src, &dst)?;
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
            let (secs, nanos) = crate::platform::mtime(&m);
            out.push(format!("{path}\0{}\0{secs}.{nanos}\n", m.len()));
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
    match std::fs::metadata(dir.join(MANIFEST)).or_else(|_| std::fs::metadata(dir.join("blib/meta/install.json"))) {
        Ok(m) => {
            let (secs, nanos) = crate::platform::mtime(&m);
            format!("{secs}.{nanos:09}")
        }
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
    // the build dir is disposable: move it (same filesystem under CARAVAN_HOME) and leave a
    // symlink behind so the work dir still shows it; copy across filesystems
    if !copy && crate::platform::rename(build_dir, &tmp).is_ok() {
        let _ = crate::platform::symlink_dir(&dest, build_dir);
    } else {
        copy_tree(build_dir, &tmp)?;
    }
    Manifest::scan(&tmp).write(&tmp)?;
    // publish with one rename into a free name; a rebuild swaps atomically with the old one
    if crate::platform::rename(&tmp, &dest).is_err() {
        if !replace && complete(&dest) {
            // published by another process since the check above
            let _ = std::fs::remove_dir_all(&tmp);
            return Ok((dest, false));
        }
        if swap(&tmp, &dest).is_ok() {
            // tmp now holds the old artifact
        } else {
            let old = crate::atomic::temp_path(&dest);
            crate::platform::rename(&dest, &old)?;
            crate::platform::rename(&tmp, &dest)?;
            let _ = std::fs::remove_dir_all(&old);
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    Ok((dest, true))
}

/// A dist's build lock in the artifact repository: an flock(2) on
/// `<repo>/<cpanid>/.<distvname>.lock`, next to import's temp dirs, so two processes
/// sharing CARAVAN_HOME build a dist once. The holder removes the file as it lets go (a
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
        loop {
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
            if let Err(e) = crate::platform::flock(&file, wait) {
                match e.kind() {
                    std::io::ErrorKind::WouldBlock => return Ok(None),
                    std::io::ErrorKind::Interrupted => continue,
                    _ => return Err(e),
                }
            }
            if crate::platform::same_file(&file, path)? {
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
        crate::platform::remove_locked(&self.path);
    }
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
            crate::platform::symlink(link, to)?;
        }
        return Ok(());
    }
    if !to.exists() {
        clone_file(from, to)?;
    }
    Ok(())
}

/// A file copied with its permissions and its modification time. On Linux a copy otherwise has
/// the time it was made: in a copied build, a Makefile could be older than its Makefile.PL, and
/// make would then remake it and fail.
fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let context = || format!("copying {}", from.display());
    std::fs::copy(from, to).with_context(context)?;
    // setting it takes no write permission here; Windows' copy keeps it already
    #[cfg(unix)]
    std::fs::metadata(from).and_then(|m| std::fs::File::open(to)?.set_modified(m.modified()?)).with_context(context)?;
    Ok(())
}

/// Recursive copy, keeping permissions, modification times and symlinks.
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
            let _ = crate::platform::symlink(target, &dst);
        } else {
            copy_file(&src, &dst)?;
        }
    }
    Ok(())
}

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

/// A pure-Perl install's check: the lines saying which of its builds, built now or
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

/// CARAVAN_TEST_SITE_DIR: an install base that stands in for every perl's site library, so the
/// test suite can install "into the perl" without touching a real one. Not for users.
pub fn test_site_dir() -> Option<PathBuf> {
    std::env::var_os("CARAVAN_TEST_SITE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from)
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
mod configure_requirement_tests {
    use super::Artifact;
    use serde_json::json;

    /// What a build asks for to configure: its META, MYMETA and install.json's
    /// configure requirements, and whether a distroprefs document applied
    fn asked(name: &str, meta: Option<serde_json::Value>, mymeta: serde_json::Value, ran_with: serde_json::Value, prefs: bool) -> Vec<(String, String)> {
        let d = std::env::temp_dir().join(format!("caravan-configure-reqs-{}-{name}", std::process::id())).join("Foo-1");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("blib/meta")).unwrap();
        let file = |reqs| json!({"name": "Foo", "version": "1", "meta-spec": {"version": 2}, "prereqs": {"configure": {"requires": reqs}}}).to_string();
        if let Some(m) = meta {
            std::fs::write(d.join("META.json"), file(m)).unwrap();
        }
        std::fs::write(d.join("blib/meta/MYMETA.json"), file(mymeta)).unwrap();
        let mut install = json!({"name": "Foo", "configure_requires": ran_with, "provides": {}});
        if prefs {
            install["distroprefs"] = json!({"file": "x.yml", "fingerprint": "1"});
        }
        std::fs::write(d.join("blib/meta/install.json"), install.to_string()).unwrap();
        let reqs = Artifact::load(&d).unwrap().requirements().map.into_iter().collect();
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
        reqs
    }

    fn one(m: &str, v: &str) -> Vec<(String, String)> {
        vec![(m.into(), v.into())]
    }

    #[test]
    fn meta_decides_not_what_configure_wrote() {
        assert_eq!(asked("raised", Some(json!({"C": "0.08"})), json!({"C": "0.12"}), json!({"C": "0.08"}), false), one("C", "0.08"));
        // Module::Build's own version, for a Build.PL that declares none
        assert_eq!(asked("implicit", Some(json!({})), json!({"Module::Build": "0.42"}), json!({"Module::Build": "0.38"}), false), one("Module::Build", "0"));
        assert_eq!(asked("no-meta", None, json!({"Module::Build": "0.42"}), json!({"Module::Build": "0.38"}), false), one("Module::Build", "0"));
        // the Build.PL's own
        assert_eq!(asked("build-pl", None, json!({"Module::Build": "0.4232"}), json!({"Module::Build": "0.38"}), false), one("Module::Build", "0.4232"));
        // only the Makefile.PL names it
        assert_eq!(asked("makefile", None, json!({"C": "0.5"}), json!({}), false), one("C", "0.5"));
    }

    #[test]
    fn distroprefs_depends_stay() {
        assert_eq!(asked("prefs", Some(json!({"C": "0.08"})), json!({"C": "0.10"}), json!({"C": "0.10"}), true), one("C", "0.10"));
        assert_eq!(asked("prefs-new", Some(json!({})), json!({"C": "0.10"}), json!({"C": "0.10"}), true), one("C", "0.10"));
        // a version the configure wrote, in a build with some other recipe
        assert_eq!(asked("prefs-raised", Some(json!({"C": "0.08"})), json!({"C": "0.12"}), json!({"C": "0.08"}), true), one("C", "0.08"));
    }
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
        let t = std::env::temp_dir().join(format!("caravan-import-{}", std::process::id()));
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

    #[test]
    fn copies_keep_file_times() {
        let t = std::env::temp_dir().join(format!("caravan-copy-times-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let from = t.join("from");
        std::fs::create_dir_all(from.join("sub")).unwrap();
        let at = |secs| std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        for (f, secs) in [("Makefile.PL", 1_000_000_000), ("Makefile", 1_000_000_001), ("sub/Makefile", 1_000_000_002)] {
            std::fs::write(from.join(f), f).unwrap();
            std::fs::File::options().write(true).open(from.join(f)).unwrap().set_modified(at(secs)).unwrap();
        }
        // a release's files can be read-only
        let mut perm = std::fs::metadata(from.join("Makefile.PL")).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(from.join("Makefile.PL"), perm).unwrap();
        super::copy_tree(&from, &t.join("tree")).unwrap();
        // this one leaves the top directory's Makefile out, as a build made it
        super::clean_source_copy(&from, &t.join("source")).unwrap();
        for (f, secs) in [("tree/Makefile.PL", 1_000_000_000), ("tree/Makefile", 1_000_000_001), ("tree/sub/Makefile", 1_000_000_002), ("source/Makefile.PL", 1_000_000_000)] {
            assert_eq!(std::fs::metadata(t.join(f)).unwrap().modified().unwrap(), at(secs), "{f}");
        }
        let _ = std::fs::remove_dir_all(&t);
    }

    /// an interrupted import's staging copy (`.<dist>.tmp.*`, blib/meta and all) and a build
    /// lock aren't artifacts
    #[test]
    fn load_skips_dot_names() {
        let t = std::env::temp_dir().join(format!("caravan-load-dots-{}", std::process::id()));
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
        let t = std::env::temp_dir().join(format!("caravan-load-stale-{}", std::process::id()));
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

    /// A cpanid or distvname from an index or a META names one directory in the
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
        let t = std::env::temp_dir().join(format!("caravan-buildlock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let path = BuildLock::path(&t, "AU", "Foo-1").unwrap();
        assert_eq!(path, t.join("AU/.Foo-1.lock"));
        let held = BuildLock::take(&path, "Foo-1", false).unwrap().expect("free");
        // flock is per open file: a second take is another holder, as another process is
        assert!(BuildLock::take(&path, "Foo-1", false).unwrap().is_none());
        let (p, name) = held.release();
        assert_eq!((p.as_path(), name.as_str()), (path.as_path(), "Foo-1"));
        // (Windows can't remove an open file for the next holder to make anew: it stays)
        assert!(cfg!(windows) || !path.exists(), "the holder removes the file as it lets go");
        // a waiter that locked the removed file takes the new one
        let first = BuildLock::take(&path, "Foo-1", false).unwrap().expect("free");
        let waiter = std::thread::spawn({
            let path = path.clone();
            move || BuildLock::take(&path, "Foo-1", true).unwrap().is_some()
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(first);
        assert!(waiter.join().unwrap());
        assert!(cfg!(windows) || !path.exists());
        // and it's free again once the waiter's is dropped
        assert!(BuildLock::take(&path, "Foo-1", false).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&t);
    }
}
