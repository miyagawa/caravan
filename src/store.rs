//! The artifact store (Carmel/cpm style): each distribution is built once into
//! `<COPPER_HOME>/builds/<perl version>-<archname>/<Dist-Version>/` (the build directory,
//! with `blib/` and `blib/meta/{install.json,MYMETA.json}`). Projects resolve against the
//! store and load modules straight from the blib directories, or roll them out into a lib.

use crate::meta::Meta;
use crate::requirements::Requirements;
use crate::version::Version;
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug)]
pub struct Artifact {
    pub path: PathBuf,
    pub install: Value,
    meta: OnceLock<Option<Meta>>,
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
        Ok(Artifact { path: dir.to_path_buf(), install, meta: OnceLock::new() })
    }

    pub fn distname(&self) -> String {
        self.path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn package(&self) -> &str {
        self.install["name"].as_str().unwrap_or("")
    }

    pub fn pathname(&self) -> &str {
        self.install["pathname"].as_str().unwrap_or("")
    }

    pub fn provides(&self) -> BTreeMap<String, Option<String>> {
        let mut out = BTreeMap::new();
        if let Some(p) = self.install["provides"].as_object() {
            for (k, v) in p {
                out.insert(k.clone(), v.get("version").and_then(value_str));
            }
        }
        out
    }

    pub fn provides_pkg(&self, pkg: &str) -> bool {
        self.install["provides"].get(pkg).is_some()
    }

    /// The version of `pkg` as a string (Carmel prints version->parse($v || 0)).
    pub fn version_str_for(&self, pkg: &str) -> String {
        match self.install["provides"].get(pkg).and_then(|p| p.get("version")).and_then(value_str) {
            Some(v) if !v.is_empty() && v != "0" => v,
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
            .get_or_init(|| {
                let p = self.path.join("blib/meta/MYMETA.json");
                let p = if p.exists() { p } else { self.path.join("MYMETA.json") };
                Meta::load(&p).ok()
            })
            .as_ref()
    }

    /// configure + build + runtime requires, merged (Carmel's requirements / snapshot's).
    pub fn requirements(&self) -> Requirements {
        let mut reqs = Requirements::default();
        if let Some(meta) = self.meta() {
            let prereqs = meta.effective_prereqs(&[]);
            for phase in ["configure", "build", "runtime"] {
                if let Some(m) = prereqs.get(phase, "requires") {
                    for (module, req) in m {
                        reqs.add(module, req);
                    }
                }
            }
        }
        reqs
    }

    /// What it needs at run time (what goes on @INC or into local/ with it).
    pub fn runtime_requirements(&self) -> Requirements {
        let mut reqs = Requirements::default();
        if let Some(m) = self.meta().and_then(|meta| meta.effective_prereqs(&[]).get("runtime", "requires").cloned()) {
            for (module, req) in &m {
                reqs.add(module, req);
            }
        }
        reqs
    }

    pub fn blib(&self) -> PathBuf {
        self.path.join("blib")
    }

    pub fn libs(&self) -> Vec<PathBuf> {
        vec![self.blib().join("arch"), self.blib().join("lib")]
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        vec![self.blib().join("script"), self.blib().join("bin")]
    }

    pub fn nonempty_libs(&self) -> Vec<PathBuf> {
        self.libs().into_iter().filter(|d| nonempty(d)).collect()
    }

    pub fn nonempty_paths(&self) -> Vec<PathBuf> {
        self.paths().into_iter().filter(|d| nonempty(d)).collect()
    }

    /// "Foo/Bar.pm" => ".../blib/lib/Foo/Bar.pm"
    pub fn module_files(&self) -> BTreeMap<String, PathBuf> {
        find_files(&self.libs(), |p| p.extension().map(|e| e == "pm").unwrap_or(false))
    }

    /// "cpanm" => ".../blib/script/cpanm"
    pub fn executables(&self) -> BTreeMap<String, PathBuf> {
        find_files(&self.paths(), |p| !p.to_string_lossy().ends_with(".exists"))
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

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut ents: Vec<_> = rd.flatten().collect();
    ents.sort_by_key(|e| e.file_name());
    for e in ents {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk_files(&p, out),
            Ok(t) if t.is_file() => out.push(p),
            _ => {}
        }
    }
}

fn nonempty(dir: &Path) -> bool {
    let mut files = vec![];
    walk_files(dir, &mut files);
    files.iter().any(|f| !f.to_string_lossy().ends_with(".exists"))
}

fn find_files(dirs: &[PathBuf], want: impl Fn(&Path) -> bool) -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    for d in dirs {
        let mut files = vec![];
        walk_files(d, &mut files);
        for f in files {
            if want(&f)
                && let Ok(rel) = f.strip_prefix(d) {
                    found.insert(rel.to_string_lossy().into_owned(), f.clone());
                }
        }
    }
    found
}

/// All artifacts in a store directory. Loading only lists the directories; an artifact's
/// install.json is read when it's asked for, and the package index is built the first
/// time a lookup by package needs it, so resolving a pinned snapshot reads only the
/// pinned artifacts however big the store is.
pub struct Repository {
    entries: Vec<Entry>,
    /// directory name (Dist-Version) -> entries
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<PathBuf, usize>,
    /// package -> entries providing it
    packages: OnceLock<HashMap<String, Vec<usize>>>,
}

struct Entry {
    path: PathBuf,
    artifact: OnceLock<Option<Artifact>>,
}

impl Repository {
    pub fn load(path: &Path) -> Repository {
        let mut repo = Repository { entries: vec![], by_name: HashMap::new(), by_path: HashMap::new(), packages: OnceLock::new() };
        // <store>/<PAUSEID>/<Dist-Version>/blib
        let list = |d: &Path| -> Vec<PathBuf> {
            let mut v: Vec<PathBuf> = std::fs::read_dir(d)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.path())
                .collect();
            v.sort();
            v
        };
        for author in list(path) {
            // a pre-PAUSE-ID store had <Dist-Version>/blib right here: move it under its author
            if author.join("blib/meta/install.json").is_file() {
                if let Some(moved) = migrate_flat(path, &author) {
                    repo.add(moved);
                }
                continue;
            }
            for p in list(&author) {
                // `<dist>.tmp-*` and the like are half-written imports; blib/meta marks a done one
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

    /// The artifact in this directory.
    pub fn by_path(&self, path: &Path) -> Option<&Artifact> {
        self.by_path.get(path).and_then(|&i| self.get(i))
    }

    fn packages(&self) -> &HashMap<String, Vec<usize>> {
        self.packages.get_or_init(|| {
            crate::trace::mark(|| format!("indexing {} artifacts", self.entries.len()));
            let mut m: HashMap<String, Vec<usize>> = HashMap::new();
            for i in 0..self.entries.len() {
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

    /// The artifact of `distname` (as a snapshot names it) providing `pkg`: looked up by
    /// its directory first, without reading the rest of the store.
    pub fn find_dist(&self, pkg: &str, distname: &str) -> Option<&Artifact> {
        if let Some(ix) = self.by_name.get(distname)
            && let Some(a) = ix.iter().filter_map(|&i| self.get(i)).find(|a| a.distname() == distname)
        {
            return Some(a);
        }
        self.list(pkg).into_iter().find(|a| a.distname() == distname)
    }

    pub fn find_match(&self, pkg: &str, cb: impl Fn(&Artifact) -> bool) -> Option<&Artifact> {
        self.list(pkg).into_iter().find(|a| cb(a))
    }
}

/// Move an artifact from the old flat layout (<store>/<Dist-Version>) to
/// <store>/<PAUSEID>/<Dist-Version>, using its install.json pathname.
fn migrate_flat(store: &Path, dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join("blib/meta/install.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    let pathname = v["pathname"].as_str().unwrap_or("");
    let cpanid = pathname.split('/').nth(2).filter(|_| pathname.split('/').count() > 3).unwrap_or("");
    let name = dir.file_name()?.to_string_lossy().into_owned();
    let dest = artifact_dir(store, cpanid, &name);
    if dest.exists() {
        let _ = std::fs::remove_dir_all(dir);
        return Some(dest);
    }
    std::fs::create_dir_all(dest.parent()?).ok()?;
    std::fs::rename(dir, &dest).ok()?;
    Some(dest)
}

/// Where a distribution's artifact lives: <store>/<PAUSEID>/<Dist-Version>.
pub fn artifact_dir(store: &Path, cpanid: &str, distvname: &str) -> PathBuf {
    store.join(if cpanid.is_empty() { "_" } else { cpanid }).join(distvname)
}

/// Copy a build directory into the store, replacing what's there (atomically, by rename).
pub fn import(build_dir: &Path, store: &Path, cpanid: &str, distvname: &str, copy: bool) -> Result<PathBuf> {
    let store = &artifact_dir(store, cpanid, distvname).parent().unwrap().to_path_buf();
    std::fs::create_dir_all(store)?;
    let dest = store.join(distvname);
    let tmp = store.join(format!(".{}.tmp-{}", distvname, std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    // the build dir is disposable: move it (same filesystem under COPPER_HOME) and leave a
    // symlink behind so the work dir still shows it; copy across filesystems
    if !copy && std::fs::rename(build_dir, &tmp).is_ok() {
        let _ = std::os::unix::fs::symlink(&dest, build_dir);
    } else {
        copy_tree(build_dir, &tmp)?;
    }
    if dest.exists() {
        let old = store.join(format!(".{}.old-{}", distvname, std::process::id()));
        std::fs::rename(&dest, &old)?;
        std::fs::rename(&tmp, &dest)?;
        let _ = std::fs::remove_dir_all(&old);
    } else {
        std::fs::rename(&tmp, &dest)?;
    }
    Ok(dest)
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

/// Install an artifact's blib into an install base, the way ExtUtils::Install does with
/// ExtUtils::InstallPaths' install_map for install_base. Calls `each` with every target.
pub fn rollout(artifact_dir: &Path, base: &Path, archname: &str, mut each: impl FnMut(&Path)) -> Result<()> {
    let blib = artifact_dir.join("blib");
    let lib = base.join("lib/perl5");
    let map: Vec<(PathBuf, PathBuf)> = vec![
        (blib.join("lib"), lib.clone()),
        (blib.join("arch"), lib.join(archname)),
        (blib.join("script"), base.join("bin")),
        (blib.join("bin"), base.join("bin")),
        (blib.join("libdoc"), base.join("man/man3")),
        (blib.join("bindoc"), base.join("man/man1")),
    ];
    for (from, to) in map {
        let mut files = vec![];
        walk_files(&from, &mut files);
        for f in files {
            if f.file_name().map(|n| n == ".exists").unwrap_or(false) {
                continue;
            }
            let rel = f.strip_prefix(&from).map_err(|e| anyhow!("{e}"))?;
            let dest = to.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let _ = std::fs::remove_file(&dest);
            std::fs::copy(&f, &dest).with_context(|| format!("installing {}", dest.display()))?;
            each(&dest);
        }
    }
    Ok(())
}

/// The runtime closure of `roots` within `pool`: the artifacts reachable from them through
/// runtime requirements only. Configure/build-only (and misdeclared test) dependencies stay
/// out. A requirement no artifact in the pool provides is satisfied elsewhere (core, or
/// already installed) and is not followed.
pub fn runtime_closure<'a>(roots: &[&'a Artifact], pool: &[&'a Artifact]) -> Vec<&'a Artifact> {
    let mut by_pkg: HashMap<&str, &'a Artifact> = HashMap::new();
    let provides: Vec<(String, &'a Artifact)> = pool.iter().flat_map(|a| a.provides().into_keys().map(move |k| (k, *a))).collect();
    for (k, a) in &provides {
        by_pkg.entry(k.as_str()).or_insert(*a);
    }
    let mut seen: std::collections::HashSet<&Path> = Default::default();
    let mut out = vec![];
    let mut todo: Vec<&'a Artifact> = roots.to_vec();
    while let Some(a) = todo.pop() {
        if !seen.insert(a.path.as_path()) {
            continue;
        }
        out.push(a);
        for module in a.runtime_requirements().map.keys() {
            if let Some(dep) = by_pkg.get(module.as_str()) {
                todo.push(dep);
            }
        }
    }
    out
}

/// Install an artifact into an install base the way a real install leaves it: the files,
/// a .packlist for the main package, and .meta/<dist>/install.json + MYMETA.json.
pub fn install(a: &Artifact, base: &Path, archname: &str) -> Result<()> {
    let mut files = vec![];
    rollout(&a.path, base, archname, |f| files.push(f.display().to_string()))?;
    let arch = base.join("lib/perl5").join(archname);
    let packlist = arch.join("auto").join(a.package().replace("::", "/")).join(".packlist");
    if let Some(p) = packlist.parent() {
        std::fs::create_dir_all(p)?;
    }
    files.sort();
    std::fs::write(&packlist, files.iter().map(|f| format!("{f}\n")).collect::<String>())?;
    let meta = arch.join(".meta").join(a.path.file_name().unwrap_or_default());
    std::fs::create_dir_all(&meta)?;
    for f in ["install.json", "MYMETA.json"] {
        let _ = std::fs::copy(a.path.join("blib/meta").join(f), meta.join(f));
    }
    Ok(())
}
